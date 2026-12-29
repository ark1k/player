// Music Player — Windows 桌面版 (Tauri v2 + WebView2)
//! 前端沿用網頁版 v18 的單一 index.html（src/index.html），
//! 不重寫 UI；原生後端負責：
//!   * 參考式音樂庫掃描 + SQLite 索引（不複製音訊）
//!   * 播放清單 / 設定持久化（%APPDATA%/Music Player/）
//!   * Discord Rich Presence 原生 RPC
//!   * 系統匣 + 迷你播放器視窗 + SMTC 媒體鍵
//!   * 背景省電模式（見 perf.rs 與 src/performance.js）

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio_devices;
mod decode;
mod background;
mod discord;
mod library;
mod lyrics;
mod perf;
mod smtc;
mod store;

use background::{clear_background_image, clear_playlist_cover, save_background_image, save_custom_icon, save_playlist_cover};
use discord::{Activity, CoverUpload, DiscordClient, DiscordStatus};
use library::{audio_duration_secs, cover_file_pixels_suspicious, cover_thumb_for_file, cue_folder_index, cue_section_splittable, embedded_cue_for_audio, embedded_lyrics_for_audio, embedded_split_cue_remap, expand_cue_tracks, is_cue_path, is_deduped_cover_path, is_old_cover_thumb_path, list_folder_images, orig_is_cmyk_jpeg, prune_cover_cache, read_cue_metas_cue, read_track_meta, read_track_metas_cue, real_path_of, scan_folder_cue, validate_cover_file, FolderImage, ScanResult, TrackMeta, COVER_CACHE_CAP_BYTES};
use perf::{PerfState, PowerMode, ResourceUsage};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use store::{Store, StoredPlaylist, StoredTrack};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

struct AppState {
    store: Store,
    discord: DiscordClient,
    perf: PerfState,
    /// 檔案監看 debounce：最後一次變更時間，背景計時器每 5 秒檢查一次。
    /// 用 Arc 包住，令檔案監看執行緒可以長期持有，不受 State 借用期限制。
    last_fs_change: std::sync::Arc<Mutex<Option<Instant>>>,
    /// 封面縮圖快取上限（bytes），預設 200 MB，可在「效能」頁清除。
    thumb_cache_cap: u64,
    /// 拖放診斷：Rust 側最後一次收到的拖放事件（任何路徑）。
    /// 用途：用戶話拖放「完全冇反應」時，分辨係「事件根本收唔到」
    /// 定係「收到但處理失敗」。前端每 3 秒經 get_app_diag_cmd 讀
    /// 一次，顯示喺 Settings → 說明，兼彈 toast；invoke 唔依賴
    /// 任何前端事件監聽，就算監聽器註冊失敗都仲睇到。
    drop_diag: std::sync::Arc<Mutex<Option<DropDiag>>>,
    /// SMTC 狀態（v1.0.21 起媒體鍵經 Windows 系統分派，唔再全域搶鍵）。
    smtc: smtc::SmtcState,
    window_save_last: Mutex<Option<Instant>>,
    /// 上次見到嘅最大化狀態：偵測最大化 <-> 還原轉換，
    /// 還原後輕推視窗大小令 WebView2 重新對齊 hit-test（v1.0.24）。
    window_maximized_last: Mutex<Option<bool>>,
    drop_last: std::sync::Arc<Mutex<Option<(String, Instant, library::ScanResult)>>>,
}

/// 拖放診斷記錄：Rust 側最後一次收到的拖放事件。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct DropDiag {
    /// 收到事件的 unix 秒（前端轉做本地時間顯示）。
    at_secs: u64,
    /// 事件階段：window-enter / window-drop / window-leave /
    /// command（前端 tauri://drag-drop 路）/ html5（瀏覽器層拖放）。
    stage: String,
    /// 收到幾多條路徑 / 項目。
    count: usize,
    /// 第一條路徑（或第一個檔名），用嚟證明事件真係有路徑。
    first_path: String,
    /// 處理結果，例如 "已掃描 12 首（新增 3 首）" 或錯誤訊息。
    result: String,
}

/// 應用診斷（拖放 + 媒體鍵），供前端 Settings → 說明顯示。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct AppDiag {
    drop: Option<DropDiag>,
    smtc_status: String,
    media_key_last: Option<(String, u64)>,
    /// Discord 連接狀態（connected / discord_not_running / no_client_id / error）。
    discord_status: String,
    /// 同上嘅人話原因，畀 Settings → 說明顯示。
    discord_detail: String,
    /// 音量混音身份核對結果（設定 → 診斷 → 音量混音診斷）。
    audio_session_diag: String,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn record_drop_diag(state: &AppState, stage: &str, count: usize, first_path: &str, result: &str) {
    record_drop_diag_arc(&state.drop_diag, stage, count, first_path, result);
}
fn record_drop_diag_arc(diag: &Mutex<Option<DropDiag>>, stage: &str, count: usize, first_path: &str, result: &str) {
    if let Ok(mut g) = diag.lock() {
        *g = Some(DropDiag {
            at_secs: now_secs(),
            stage: stage.to_string(),
            count,
            first_path: first_path.to_string(),
            result: result.to_string(),
        });
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ScanRequest {
    path: String,
    max_depth: Option<usize>,
}

// ---------- 歌庫 ----------

/// `explicit`：用戶撳「加入整個資料夾」主動掃描 = true（之前移除
/// 過嘅歌主動再加要返嚟）；啟動 / refresh 背景重掃已知資料夾 =
/// false（用戶清除咗嘅歌唔可以因為資料夾仲登記住就俾重掃加返，
/// 結果亦先喺 Rust 側濾走排除路徑，前端合併唔會見到佢哋）。
fn stored_from_meta(t: &TrackMeta) -> StoredTrack {
    StoredTrack {
        path: t.path.clone(), title: t.title.clone(), artist: t.artist.clone(),
        album: t.album.clone(), duration_secs: t.duration_secs, folder: t.folder.clone(),
        sample_rate_hz: t.sample_rate_hz, bit_depth: t.bit_depth,
        bitrate_kbps: t.bitrate_kbps, cover_path: t.cover_path.clone(),
        pinned_cover: None, lyrics_text: None, lyrics_online: None,
        pinned_cover_thumb: None,
        lyrics_offset: None, added_at: None,
        cue_start_secs: t.cue_start_secs, cue_end_secs: t.cue_end_secs,
        cue_track_no: t.cue_track_no,
    }
}
/// CUE 開關（v1.0.39，設定 → 播放）：(啟用 CUE 分曲, 舊整檔自動拆分曲)，
/// 兩者預設開啟；前端 bindSwitch 以 ui.<id> 存 "true"/"false"。
fn cue_flags(store: &store::Store) -> (bool, bool) {
    let get = |k: &str| store.get_setting(k).ok().flatten().map(|v| v != "false").unwrap_or(true);
    (get("ui.swCueEnabled"), get("ui.swCueAutoMigrate"))
}
#[tauri::command(async)]
fn scan_folder_cmd(
    path: String,
    explicit: Option<bool>,
    state: State<AppState>,
) -> Result<ScanResult, String> {
    let explicit = explicit.unwrap_or(false);
    let root = PathBuf::from(&path);
    if !root.is_dir() {
        return Err(format!("資料夾不存在：{path}"));
    }
    // 掃描在呼叫執行緒同步進行；前端應在背景呼叫，避免阻塞 UI。
    // 只讀取標籤，不複製檔案。
    let mut result = scan_folder_cue(&root, 8, cue_flags(&state.store).0);
    if !explicit {
        let excluded = state.store.excluded_paths()?;
        if !excluded.is_empty() {
            result.tracks.retain(|t| !excluded.contains(&t.path));
        }
    }
    let stored: Vec<StoredTrack> = result.tracks.iter().map(stored_from_meta).collect();
    state.store.upsert_tracks(&stored, explicit)?;
    state.store.add_folder(&path)?;
    let _ = state.store.prune_ghosts_under(&root);
    Ok(result)
}

/// 釘選封面縮圖即場補齊（v1.0.47）：同一張圖多首共用，逐路徑
/// 只砌/查一次快取。唔入 DB，原圖路徑照舊存 pinned_cover。
fn enrich_pinned_thumbs(tracks: &mut [StoredTrack]) {
    let mut cache: std::collections::HashMap<String, Option<String>> =
        std::collections::HashMap::new();
    for t in tracks.iter_mut() {
        if let Some(pinned) = t.pinned_cover.clone().filter(|v| !v.is_empty()) {
            t.pinned_cover_thumb = cache
                .entry(pinned.clone())
                .or_insert_with(|| cover_thumb_for_file(std::path::Path::new(&pinned)))
                .clone();
        }
    }
}

#[tauri::command]
fn load_library_cmd(state: State<AppState>) -> Result<Vec<StoredTrack>, String> {
    // CUE 舊庫遷移（v1.0.37）：更新前已入庫嘅整檔一首，開機/重新整理
    // 載入音樂庫嗰陣自動檢查同資料夾 .cue，拆做分曲入庫，唔使用戶
    // 清空再加、唔靠自動掃描開關。只處理已喺庫入面嘅歌，唔會加新歌；
    // 已移除嘅分曲經 excluded_paths 把關唔復活。資料夾索引逐 folder
    // 共用一次，冇 cue 嘅資料夾只係列一次目錄。
    let tracks = state.store.load_tracks()?;
    let (cue_enabled, cue_auto_migrate) = cue_flags(&state.store);
    if !cue_enabled {
        // 總開關熄：分曲喺回傳層合併返整檔一首（DB 分曲記錄保留，
        // 開返總開關重新整理即還原拆分，唔使重新加入；播放清單嘅
        // #cue 路徑由前端對返整檔）。整檔標題/歌手用專輯名同第一分曲，
        // 時長用最後分曲結束（冇結束就各分曲時長相加）。
        let mut out: Vec<StoredTrack> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for t in &tracks {
            if t.cue_track_no.is_none() {
                if seen.insert(t.path.to_lowercase()) { out.push(t.clone()); }
                continue;
            }
            let real = real_path_of(&t.path).to_string();
            if !seen.insert(real.to_lowercase()) { continue; }
            let group: Vec<&StoredTrack> = tracks.iter()
                .filter(|x| x.cue_track_no.is_some() && real_path_of(&x.path).eq_ignore_ascii_case(&real))
                .collect();
            let first = group.iter().min_by_key(|x| x.cue_track_no.unwrap_or(0)).copied().unwrap_or(t);
            let end = group.iter().filter_map(|x| x.cue_end_secs).fold(0.0f64, f64::max);
            let sum: f64 = group.iter().filter_map(|x| x.duration_secs).sum();
            let mut whole = first.clone();
            whole.path = real;
            whole.title = first.album.clone().or_else(|| first.title.clone());
            whole.duration_secs = if end > 0.0 { Some(end) } else if sum > 0.0 { Some(sum) } else { first.duration_secs };
            whole.cue_start_secs = None; whole.cue_end_secs = None; whole.cue_track_no = None;
            out.push(whole);
        }
        enrich_pinned_thumbs(&mut out);
        return Ok(out);
    }
    let mut indexes: std::collections::HashMap<String, library::CueFolderIndex> = std::collections::HashMap::new();
    let mut migrated = false;
    let excluded_lower: std::collections::HashSet<String> = state.store.excluded_paths()
        .unwrap_or_default().iter().map(|x| x.to_lowercase()).collect();
    // 結構有變（分曲新增/消失/cue 消失合併）嗰陣先至寫次序：
    // 以而家可見次序做底，將該組分曲段換成新段，唔郁其他歌位置。
    let mut working_order: Vec<String> = tracks.iter().map(|t| t.path.clone()).collect();
    let mut order_changed = false;
    // v1.0.40 CUE 同步：開機/重新整理重讀 cue（外置優先，冇外置
    // 用內嵌 CUESHEET），分曲歌名/歌手/專輯/邊界/次序跟 cue 更新；
    // cue 新增分曲自動入庫（已移除嘅唔復活）、消失分曲由音樂庫同
    // 播放清單移除（唔寫 excluded，cue 加返會返嚟）；成份 cue
    // 消失就合併返整檔一首。音訊檔本身唔喺度（磁碟未掛載等）
    // 就乜都唔郁，唔好因為暫時讀唔到就刪分曲。
    let existing_lower: std::collections::HashSet<String> =
        tracks.iter().map(|t| t.path.to_lowercase()).collect();
    {
        let mut groups: std::collections::HashMap<String, Vec<&StoredTrack>> = std::collections::HashMap::new();
        for t in &tracks {
            if t.cue_track_no.is_some() {
                groups.entry(real_path_of(&t.path).to_string()).or_default().push(t);
            }
        }
        for (real, group) in groups {
            let audio = PathBuf::from(&real);
            if !audio.is_file() { continue; }
            let Some(dir) = audio.parent() else { continue };
            let key = dir.to_string_lossy().to_lowercase();
            let index = indexes.entry(key).or_insert_with(|| cue_folder_index(dir));
            let cue = index.match_audio(&audio)
                .or_else(|| {
                    if index.references_audio(&audio) { None }
                    else { embedded_cue_for_audio(&audio) }
                })
                .filter(|c| cue_section_splittable(c));
            let first = group[0];
            let Some(cue) = cue else {
                // cue 消失：合併返整檔（整檔俾用戶排除咗就唔郁，
                // 免得刪走分曲又入唔到整檔，成張專輯唔見晒）
                if excluded_lower.contains(&real.to_lowercase()) { continue; }
                let base = read_track_meta(&audio);
                let mut whole = stored_from_meta(&base);
                whole.added_at = group.iter().filter_map(|t| t.added_at).min();
                whole.pinned_cover = group.iter().find_map(|t| t.pinned_cover.clone());
                if whole.cover_path.is_none() { whole.cover_path = first.cover_path.clone(); }
                let split_paths: Vec<String> = group.iter().map(|t| t.path.clone()).collect();
                if state.store.upsert_tracks(&[whole], false).is_ok() {
                    // 多 FILE 已分好檔案 cue 之前錯誤拆出嘅虛擬分曲：
                    // 播放清單逐首對返嗰首歌嘅獨立檔案，唔係全部對
                    // 返第一個檔案；分好檔案未入庫就補入（已移除嘅
                    // 唔復活），清單先有歌可播。
                    let remap = index.split_cue_remap(&audio)
                        .or_else(|| embedded_split_cue_remap(&audio));
                    let mut added_targets: Vec<String> = Vec::new();
                    match &remap {
                        Some(remap) => {
                            for t in &group {
                                let target = t.cue_track_no
                                    .and_then(|no| remap.iter().find(|(n, _)| *n == no))
                                    .map(|(_, p)| p.to_string_lossy().to_string())
                                    .filter(|p| !excluded_lower.contains(&p.to_lowercase()))
                                    .unwrap_or_else(|| real.clone());
                                if !target.eq_ignore_ascii_case(&real)
                                    && !existing_lower.contains(&target.to_lowercase())
                                    && !added_targets.iter().any(|x| x.eq_ignore_ascii_case(&target))
                                    && PathBuf::from(&target).is_file() {
                                    let mut st = stored_from_meta(&read_track_meta(&PathBuf::from(&target)));
                                    st.added_at = group.iter().filter_map(|x| x.added_at).min();
                                    st.pinned_cover = group.iter().find_map(|x| x.pinned_cover.clone());
                                    if state.store.upsert_tracks(&[st], false).is_ok() {
                                        added_targets.push(target.clone());
                                    }
                                }
                                let _ = state.store.collapse_playlist_cue_tracks(
                                    std::slice::from_ref(&t.path), &target);
                            }
                        }
                        None => {
                            let _ = state.store.collapse_playlist_cue_tracks(&split_paths, &real);
                        }
                    }
                    let _ = state.store.delete_cue_tracks(&split_paths);
                    let pos = working_order.iter().position(|x| split_paths.iter().any(|sp| sp.eq_ignore_ascii_case(x)))
                        .unwrap_or(working_order.len());
                    working_order.retain(|x| !split_paths.iter().any(|sp| sp.eq_ignore_ascii_case(x)));
                    let insert_at = pos.min(working_order.len());
                    working_order.insert(insert_at, real.clone());
                    for (j, target) in added_targets.iter().enumerate() {
                        if !working_order.iter().any(|x| x.eq_ignore_ascii_case(target)) {
                            working_order.insert((insert_at + 1 + j).min(working_order.len()), target.clone());
                        }
                    }
                    order_changed = true;
                    migrated = true;
                }
                continue;
            };
            let total = audio_duration_secs(&audio)
                .or_else(|| {
                    let m = group.iter().filter_map(|t| t.cue_end_secs).fold(0.0f64, f64::max);
                    if m > 0.0 { Some(m) } else { None }
                });
            let base = TrackMeta {
                path: real.clone(), folder: first.folder.clone(),
                file_name: audio.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                title: first.title.clone(), artist: first.artist.clone(), album: first.album.clone(),
                duration_secs: total,
                sample_rate_hz: first.sample_rate_hz,
                bit_depth: first.bit_depth, bitrate_kbps: first.bitrate_kbps,
                has_embedded_cover: first.cover_path.is_some(), cover_path: first.cover_path.clone(),
                cover_diag: None, lyrics_text: None,
                cue_start_secs: None, cue_end_secs: None, cue_track_no: None,
                embedded_cue: None,
            };
            let expanded = expand_cue_tracks(&base, &cue);
            if expanded.len() < 2 { continue; }
            let expanded_lower: std::collections::HashSet<String> =
                expanded.iter().map(|m| m.path.to_lowercase()).collect();
            let vanished: Vec<String> = group.iter()
                .filter(|t| !expanded_lower.contains(&t.path.to_lowercase()))
                .map(|t| t.path.clone()).collect();
            let mut changed: Vec<StoredTrack> = Vec::new();
            let mut new_tracks: Vec<(usize, StoredTrack)> = Vec::new();
            for (i, m) in expanded.iter().enumerate() {
                match group.iter().find(|t| t.path.eq_ignore_ascii_case(&m.path)) {
                    Some(old) => {
                        let differs = old.title != m.title || old.artist != m.artist || old.album != m.album
                            || (old.duration_secs.unwrap_or(0.0) - m.duration_secs.unwrap_or(0.0)).abs() > 0.01
                            || (old.cue_start_secs.unwrap_or(0.0) - m.cue_start_secs.unwrap_or(0.0)).abs() > 0.01
                            || (old.cue_end_secs.unwrap_or(0.0) - m.cue_end_secs.unwrap_or(0.0)).abs() > 0.01;
                        if differs {
                            let mut st = stored_from_meta(m);
                            st.added_at = old.added_at;
                            st.pinned_cover = old.pinned_cover.clone();
                            st.cover_path = old.cover_path.clone();
                            changed.push(st);
                        }
                    }
                    None => {
                        if excluded_lower.contains(&m.path.to_lowercase()) { continue; }
                        let mut st = stored_from_meta(m);
                        st.added_at = group.iter().filter_map(|t| t.added_at).min();
                        st.pinned_cover = group.iter().find_map(|t| t.pinned_cover.clone());
                        st.cover_path = first.cover_path.clone();
                        new_tracks.push((i, st));
                    }
                }
            }
            let structural = !vanished.is_empty() || !new_tracks.is_empty()
                || group.iter().map(|t| t.path.to_lowercase()).collect::<Vec<_>>()
                    != expanded.iter().filter(|m| group.iter().any(|t| t.path.eq_ignore_ascii_case(&m.path)))
                        .map(|m| m.path.to_lowercase()).collect::<Vec<_>>();
            let mut to_upsert = changed;
            to_upsert.extend(new_tracks.iter().map(|(_, st)| st.clone()));
            if !to_upsert.is_empty() && state.store.upsert_tracks(&to_upsert, false).is_ok() {
                migrated = true;
            }
            // 新分曲入播放清單：跟上一首分曲後面（上一首唔喺庫就跟下一首前面）
            for (i, st) in &new_tracks {
                let prev = if *i > 0 { Some(expanded[i - 1].path.as_str()) } else { None }
                    .filter(|pp| group.iter().any(|t| t.path.eq_ignore_ascii_case(pp))
                        || new_tracks.iter().any(|(_, x)| x.path.eq_ignore_ascii_case(pp)));
                let next = expanded.get(i + 1).map(|m| m.path.as_str())
                    .filter(|np| group.iter().any(|t| t.path.eq_ignore_ascii_case(np)));
                let _ = state.store.insert_playlist_cue_track(prev, next, &st.path);
            }
            if !vanished.is_empty() && state.store.delete_cue_tracks(&vanished).is_ok() {
                migrated = true;
            }
            if structural {
                let old_paths: Vec<String> = group.iter().map(|t| t.path.clone()).collect();
                let pos = working_order.iter().position(|x| old_paths.iter().any(|op| op.eq_ignore_ascii_case(x)))
                    .unwrap_or(working_order.len());
                working_order.retain(|x| !old_paths.iter().any(|op| op.eq_ignore_ascii_case(x)));
                let insert_at = pos.min(working_order.len());
                for (j, m) in expanded.iter().enumerate() {
                    if excluded_lower.contains(&m.path.to_lowercase()) { continue; }
                    working_order.insert(insert_at + j.min(working_order.len() - insert_at), m.path.clone());
                }
                order_changed = true;
                migrated = true;
            }
        }
    }
    // 內嵌 CUE 檢查快取：查過冇 CUESHEET 嘅整檔記低檔案修改時間，
    // 檔案冇變就唔使每次重新整理逐首探測標籤（成千首歌會慢）。
    let mut embedded_checked: std::collections::HashMap<String, i64> = state.store
        .get_setting("cue.embedded_checked").ok().flatten()
        .and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    let mut embedded_checked_dirty = false;
    for t in &tracks {
        if !cue_auto_migrate { break; }
        if t.cue_track_no.is_some() { continue; }
        let audio = PathBuf::from(&t.path);
        if !audio.is_file() { continue; }
        let Some(dir) = audio.parent() else { continue };
        let key = dir.to_string_lossy().to_lowercase();
        let index = indexes.entry(key).or_insert_with(|| cue_folder_index(dir));
        // 外置 .cue 優先，冇外置用內嵌 CUESHEET（v1.0.40）
        let cue = match index.match_audio(&audio) {
            Some(c) => Some(c),
            // 有外置 cue 引用但唔拆：唔用內嵌拆，衝突以外部為準
            None if index.references_audio(&audio) => None,
            None => {
                let mtime_ms = std::fs::metadata(&audio).and_then(|m| m.modified()).ok()
                    .and_then(|x| x.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64).unwrap_or(0);
                if embedded_checked.get(&t.path.to_lowercase()) == Some(&mtime_ms) && mtime_ms != 0 {
                    None
                } else {
                    let found = embedded_cue_for_audio(&audio);
                    if found.is_none() && mtime_ms != 0 {
                        embedded_checked.insert(t.path.to_lowercase(), mtime_ms);
                        embedded_checked_dirty = true;
                    }
                    found
                }
            }
        };
        let Some(cue) = cue else { continue };
        if !cue_section_splittable(&cue) { continue; }
        let base = TrackMeta {
            path: t.path.clone(), folder: t.folder.clone(),
            file_name: audio.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            title: t.title.clone(), artist: t.artist.clone(), album: t.album.clone(),
            duration_secs: t.duration_secs.or_else(|| audio_duration_secs(&audio)),
            sample_rate_hz: t.sample_rate_hz,
            bit_depth: t.bit_depth, bitrate_kbps: t.bitrate_kbps,
            has_embedded_cover: t.cover_path.is_some(), cover_path: t.cover_path.clone(),
            cover_diag: None, lyrics_text: None,
            cue_start_secs: None, cue_end_secs: None, cue_track_no: None,
            embedded_cue: None,
        };
        let expanded = expand_cue_tracks(&base, &cue);
        if expanded.len() < 2 { continue; }
        let stored: Vec<StoredTrack> = expanded.iter().map(|m| {
            let mut st = stored_from_meta(m);
            st.added_at = t.added_at;
            st.pinned_cover = t.pinned_cover.clone();
            st
        }).collect();
        let split_paths: Vec<String> = stored.iter()
            .filter(|x| !excluded_lower.contains(&x.path.to_lowercase()))
            .map(|x| x.path.clone()).collect();
        if state.store.upsert_tracks(&stored, false).is_ok() {
            let _ = state.store.expand_playlist_track(&t.path, &split_paths);
            migrated = true;
        }
    }
    if embedded_checked_dirty {
        if let Ok(v) = serde_json::to_string(&embedded_checked) {
            let _ = state.store.set_setting("cue.embedded_checked", &v);
        }
    }
    if order_changed {
        let _ = state.store.set_library_order(&working_order);
    }
    let mut out = if migrated { state.store.load_tracks()? } else { tracks };
    enrich_pinned_thumbs(&mut out);
    Ok(out)
}

#[tauri::command]
fn load_playlists_cmd(state: State<AppState>) -> Result<Vec<StoredPlaylist>, String> {
    state.store.load_playlists()
}

#[tauri::command(async)]
fn save_playlists_cmd(playlists: Vec<StoredPlaylist>, state: State<AppState>) -> Result<(), String> {
    state.store.save_playlists(&playlists)
}

/// 全部歌曲自訂次序（v1.0.12）：拖單曲 / ui_V2 拖專輯成組搬位後寫入。
#[tauri::command]
fn save_library_order_cmd(paths: Vec<String>, state: State<AppState>) -> Result<(), String> {
    state.store.set_library_order(&paths)
}

#[tauri::command]
fn save_setting_cmd(key: String, value: String, state: State<AppState>) -> Result<(), String> {
    // 效能相關設定即時同步到 PerfState，令背景節流立即生效。
    match key.as_str() {
        "perf.power_saving" => state
            .perf
            .power_saving
            .store(value == "true", std::sync::atomic::Ordering::Relaxed),
        "perf.spectrum_in_background" => state
            .perf
            .spectrum_in_background
            .store(value == "true", std::sync::atomic::Ordering::Relaxed),
        "perf.low_update_in_background" => state
            .perf
            .low_update_in_background
            .store(value == "true", std::sync::atomic::Ordering::Relaxed),
        "perf.pause_animations_when_idle" => state
            .perf
            .pause_animations_when_idle
            .store(value == "true", std::sync::atomic::Ordering::Relaxed),
        _ => {}
    }
    state.store.set_setting(&key, &value)
}

#[tauri::command]
fn load_settings_cmd(state: State<AppState>) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    state.store.get_all_settings()
}

#[tauri::command]
fn list_folders_cmd(state: State<AppState>) -> Result<Vec<String>, String> {
    state.store.list_folders()
}

// ---------- 原生檔案選擇器 ----------
// Windows 版播放的關鍵：前端 <input webkitdirectory> 只能拿到 File 物件，
// 沒有磁碟絕對路徑，只能做 blob URL；WebView2 播 blob FLAC 會失敗
// （loadedmetadata 永遠不觸發、play() 被拒）。所以「加入歌曲 / 資料夾」
// 在 Tauri 下改走原生對話框，拿到絕對路徑後經 asset 協定播放。

#[tauri::command]
fn pick_folder_cmd(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let picked = app.dialog().file().blocking_pick_folder();
    Ok(picked.map(|p| p.to_string()))
}

#[tauri::command]
fn pick_files_cmd(app: AppHandle) -> Result<Vec<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let picked = app
        .dialog()
        .file()
        .add_filter("音樂檔案", &["flac", "mp3", "wav", "ogg", "m4a", "aac", "opus", "aiff", "aif", "cue"])
        .blocking_pick_files();
    Ok(picked
        .map(|v| v.into_iter().map(|p| p.to_string()).collect())
        .unwrap_or_default())
}

/// 讀取單一音訊檔的標籤（供「加入歌曲」原生流程用）。
/// 內嵌封面會抽出到縮圖快取並回傳 cover_path，同資料夾同名歌詞亦一併回傳。
/// 播放清單匯出：原生儲存對話框寫入 JSON 備份檔，回傳路徑（取消回 None）。
#[tauri::command]
fn export_playlists_file_cmd(app: AppHandle, content: String) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let picked = app
        .dialog()
        .file()
        .add_filter("播放清單備份", &["json"])
        .set_file_name("music-player-playlists.json")
        .blocking_save_file();
    match picked {
        Some(path) => {
            let p = path.into_path().map_err(|e| e.to_string())?;
            std::fs::write(&p, content).map_err(|e| e.to_string())?;
            Ok(Some(p.to_string_lossy().into_owned()))
        }
        None => Ok(None),
    }
}

/// 播放清單匯入：原生開啟對話框揀 JSON 備份檔，回傳內容（取消回 None）。
#[tauri::command]
fn import_playlists_file_cmd(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let picked = app
        .dialog()
        .file()
        .add_filter("播放清單備份", &["json"])
        .blocking_pick_file();
    match picked {
        Some(path) => {
            let p = path.into_path().map_err(|e| e.to_string())?;
            let text = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
            Ok(Some(text))
        }
        None => Ok(None),
    }
}

#[tauri::command]
fn track_meta_cmd(path: String) -> Result<TrackMeta, String> {
    let p = PathBuf::from(&path);
    if !p.is_file() {
        return Err(format!("檔案不存在：{path}"));
    }
    Ok(read_track_meta(&p))
}

/// 讀取單一音訊檔的標籤並即時寫入 SQLite 音樂庫。
/// 根因修復：舊版「加入歌曲」只呼叫 track_meta_cmd，標籤讀完就丟，
/// 從來沒有寫入資料庫，所以單首加入的歌關閉程式後必定消失；
/// 只有整個資料夾掃描（scan_folder_cmd）才有 upsert。
/// 現在單首加入亦即時持久化，重開後可由 load_library_cmd 還原。
#[tauri::command]
fn upsert_track_cmd(path: String, state: State<AppState>) -> Result<Vec<TrackMeta>, String> {
    let p = PathBuf::from(real_path_of(&path));
    if !p.is_file() {
        return Err(format!("檔案不存在：{path}"));
    }
    let metas = if is_cue_path(&p) { read_cue_metas_cue(&p, cue_flags(&state.store).0) } else { read_track_metas_cue(&p, cue_flags(&state.store).0) };
    let stored: Vec<StoredTrack> = metas.iter().map(stored_from_meta).collect();
    state.store.upsert_tracks(&stored, true)?;
    Ok(metas)
}

/// 原生拖放入口：前端收到 Tauri 拖放事件（絕對路徑）後呼叫。
/// 資料夾 → 遞迴掃描並寫入資料庫；音訊檔 → 讀標籤並寫入資料庫；
/// 圖片 → 以 FolderImage 回傳供前端配對；歌詞檔 → 以路徑回傳，
/// 前端再經 read_lyric_cmd 讀內容配對。絕不經 blob URL、不觸發
/// WebView2 的「上傳檔案到此網站」確認（該確認是瀏覽器在網頁以
/// getAsFileSystemHandle() 讀拖放檔案時彈出的；原生路徑不會彈出）。
/// 注意：路徑原樣傳入、原樣存入——不做任何 slice / strip / 正規化，
/// 絕對路徑（例如 F:\music\…）的磁碟機字母一定保留。
/// 拖放雙路去重：同一批路徑 3 秒內第二路返快取結果，唔掃第二次。
fn add_dropped_paths_cached(state: &AppState, paths: &[String]) -> Result<library::ScanResult, String> {
    add_dropped_paths_cached_parts(&state.store, &state.drop_last, paths)
}
fn add_dropped_paths_cached_parts(store: &store::Store, drop_last: &Mutex<Option<(String, Instant, library::ScanResult)>>, paths: &[String]) -> Result<library::ScanResult, String> {
    let sig = paths.join("|").to_lowercase();
    // 全程持鎖串行化：兩路同時到，第二路等第一路掃完再食快取，
    // 唔會並行掃兩次（封面 tmp 檔亦唔會撞）。
    let mut g = drop_last.lock().map_err(|e| e.to_string())?;
    if let Some((s, at, result)) = &*g {
        if *s == sig && at.elapsed() < Duration::from_secs(3) { return Ok(result.clone()); }
    }
    let result = add_dropped_paths(store, paths)?;
    *g = Some((sig, Instant::now(), result.clone()));
    Ok(result)
}

#[tauri::command(async)]
fn add_dropped_paths_cmd(paths: Vec<String>, state: State<AppState>) -> Result<ScanResult, String> {
    let r = add_dropped_paths_cached(&state, &paths);
    let first = paths.first().cloned().unwrap_or_default();
    match &r {
        Ok(result) => record_drop_diag(
            &state,
            "command",
            paths.len(),
            &first,
            &format!(
                "前端事件路：已掃描 {} 首（{} 個資料夾），圖片 {} 張，歌詞 {} 個",
                result.tracks.len(),
                result.folders_scanned,
                result.images.len(),
                result.lyrics.len()
            ),
        ),
        Err(e) => record_drop_diag(&state, "command", paths.len(), &first, &format!("前端事件路處理失敗：{e}")),
    }
    r
}

/// 拖放 / 媒體鍵診斷：前端每 3 秒讀一次，顯示喺 Settings → 說明。
/// 呢條路經 invoke，唔依賴任何前端事件監聽——就算 tauri://drag-drop
/// 或 mp-drop-done 監聽器註冊失敗，Rust 側收到嘅拖放一樣睇到。
/// 前端同步 SMTC metadata / 播放狀態 / timeline（v1.0.21）。
#[tauri::command]
fn update_smtc_cmd(update: smtc::SmtcUpdate, state: State<AppState>) -> String {
    smtc::update(&state.smtc, &update)
}

#[tauri::command]
fn get_app_diag_cmd(state: State<AppState>) -> AppDiag {
    let (ds, dd) = state.discord.status_detail();
    AppDiag {
        drop: state.drop_diag.lock().ok().and_then(|g| g.clone()),
        smtc_status: state
            .smtc
            .diag
            .lock()
            .map(|g| g.status.clone())
            .unwrap_or_default(),
        media_key_last: state
            .smtc
            .diag
            .lock()
            .ok()
            .and_then(|g| g.last_button.clone()),
        discord_status: serde_json::to_string(&ds).unwrap_or_else(|_| "\"unknown\"".to_string()),
        discord_detail: dd,
        audio_session_diag: audio_devices::audio_session_diag(),
    }
}

/// 安裝完整性檢查結果（v1.0.17，設定 → 診斷「檢查更新」一併跑）。
/// 只查得到「截斷 / 半套安裝」呢類硬傷：exe 大細異常細、必要檔案
/// 唔見、前端同 Rust 版本對唔上、上次更新中斷留低嘅 .old。前端係
/// 內嵌喺 exe 入面，舊 exe 就係舊介面，updater 會再 offer 更新，
/// 所以唔使亦唔應該喺呢度扮查到「版本係咪最新」——嗰樣交返
/// updater check()。唔加 sha2 依賴：冇官方 hash 可對照，計 hash
/// 冇得驗證真偽，唔扮有。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct InstallIntegrity {
    /// Rust 側編譯版本（Cargo.toml），前端同自己嘅 UI 版本字串對照。
    version: String,
    exe_path: String,
    exe_size: u64,
    /// exe 修改時間（unix 秒），查唔到回 None。
    exe_modified_secs: Option<u64>,
    /// 必要檔案齊唔齊（missing 為空即 true）。
    files_ok: bool,
    missing: Vec<String>,
    /// exe 旁邊有冇上次更新中斷留低嘅 music-player.exe.old。
    leftover_old: bool,
}

#[tauri::command]
fn install_integrity_cmd() -> InstallIntegrity {
    let exe = std::env::current_exe().unwrap_or_default();
    let meta = std::fs::metadata(&exe).ok();
    let exe_size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let exe_modified_secs = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    let dir = exe.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    // Tauri NSIS 安裝出嚟就係 exe + uninstall.exe 兩個檔（WebView2
    // 用 downloadBootstrapper，冇 WebView2Loader.dll 要查，查咗會
    // 誤報）。本機開發 / target 目錄直接行嗰陣冇 uninstall.exe，
    // 前端會用軟性措辭講明可忽略。
    let mut missing = Vec::new();
    if !dir.join("uninstall.exe").is_file() {
        missing.push("uninstall.exe".to_string());
    }
    InstallIntegrity {
        version: env!("CARGO_PKG_VERSION").to_string(),
        exe_path: exe.to_string_lossy().to_string(),
        exe_size,
        exe_modified_secs,
        files_ok: missing.is_empty(),
        missing,
        leftover_old: dir.join("music-player.exe.old").is_file(),
    }
}

/// 開最新版下載頁（完整性檢查有警告嗰陣前端先顯示個掣）。
/// URL 寫死喺 Rust，唔收前端傳入嘅任意網址。
#[tauri::command]
fn open_latest_release_cmd() -> Result<(), String> {
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg("https://github.com/ark1k/player/releases/latest")
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        Err("此平台不支援開啟下載頁".to_string())
    }
}

/// 原生版遷移狀態（v1.0.52）：原生版安裝位置與搬移標記。
/// 原生版首次開啟完成音樂庫定格搬移後，會在
/// %APPDATA%\Music Player Native\ 寫入 migration.json 與
/// library-frozen.json；兩者齊全才算搬移完成，刪除舊版程式
/// 的守衛以此為準，不以「安裝檔已執行」為準。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct NativeMigrationStatus {
    installed: bool,
    migrated: bool,
}

fn native_migration_status() -> NativeMigrationStatus {
    let installed = std::env::var_os("LOCALAPPDATA")
        .map(|d| {
            PathBuf::from(d)
                .join("MusicPlayerNative")
                .join("current")
                .join("MusicPlayerNative.exe")
                .is_file()
        })
        .unwrap_or(false);
    let migrated = std::env::var_os("APPDATA")
        .map(|d| {
            let dir = PathBuf::from(d).join("Music Player Native");
            dir.join("migration.json").is_file()
                && dir.join("library-frozen.json").is_file()
        })
        .unwrap_or(false);
    NativeMigrationStatus { installed, migrated }
}

#[tauri::command]
fn native_migration_status_cmd() -> NativeMigrationStatus {
    native_migration_status()
}

/// 下載原生版安裝檔並執行（v1.0.52）。
/// 安裝檔網址不寫死版本：先問 GitHub API 原生版 repo 的最新
/// release，找 *-Setup.exe 資產，將來原生版出新版本亦跟得到；
/// API 失敗時退回已知的 v1.0.1 安裝檔網址。只下載安裝檔，
/// 不上載任何用戶資料。進度經 native-update-progress 事件
/// 回報前端（downloaded / total bytes，total 0 = 未知）。
#[tauri::command]
async fn download_native_installer_cmd(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        download_native_installer(&app)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn resolve_native_installer_url(agent: &ureq::Agent) -> String {
    const FALLBACK: &str = "https://github.com/ark1k/player-native/releases/download/native-v1.0.1/Music-Player-Native-v1.0.1-Setup.exe";
    let resp = agent
        .get("https://api.github.com/repos/ark1k/player-native/releases/latest")
        .set("User-Agent", "MusicPlayer")
        .set("Accept", "application/vnd.github+json")
        .call();
    if let Ok(resp) = resp {
        if let Ok(text) = resp.into_string() {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(assets) = json.get("assets").and_then(|a| a.as_array()) {
                for asset in assets {
                    let name = asset.get("name").and_then(|n| n.as_str()).unwrap_or("");
                    if name.ends_with("-Setup.exe") {
                        if let Some(url) =
                            asset.get("browser_download_url").and_then(|u| u.as_str())
                        {
                            if url.starts_with("https://github.com/ark1k/player-native/") {
                                return url.to_string();
                            }
                        }
                    }
                }
            }
            }
        }
    }
    FALLBACK.to_string()
}

fn download_native_installer(app: &AppHandle) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("此平台不支援下載新版安裝程式".to_string())
    }
    #[cfg(windows)]
    {
        use std::io::{Read, Write};
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(60))
            .build();
        let url = resolve_native_installer_url(&agent);
        let resp = agent
            .get(&url)
            .set("User-Agent", "MusicPlayer")
            .call()
            .map_err(|e| format!("下載失敗：{}", e))?;
        let total: u64 = resp
            .header("Content-Length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let dest = std::env::temp_dir().join("MusicPlayerNative-Setup.exe");
        let mut file = std::fs::File::create(&dest)
            .map_err(|e| format!("無法寫入暫存檔案：{}", e))?;
        let mut reader = resp.into_reader();
        let mut buf = [0u8; 65536];
        let mut downloaded: u64 = 0;
        let mut last_emit: u64 = 0;
        let mut head = [0u8; 2];
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("下載中斷：{}", e))?;
            if n == 0 {
                break;
            }
            if downloaded == 0 && n >= 2 {
                head = [buf[0], buf[1]];
            }
            file.write_all(&buf[..n])
                .map_err(|e| format!("無法寫入暫存檔案：{}", e))?;
            downloaded += n as u64;
            if downloaded - last_emit >= 262144 {
                last_emit = downloaded;
                let _ = app.emit(
                    "native-update-progress",
                    serde_json::json!({ "downloaded": downloaded, "total": total }),
                );
            }
        }
        drop(file);
        let _ = app.emit(
            "native-update-progress",
            serde_json::json!({ "downloaded": downloaded, "total": total }),
        );
        // 基本完整性把關：安裝檔數十 MB 且為 PE 執行檔（MZ 開頭），
        // 太細或格式不對即當下載損壞，不執行。
        if downloaded < 10 * 1024 * 1024 || head != [b'M', b'Z'] {
            let _ = std::fs::remove_file(&dest);
            return Err("下載的安裝程式不完整，請稍後再試。".to_string());
        }
        std::process::Command::new(&dest)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("無法啟動安裝程式：{}", e))
    }
}

/// 刪除舊版程式（v1.0.52，用戶在更新彈窗剔選後才會走到這裡）。
/// 守衛全部通過才執行：原生版已安裝、音樂庫搬移標記齊全、
/// 目前執行檔確實是舊版 music-player.exe、同資料夾有 NSIS 的
/// uninstall.exe（即正式安裝版，不是開發／免安裝副本）、程式
/// 資料夾不是磁碟根目錄、也不是音樂庫資料所在的
/// %APPDATA%\Music Player。實際刪除交給延遲 PowerShell 腳本：
/// 等本程式退出、檔案鎖釋放後，只刪已知的舊版程式檔案
/// （music-player.exe、uninstall.exe、music-player.exe.old），
/// 再移除指向該執行檔的桌面／開始功能表捷徑，資料夾空了才
/// 移除資料夾。歌曲與 %APPDATA%\Music Player 資料永不觸碰。
/// 路徑經環境變數傳給腳本，不拼入腳本文字，避免引號問題。
#[tauri::command]
fn delete_old_program_cmd(app: AppHandle) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("此平台不支援刪除舊版程式".to_string())
    }
    #[cfg(windows)]
    {
        let status = native_migration_status();
        if !status.installed {
            return Err("尚未偵測到新版程式，不會刪除舊版。".to_string());
        }
        if !status.migrated {
            return Err("新版尚未完成音樂庫搬移，不會刪除舊版。".to_string());
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe_name = exe
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if exe_name != "music-player.exe" {
            return Err("目前執行檔不是舊版程式，不會刪除。".to_string());
        }
        let dir = exe
            .parent()
            .map(|d| d.to_path_buf())
            .ok_or_else(|| "無法確認舊版程式位置，不會刪除。".to_string())?;
        if dir.parent().is_none() {
            return Err("舊版程式位置異常，不會刪除。".to_string());
        }
        if !dir.join("uninstall.exe").is_file() {
            return Err("這不是正式安裝的舊版程式，請自行刪除程式檔案。".to_string());
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let data_dir = PathBuf::from(appdata).join("Music Player");
            if dir == data_dir {
                return Err("程式位置與音樂庫資料重疊，不會刪除。".to_string());
            }
        }
        let script_path = std::env::temp_dir().join("mp-delete-old-program.ps1");
        let script = concat!(
            "$ErrorActionPreference='SilentlyContinue'\n",
            "$exe=$env:MP_OLD_EXE; $dir=$env:MP_OLD_DIR\n",
            "for($i=0;$i -lt 120;$i++){\n",
            "  Remove-Item -LiteralPath $exe -Force\n",
            "  if(-not (Test-Path -LiteralPath $exe)){break}\n",
            "  Start-Sleep -Seconds 1\n",
            "}\n",
            "if(Test-Path -LiteralPath $exe){exit 1}\n",
            "Remove-Item -LiteralPath (Join-Path $dir 'uninstall.exe') -Force\n",
            "Remove-Item -LiteralPath (Join-Path $dir 'music-player.exe.old') -Force\n",
            "$shell=New-Object -ComObject WScript.Shell\n",
            "$places=@([Environment]::GetFolderPath('Desktop'),",
            "[Environment]::GetFolderPath('Programs'),",
            "[Environment]::GetFolderPath('CommonDesktopDirectory'),",
            "[Environment]::GetFolderPath('CommonPrograms'))\n",
            "foreach($place in $places){\n",
            "  if(-not $place){continue}\n",
            "  Get-ChildItem -LiteralPath $place -Filter '*.lnk' -Recurse -Depth 2 | ForEach-Object {\n",
            "    try{ if($shell.CreateShortcut($_.FullName).TargetPath -eq $exe){ Remove-Item -LiteralPath $_.FullName -Force } }catch{}\n",
            "  }\n",
            "}\n",
            "if((Get-ChildItem -LiteralPath $dir -Force | Measure-Object).Count -eq 0){\n",
            "  Remove-Item -LiteralPath $dir -Force\n",
            "}\n",
            "Remove-Item -LiteralPath $MyInvocation.MyCommand.Path -Force\n",
        );
        std::fs::write(&script_path, script)
            .map_err(|e| format!("無法建立刪除腳本：{}", e))?;
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
            ])
            .arg(&script_path)
            .env("MP_OLD_EXE", &exe)
            .env("MP_OLD_DIR", &dir)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("無法啟動刪除程序：{}", e))?;
        // 腳本在等檔案鎖釋放；本程式隨即退出，讓它完成刪除。
        let app2 = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            app2.exit(0);
        });
        Ok(())
    }
}

/// 自訂背景圖：前端將 FileReader 讀出嘅 data URL 傳入，Rust 複製到
/// %APPDATA%/Music Player/backgrounds/custom-bg.<ext> 永久儲存，
/// 回傳絕對路徑；前端再將呢條路徑存入設定 player.bg_image。
#[tauri::command]
fn save_background_image_cmd(data_url: String) -> Result<String, String> {
    save_background_image(&data_url)
}

/// 刪走已存嘅自訂背景圖，同時清走設定 player.bg_image。
#[tauri::command]
fn save_playlist_cover_cmd(playlist_id: String, data_url: String) -> Result<String, String> {
    save_playlist_cover(&playlist_id, &data_url)
}
#[tauri::command]
fn clear_playlist_cover_cmd(playlist_id: String) -> Result<(), String> {
    clear_playlist_cover(&playlist_id)
}
#[tauri::command]
fn save_custom_icon_cmd(data_url: String) -> Result<String, String> {
    save_custom_icon(&data_url)
}

#[tauri::command]
fn clear_background_image_cmd(state: State<AppState>) -> Result<(), String> {
    clear_background_image()?;
    state.store.set_setting("player.bg_image", "")?;
    Ok(())
}

/// 前端 HTML5 拖放路回報：瀏覽器層收到拖放（即係原生路徑未攔截到），
/// 記低佢，等用戶喺診斷度睇到「事件有入到網頁，但冇絕對路徑、加唔到歌」。
#[tauri::command]
fn note_html5_drop_cmd(count: usize, first_name: String, state: State<AppState>) {
    record_drop_diag(
        &state,
        "html5",
        count,
        &first_name,
        "瀏覽器層收到拖放（原生路徑未攔截），未有絕對路徑所以加唔到歌；請改用「加入歌曲 / 加入整個資料夾」按鈕",
    );
}

/// 拖放共用實作（command 與視窗事件共用）：傳入的路徑字串原封不動
/// 經 PathBuf 轉成檔案系統路徑，scan / read_track_meta 再以
/// to_string_lossy() 原樣寫回，絕對路徑不會被截短或去頭。
fn add_dropped_paths(store: &Store, paths: &[String]) -> Result<ScanResult, String> {
    use library::{folder_image, AUDIO_EXTS, IMAGE_EXTS, LYRIC_EXTS};
    let mut result = ScanResult { tracks: vec![], images: vec![], lyrics: vec![], folders_scanned: 0 };
    for raw in paths {
        let p = PathBuf::from(raw);
        if p.is_dir() {
            let sub = scan_folder_cue(&p, 8, cue_flags(store).0);
            let stored: Vec<StoredTrack> = sub.tracks.iter().map(stored_from_meta).collect();
            // 拖放係用戶主動加入：移除過嘅歌拖返入嚟要返嚟。
            store.upsert_tracks(&stored, true)?;
            store.add_folder(raw)?;
            result.folders_scanned += sub.folders_scanned;
            result.tracks.extend(sub.tracks);
            result.images.extend(sub.images);
            result.lyrics.extend(sub.lyrics);
        } else if p.is_file() {
            let ext = p
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if AUDIO_EXTS.contains(&ext.as_str()) || ext == "cue" {
                let metas = if ext == "cue" { read_cue_metas_cue(&p, cue_flags(store).0) } else { read_track_metas_cue(&p, cue_flags(store).0) };
                let stored: Vec<StoredTrack> = metas.iter().map(stored_from_meta).collect();
                store.upsert_tracks(&stored, true)?;
                result.tracks.extend(metas);
            } else if IMAGE_EXTS.contains(&ext.as_str()) {
                let mut img = folder_image(&p);
                img.folder = library::parent_folder(raw);
                result.images.push(img);
            } else if LYRIC_EXTS.contains(&ext.as_str()) {
                result.lyrics.push(p.to_string_lossy().to_string());
            }
        }
    }
    Ok(result)
}

/// Rust 拖放完成後發俾前端的 payload：原拖放路徑（供前端去重用）
/// 加上掃描結果（ScanResult 本身已是 Serialize）。前端收到後合併
/// 入歌單並 toast 講明加咗幾多首。
#[derive(Debug, Clone, Serialize)]
struct DropDonePayload {
    paths: Vec<String>,
    /// 放手位置（物理像素）：前端按落點插入新歌，tauri://drag-drop
    /// 嗰路漏咗嗰陣用呢個後備座標計插入行。
    drop_x: Option<f64>,
    drop_y: Option<f64>,
    #[serde(flatten)]
    result: ScanResult,
}

/// 中央歌詞資料夾資訊：實際用緊邊條路徑、係咪後備路徑、exe 所在目錄。
/// 前端喺「設定 → 說明」顯示，等用戶搵到啲 .lrc 檔。
#[derive(Debug, Clone, Serialize)]
struct LyricsDirInfo {
    path: String,
    fallback: bool,
    exe_dir: Option<String>,
}

#[tauri::command]
fn get_lyrics_dir_cmd() -> Result<LyricsDirInfo, String> {
    let (dir, fallback) = lyrics::lyrics_dir();
    Ok(LyricsDirInfo {
        path: dir.to_string_lossy().to_string(),
        fallback,
        exe_dir: lyrics::exe_dir().map(|p| p.to_string_lossy().to_string()),
    })
}

#[derive(Debug, Clone, Serialize)]
struct CentralLyric {
    path: String,
    text: String,
}

/// 讀取中央歌詞資料夾入面對應呢首歌嘅 .lrc（讀取優先次序第 1 位）。
/// 搵唔到就返 None，前端再按次序試同名檔 → DB 快取 → 上網搵。
#[tauri::command]
fn get_central_lyric_cmd(song_path: String, artist: String) -> Result<Option<CentralLyric>, String> {
    let p = PathBuf::from(&song_path);
    match lyrics::find_central_lyric(&p, &artist) {
        Some(path) => {
            // 濾走擁有權標記行，前端同其他播放器唔應該見到佢。
            let text = lyrics::strip_marker(&lyrics::read_text_file(&path)?);
            Ok(Some(CentralLyric {
                path: path.to_string_lossy().to_string(),
                text,
            }))
        }
        None => Ok(None),
    }
}


/// 讀歌曲檔內嵌歌詞（舊音樂庫切歌即時補讀）。CUE 分曲唔套用
/// 成個檔嘅內嵌歌詞，避免成張專輯歌詞落晒每一首分曲。
#[tauri::command]
fn get_embedded_lyric_cmd(song_path: String) -> Result<Option<String>, String> {
    if song_path.rsplit_once("#cue:").is_some_and(|(_, no)| !no.is_empty() && no.chars().all(|c| c.is_ascii_digit())) {
        return Ok(None);
    }
    Ok(embedded_lyrics_for_audio(&PathBuf::from(&song_path)))
}

/// 寫入中央歌詞 + DB 快取：只喺編輯 / 新加 / 匯出嗰陣呼叫。
/// 上網搵返嚟嘅歌詞唔會行呢條路（快取開關開咗都只入 DB，唔寫中央檔）。檔名按防撞規則決定，
/// 兩首同名唔同資料夾嘅歌唔會共用一個 .lrc 檔。
#[tauri::command]
fn save_central_lyric_cmd(
    song_path: String,
    artist: String,
    text: String,
    state: State<AppState>,
) -> Result<String, String> {
    if text.trim().is_empty() {
        return Err("歌詞為空白".to_string());
    }
    if text.len() > 200_000 {
        return Err("歌詞太長".to_string());
    }
    let p = PathBuf::from(&song_path);
    let out = lyrics::central_lyric_path_for(&p, &artist);
    // 第一行寫擁有權標記，等以後分得出呢個檔屬於邊首歌（防撞判斷用）。
    let with_marker = format!("[x-song-path:{}]\n{}", song_path, lyrics::strip_marker(&text));
    std::fs::write(&out, &with_marker).map_err(|e| e.to_string())?;
    // DB 快取：同一首歌以後就算中央 .lrc 唔見咗，都仲讀到呢個版本。
    let _ = state.store.set_lyrics_cache(&song_path, &text);
    Ok(out.to_string_lossy().to_string())
}


/// 寫入在線歌詞快取：前端只喺用戶開咗「快取在線歌詞」嗰陣呼叫；
/// Rust 嗰邊保證唔覆蓋編輯過嘅快取（見 store.rs）。
#[tauri::command]
fn set_online_lyrics_cache_cmd(
    song_path: String,
    text: String,
    state: State<AppState>,
) -> Result<(), String> {
    if text.trim().is_empty() || text.len() > 200_000 {
        return Err("歌詞為空白或太長".to_string());
    }
    state.store.set_online_lyrics_cache(&song_path, &text)
}

/// 在線歌詞快取統計（設定 → 歌詞顯示大細 / 首數）。
#[tauri::command]
fn online_lyrics_cache_stats_cmd(
    state: State<AppState>,
) -> Result<store::LyricsCacheStats, String> {
    state.store.online_lyrics_cache_stats()
}

/// 清除在線歌詞快取（編輯過嘅快取同中央 .lrc 唔受影響）。
#[tauri::command]
fn clear_online_lyrics_cache_cmd(state: State<AppState>) -> Result<u64, String> {
    state.store.clear_online_lyrics_cache()
}

/// 清除單一首歌嘅在線歌詞快取（手動重新搜尋前硬清，v1.0.18）：
/// 只清在線快取，編輯快取、中央 .lrc 同偏移唔受影響。
#[tauri::command]
fn clear_online_lyrics_cache_for_song_cmd(
    song_path: String,
    state: State<AppState>,
) -> Result<u64, String> {
    state.store.clear_online_lyrics_cache_for_song(&song_path)
}

/// 逐首歌詞同步偏移（秒，±10）：歌詞頁 +/- 掣即時寫庫。
#[tauri::command]
fn set_lyrics_offset_cmd(
    song_path: String,
    offset: f64,
    state: State<AppState>,
) -> Result<(), String> {
    state.store.set_lyrics_offset(&song_path, offset)
}

/// 讀取歌詞檔內容（供原生拖放的 .lrc/.txt 用）。
#[tauri::command]
fn read_lyric_cmd(path: String) -> Result<String, String> {
    let p = std::path::Path::new(&path);
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if ext != "lrc" && ext != "txt" {
        return Err("只可以讀取 .lrc / .txt 歌詞檔".to_string());
    }
    let meta = std::fs::metadata(p).map_err(|e| e.to_string())?;
    if meta.len() > 2 * 1024 * 1024 {
        return Err("歌詞檔太大".to_string());
    }
    lyrics::read_text_file(p)
}

/// 將單獨拖放的圖片釘選為某首歌的封面，並寫入資料庫（重開保留）。
#[tauri::command]
fn set_pinned_cover_cmd(song_path: String, cover_path: String, state: State<AppState>) -> Result<Option<String>, String> {
    state.store.set_pinned_cover(&song_path, &cover_path)?;
    Ok(cover_thumb_for_file(std::path::Path::new(&cover_path)))
}

/// 從音樂庫刪除一首歌（只刪索引，不刪檔案本身），並同步清出播放清單。
#[tauri::command]
fn delete_track_cmd(path: String, state: State<AppState>) -> Result<(), String> {
    state.store.delete_track(&path)
}

/// 清空音樂庫索引（只刪索引與播放清單內的歌，不刪檔案本身）。
#[tauri::command]
fn clear_library_cmd(state: State<AppState>) -> Result<(), String> {
    state.store.clear_library()
}

// ---------- 背景 / 效能 ----------

#[tauri::command]
fn set_background_mode_cmd(background: bool, state: State<AppState>) -> Result<PowerMode, String> {
    state.perf.set_background(background);
    Ok(state.perf.mode())
}

#[tauri::command]
fn get_resource_usage_cmd(state: State<AppState>) -> Result<ResourceUsage, String> {
    Ok(state.perf.resource_usage())
}

#[tauri::command]
fn get_update_interval_cmd(state: State<AppState>) -> Result<u64, String> {
    Ok(state.perf.update_interval_ms())
}


/// 偵測 MP4/M4A 檔案實際 codec（stsd + esds），俾播放診斷顯示，
/// 唔使再估係咪 ALAC。只讀頭尾，唔成個檔載入。
#[tauri::command(async)]
fn probe_audio_codec_cmd(path: String) -> Result<decode::CodecInfo, String> {
    decode::probe_audio_codec(std::path::Path::new(real_path_of(&path)))
}

/// 原生解碼後備：Chromium 解唔到嘅檔案（ALAC 等）用 Symphonia
/// 解碼成 WAV 快取檔，回傳快取路徑俾前端經 asset 協定播放。
/// 解碼係 CPU 工作，放 spawn_blocking 唔好阻塞 UI 執行緒。
#[tauri::command]
async fn decode_audio_cmd(path: String) -> Result<decode::DecodeResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        decode::decode_to_wav(std::path::Path::new(real_path_of(&path)))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn spectrum_allowed_cmd(state: State<AppState>) -> Result<bool, String> {
    Ok(state.perf.spectrum_allowed())
}

/// 清除封面縮圖快取（%APPDATA%/Music Player/thumbs/），釋放磁碟空間。
/// 只刪縮圖，不刪音樂庫索引、不刪歌曲。
#[tauri::command(async)]
fn clear_cover_cache_cmd(state: State<AppState>) -> Result<u64, String> {
    let dir = store::Store::cache_dir();
    let mut freed: u64 = 0;
    if dir.is_dir() {
        for entry in std::fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let p = entry.path();
            if p.is_file() {
                freed += entry.metadata().map(|m| m.len()).unwrap_or(0);
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    let _ = state;
    Ok(freed)
}

/// 解碼快取大細 + 檔案數（設定 → 效能）。
#[tauri::command]
fn decode_cache_size_cmd() -> decode::DecodeCacheStats {
    decode::decode_cache_stats()
}

/// 清除解碼快取；keep_path 係播緊嗰首正用緊嘅快取檔，跳過唔刪。
#[tauri::command(async)]
fn clear_decode_cache_cmd(keep_path: Option<String>) -> decode::DecodeCacheClearResult {
    let keep = keep_path.as_deref().map(std::path::Path::new);
    decode::clear_decode_cache(keep)
}

#[tauri::command]
fn cache_size_cmd() -> Result<u64, String> {
    let dir = store::Store::cache_dir();
    let mut total: u64 = 0;
    if dir.is_dir() {
        for entry in std::fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            total += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    Ok(total)
}

// ---------- Discord ----------

#[tauri::command(async)]
fn discord_connect_cmd(client_id: String, state: State<AppState>) -> Result<DiscordStatus, String> {
    state.discord.set_client_id(&client_id);
    state.store.set_setting("discord.client_id", &client_id)?;
    Ok(state.discord.connect())
}

#[tauri::command(async)]
fn discord_set_activity_cmd(
    activity: Activity,
    force: bool,
    seq: Option<u64>,
    state: State<AppState>,
) -> Result<DiscordStatus, String> {
    // 背景節流在 discord.rs 內再守一次，此處不再重送。
    let _ = state.perf.discord_throttle_secs();
    Ok(state.discord.set_activity_seq(&activity, force, seq))
}

/// 封面上載臨時圖床，回傳 Discord 卡片用嘅圖片連結。
/// 優先俾封面檔路徑，Rust 直接讀檔裁切縮圖，唔經前端 canvas
/// （asset 封面冇 CORS 標記嗰陣 canvas 會被污染、靜默失敗）；
/// 冇路徑（blob 封面）先至用 base64。結果 / 失敗原因寫入
/// Discord 診斷，唔再靜默冇圖。
#[tauri::command(async)]
async fn discord_upload_cover_cmd(
    cover_path: Option<String>,
    base64: Option<String>,
    state: State<'_, AppState>,
) -> Result<CoverUpload, String> {
    let result = tauri::async_runtime::spawn_blocking(move || {
        if let Some(path) = cover_path.filter(|p| !p.trim().is_empty()) {
            discord::upload_cover_from_path(&path)
        } else if let Some(b64) = base64.filter(|b| !b.is_empty()) {
            discord::upload_cover_jpeg(&b64)
        } else {
            Err("沒有封面可上載".to_string())
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    match &result {
        Ok(up) => state.discord.note_cover(&up.detail),
        Err(e) => state.discord.note_cover(&format!("上載失敗：{}", e)),
    }
    result
}

#[tauri::command(async)]
fn discord_clear_cmd(seq: Option<u64>, state: State<AppState>) -> Result<DiscordStatus, String> {
    Ok(state.discord.clear_activity_seq(seq))
}

#[tauri::command]
fn discord_status_cmd(state: State<AppState>) -> Result<DiscordStatus, String> {
    Ok(state.discord.status_detail().0)
}

// ---------- 視窗 / 匣 ----------

/// v1.0.5：開迷你播放器嗰陣收起主視窗，淨係留返迷你播放器喺畫面
/// （舊版只係 show / hide 迷你視窗，主視窗繼續開住，兩個視窗一齊
/// 喺畫面度）。反之，收起迷你播放器嗰陣要返返主視窗，唔可以兩個
/// 都收起、令程式睇落消失咗。
/// 迷你視窗可見度改變時通知主視窗前端同步掣嘅 active 狀態
/// （v1.0.22）：之前喺迷你視窗撳關閉／展開、系統匣開迷你，
/// 主視窗 miniOn 唔知，底部迷你掣開完熄返仲著住燈。
fn emit_mini_visibility(app: &AppHandle, visible: bool) {
    let _ = app.emit("mp-mini-visibility", visible);
}

#[tauri::command]
fn toggle_mini_player_cmd(app: AppHandle) -> Result<bool, String> {
    let win = app
        .get_webview_window("mini-player")
        .ok_or("找不到迷你播放器視窗")?;
    let visible = win.is_visible().map_err(|e| e.to_string())?;
    if visible {
        win.hide().map_err(|e| e.to_string())?;
        if let Some(main) = app.get_webview_window("main") {
            let _ = main.show();
            let _ = main.set_focus();
        }
        emit_mini_visibility(&app, false);
        Ok(false)
    } else {
        win.show().map_err(|e| e.to_string())?;
        win.set_focus().map_err(|e| e.to_string())?;
        if let Some(main) = app.get_webview_window("main") {
            let _ = main.hide();
        }
        emit_mini_visibility(&app, true);
        Ok(true)
    }
}

/// v1.0.5：由迷你播放器嘅關閉掣呼叫——收起迷你視窗，返返主視窗。
/// （迷你視窗自己 hide 唔到主視窗，唔經呢度主視窗會繼續收起，
/// 程式睇落消失咗。）
#[tauri::command]
fn show_main_window_cmd(app: AppHandle) -> Result<(), String> {
    if let Some(main) = app.get_webview_window("main") {
        main.show().map_err(|e| e.to_string())?;
        main.set_focus().map_err(|e| e.to_string())?;
    }
    if let Some(mini) = app.get_webview_window("mini-player") {
        let _ = mini.hide();
    }
    emit_mini_visibility(&app, false);
    Ok(())
}

#[tauri::command]
fn quit_app_cmd(app: AppHandle) {
    app.exit(0);
}

/// 最小化 / 最大化切換：前端 JS 的 getCurrentWindow() 有機會在
/// Tauri 未注入時攞到 null（setupTitleBar 只在 script 尾跑一次），
/// 令最小化、最大化撳落去完全冇反應（關閉行得通係因為佢走 Rust
/// quit_app_cmd）。呢兩個指令由 Rust 直接攞 "main" 視窗，唔依賴
/// 前端攞到的 window 物件，係可靠的後備路徑。
/// 拖動主視窗：前端 mousedown 後備路。視窗最大化嗰陣先還原再拖——
/// JS startDragging() 對最大化視窗冇反應，呢度係唯一可以由最大化
/// 直接拖郁視窗的路。由前端 doStartDrag() 呼叫（JS 失敗時自動改行呢條路）。
#[tauri::command]
fn start_drag_cmd(app: AppHandle) -> Result<(), String> {
    let win = app.get_webview_window("main").ok_or("找不到主視窗")?;
    if win.is_maximized().unwrap_or(false) {
        win.unmaximize().map_err(|e| e.to_string())?;
    }
    win.start_dragging().map_err(|e| e.to_string())
}


/// 手動重新整理順便釋放 WebView2 快取（v1.0.50-beta1.1）：清磁碟/
/// Cache Storage 快取，並短暫將記憶體目標降至 LOW 促使 renderer
/// 還返閒置記憶體，2 秒後回復 NORMAL。唔重載頁面、唔郁播放中
/// 嘅音訊元素，所以播放唔中斷；可能短暫卡頓。舊 WebView2 runtime
/// 冇 ICoreWebView2_19 就跳過記憶體目標嗰步。
#[tauri::command]
async fn clear_webview_cache_cmd(app: AppHandle) -> Result<String, String> {
    #[cfg(windows)]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            ICoreWebView2Profile2, ICoreWebView2_13, ICoreWebView2_19,
            COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE,
            COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE,
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        };
        use webview2_com::ClearBrowsingDataCompletedHandler;
        use windows_core::Interface;
        let win = app.get_webview_window("main").ok_or("找不到主視窗")?;
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        win.with_webview(move |wv| {
            let mut notes: Vec<&str> = Vec::new();
            unsafe {
                if let Ok(core) = wv.controller().CoreWebView2() {
                    if let Ok(c19) = core.cast::<ICoreWebView2_19>() {
                        if c19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW).is_ok() {
                            notes.push("記憶體目標已降至低");
                        }
                    }
                    if let Ok(profile) = core.cast::<ICoreWebView2_13>().and_then(|c| c.Profile()).and_then(|p| p.cast::<ICoreWebView2Profile2>()) {
                        let kinds = COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE
                            | COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE;
                        let handler = ClearBrowsingDataCompletedHandler::create(Box::new(|_| Ok(())));
                        if profile.ClearBrowsingData(kinds, &handler).is_ok() {
                            notes.push("快取清理已開始");
                        }
                    }
                }
            }
            let _ = tx.send(if notes.is_empty() { "此 WebView2 版本不支援".into() } else { notes.join("、") });
        }).map_err(|e| e.to_string())?;
        let note = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap_or_else(|_| "已要求清理".into());
        // 2 秒後回復 NORMAL，免長期低記憶體目標拖慢捲動/解碼。
        let app2 = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            if let Some(w) = app2.get_webview_window("main") {
                let _ = w.with_webview(|wv| unsafe {
                    if let Ok(core) = wv.controller().CoreWebView2() {
                        if let Ok(c19) = core.cast::<ICoreWebView2_19>() {
                            let _ = c19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
                        }
                    }
                });
            }
        });
        Ok(note)
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Ok("非 Windows 版不適用".into())
    }
}

#[tauri::command]
fn minimize_window_cmd(app: AppHandle) -> Result<(), String> {
    let win = app.get_webview_window("main").ok_or("找不到主視窗")?;
    win.minimize().map_err(|e| e.to_string())
}

#[tauri::command]
fn toggle_maximize_window_cmd(app: AppHandle) -> Result<bool, String> {
    let win = app.get_webview_window("main").ok_or("找不到主視窗")?;
    let maximized = win.is_maximized().map_err(|e| e.to_string())?;
    if maximized {
        win.unmaximize().map_err(|e| e.to_string())?;
    } else {
        win.maximize().map_err(|e| e.to_string())?;
    }
    Ok(!maximized)
}

/// 列出 Windows 連接緊嘅播放裝置（WASAPI 原生列舉，真名 +
/// 預設標記）。前端播放裝置清單用；實際切換仍然係前端
/// setSinkId 靠名稱對應，見 audio_devices.rs 說明。
#[tauri::command(async)]
fn list_audio_devices_cmd() -> Result<Vec<audio_devices::AudioDevice>, String> {
    audio_devices::list_audio_devices()
}

/// 切換 Windows 預設輸出裝置（v1.0.15，免咪高峰授權）。
/// 非同步指令：COM 呼叫唔阻塞主執行緒。
#[tauri::command]
async fn set_default_audio_device_cmd(device_id: String) -> Result<String, String> {
    audio_devices::set_default_audio_device(&device_id)
}

/// 喺 Windows 檔案總管顯示並選中指定檔案（歌曲「…」選單
/// 「開啟檔案位置」）。路徑用 Command 參數傳，唔經 shell 字串
/// 拼接，路徑有空格 / 特殊字元都唔會出事。檔案唔存在回錯誤，
/// 前端 toast 提示。explorer.exe 成功開啟都可能回非零 exit
/// code，所以只 spawn 唔等結果。
/// v1.0.11 refresh 補封面：前端傳入冇封面嘅歌所屬 folder 清單，
/// 淨係列嗰啲 folder 入面一層嘅圖檔（連修改時間），唔遞迴、
/// 唔讀標籤，負擔最低。有封面嘅歌前端唔會傳佢哋嘅 folder 入嚟。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CoverRepairItem {
    song_path: String,
    cover_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CoverRepairResult {
    song_path: String,
    /// 修復後應該用嘅內嵌封面路徑；None = 冇可用內嵌封面，
    /// 前端改用同資料夾 cover 圖 / fallback，唔好再用舊爛圖。
    cover_path: Option<String>,
    /// ok / reextracted / cleared / extracted
    status: String,
    diag: String,
}

/// 封面修復（v1.0.15，Marcia 灰格第二次修）：refresh / 啟動嗰陣
/// 逐首驗證 DB 存住嘅封面檔真係存在、格式/尺寸/完整性冇問題；
/// 爛咗/唔見咗/佔位細圖就即刻由歌曲重新抽內嵌封面，抽唔到就
/// 清走 DB 舊路徑等前端用 folder cover.jpg。冇封面路徑嘅歌亦
/// 試抽一次（單首加入、唔屬於已知資料夾嘅歌，refresh 重掃唔到，
/// 舊版永遠冇人幫佢抽）。唔郁 pinned_cover。
#[tauri::command(async)]
fn repair_covers_cmd(items: Vec<CoverRepairItem>, state: State<AppState>) -> Vec<CoverRepairResult> {
    let mut out = Vec::new();
    // 同一張封面多首共用：像素檢查結果按路徑快取，唔逐首解碼。
    let mut suspicious_cache: std::collections::HashMap<String, bool> =
        std::collections::HashMap::new();
    for item in items.into_iter().take(20000) {
        let song = PathBuf::from(real_path_of(&item.song_path));
        if let Some(cp) = item.cover_path.as_deref().filter(|v| !v.is_empty()) {
            // v1.0.38：所有封面路徑都驗像素，唔淨舊版縮圖——
            // 綠塊若係新版縮圖/原圖，舊版驗證過關就當正常，
            // 重新整理永遠唔修。CMYK 原圖例外：image crate 解
            // CMYK 本身會變綠，像素結果唔可信，嗰種交前端用
            // WebView 實際渲染抽樣判斷。縮圖（-t512）照驗，
            // 佢係 image crate 砌嘅，綠咗就係爛。
            let cp_path0 = std::path::Path::new(cp);
            let is_thumb = cp_path0
                .file_name()
                .map(|n| n.to_string_lossy().contains("-t512"))
                .unwrap_or(false);
            let cmyk_orig = !is_thumb && {
                let head = std::fs::read(cp_path0).unwrap_or_default();
                library::jpeg_component_count(&head) == Some(4)
            };
            let suspicious = !cmyk_orig
                && *suspicious_cache
                    .entry(cp.to_string())
                    .or_insert_with(|| cover_file_pixels_suspicious(cp_path0));
            if suspicious && validate_cover_file(cp_path0).is_ok() {
                let meta = read_track_meta(&song);
                if let Some(new_cp) = meta.cover_path.clone().filter(|n| n != cp) {
                    let new_path = std::path::Path::new(&new_cp);
                    let new_is_thumb = new_path
                        .file_name()
                        .map(|n| n.to_string_lossy().contains("-t512"))
                        .unwrap_or(false);
                    let new_cmyk_orig = !new_is_thumb && {
                        let head = std::fs::read(new_path).unwrap_or_default();
                        library::jpeg_component_count(&head) == Some(4)
                    };
                    if validate_cover_file(new_path).is_ok()
                        && (new_cmyk_orig || !cover_file_pixels_suspicious(new_path))
                    {
                        let _ = state.store.set_cover_path(&item.song_path, Some(&new_cp));
                        out.push(CoverRepairResult {
                            song_path: item.song_path,
                            cover_path: Some(new_cp),
                            status: "reextracted".to_string(),
                            diag: "封面顏色異常（疑似解碼色塊），已重新抽取內嵌封面".to_string(),
                        });
                        continue;
                    }
                }
                let _ = state.store.set_cover_path(&item.song_path, None);
                out.push(CoverRepairResult {
                    song_path: item.song_path,
                    cover_path: None,
                    status: "cleared".to_string(),
                    diag: "封面顏色異常（疑似解碼色塊），已清走舊路徑，改用資料夾封面或預設圖".to_string(),
                });
                continue;
            }
            match validate_cover_file(std::path::Path::new(cp)) {
                Ok(info) if !is_deduped_cover_path(std::path::Path::new(cp))
                    && std::path::Path::new(cp).parent() == Some(library::thumb_cache_dir().as_path()) => {
                    // v1.0.22 效能 3 遷移：舊格式逐首原圖，重新抽取
                    // 去內容去重 + 512 縮圖；抽唔到就保留舊封面，
                    // 唔好因為遷移失敗整到灰格。舊檔之後俾上限
                    // 清理當無引用刪走。
                    let meta = read_track_meta(&song);
                    if let Some(new_cp) = meta.cover_path.clone().filter(|n| n != cp) {
                        if validate_cover_file(std::path::Path::new(&new_cp)).is_ok() {
                            let _ = state.store.set_cover_path(&item.song_path, Some(&new_cp));
                            out.push(CoverRepairResult {
                                song_path: item.song_path,
                                cover_path: Some(new_cp),
                                status: "reextracted".to_string(),
                                diag: "封面快取已遷移至內容去重縮圖".to_string(),
                            });
                            continue;
                        }
                    }
                    out.push(CoverRepairResult {
                        song_path: item.song_path,
                        cover_path: Some(cp.to_string()),
                        status: "ok".to_string(),
                        diag: format!("內嵌封面正常（{} {}×{}，{} bytes）", info.ext, info.width, info.height, info.bytes),
                    });
                    continue;
                }
                Ok(info) if is_old_cover_thumb_path(std::path::Path::new(cp)) => {
                    // v1.0.36 綠塊縮圖：舊版縮圖可能係 CMYK/YCCK
                    // 解碼砌錯嘅綠色色塊，檔案驗證完全過關，
                    // 清空音樂庫又唔清縮圖快取，重加會攞返同一
                    // 張爛圖。舊縮圖要驗像素 + 原圖色彩成分：
                    // 異常就重新抽取（新版會用原圖/新縮圖）；
                    // 正常就改名做新版檔名，之後唔使次次驗像素。
                    let cp_path = std::path::Path::new(cp);
                    if cover_file_pixels_suspicious(cp_path) || orig_is_cmyk_jpeg(cp_path) {
                        let meta = read_track_meta(&song);
                        if let Some(new_cp) = meta.cover_path.clone().filter(|n| n != cp) {
                            if validate_cover_file(std::path::Path::new(&new_cp)).is_ok() {
                                let _ = state.store.set_cover_path(&item.song_path, Some(&new_cp));
                                out.push(CoverRepairResult {
                                    song_path: item.song_path,
                                    cover_path: Some(new_cp),
                                    status: "reextracted".to_string(),
                                    diag: "舊縮圖顏色異常（疑似解碼色塊），已重新抽取內嵌封面".to_string(),
                                });
                                continue;
                            }
                        }
                        let _ = state.store.set_cover_path(&item.song_path, None);
                        out.push(CoverRepairResult {
                            song_path: item.song_path,
                            cover_path: None,
                            status: "cleared".to_string(),
                            diag: "舊縮圖顏色異常（疑似解碼色塊），重新抽取亦冇可用封面，已清走舊路徑，改用資料夾封面".to_string(),
                        });
                        continue;
                    }
                    let new_name = cp_path
                        .file_name()
                        .map(|n| n.to_string_lossy().replace("-t512o", "-t512v2o"))
                        .unwrap_or_default();
                    let new_path = cp_path.with_file_name(&new_name);
                    if !new_name.is_empty()
                        && (new_path.is_file() || std::fs::rename(cp_path, &new_path).is_ok())
                    {
                        let new_cp = new_path.to_string_lossy().to_string();
                        let _ = state.store.set_cover_path(&item.song_path, Some(&new_cp));
                        out.push(CoverRepairResult {
                            song_path: item.song_path,
                            cover_path: Some(new_cp),
                            status: "ok".to_string(),
                            diag: format!("內嵌封面正常（{} {}×{}，{} bytes），縮圖已驗證並遷移至新版快取", info.ext, info.width, info.height, info.bytes),
                        });
                    } else {
                        out.push(CoverRepairResult {
                            song_path: item.song_path,
                            cover_path: Some(cp.to_string()),
                            status: "ok".to_string(),
                            diag: format!("內嵌封面正常（{} {}×{}，{} bytes）", info.ext, info.width, info.height, info.bytes),
                        });
                    }
                    continue;
                }
                Ok(info) => {
                    out.push(CoverRepairResult {
                        song_path: item.song_path,
                        cover_path: Some(cp.to_string()),
                        status: "ok".to_string(),
                        diag: format!("內嵌封面正常（{} {}×{}，{} bytes）", info.ext, info.width, info.height, info.bytes),
                    });
                    continue;
                }
                Err(reason) => {
                    let meta = read_track_meta(&song);
                    if let Some(new_cp) = meta.cover_path.clone() {
                        if validate_cover_file(std::path::Path::new(&new_cp)).is_ok() {
                            let _ = state.store.set_cover_path(&item.song_path, Some(&new_cp));
                            out.push(CoverRepairResult {
                                song_path: item.song_path,
                                cover_path: Some(new_cp),
                                status: "reextracted".to_string(),
                                diag: format!("舊封面有問題（{reason}），已重新抽取內嵌封面"),
                            });
                            continue;
                        }
                    }
                    let _ = state.store.set_cover_path(&item.song_path, None);
                    out.push(CoverRepairResult {
                        song_path: item.song_path,
                        cover_path: None,
                        status: "cleared".to_string(),
                        diag: format!("舊封面有問題（{reason}），重新抽取亦冇可用內嵌封面（{}），已清走舊路徑，改用資料夾封面", meta.cover_diag.unwrap_or_default()),
                    });
                    continue;
                }
            }
        }
        // 冇封面路徑：試抽一次。
        let meta = read_track_meta(&song);
        if let Some(new_cp) = meta.cover_path.clone() {
            if validate_cover_file(std::path::Path::new(&new_cp)).is_ok() {
                let _ = state.store.set_cover_path(&item.song_path, Some(&new_cp));
                out.push(CoverRepairResult {
                    song_path: item.song_path,
                    cover_path: Some(new_cp),
                    status: "extracted".to_string(),
                    diag: "之前冇封面路徑，已抽取內嵌封面".to_string(),
                });
                continue;
            }
        }
        out.push(CoverRepairResult {
            song_path: item.song_path,
            cover_path: None,
            status: "cleared".to_string(),
            diag: format!("冇可用內嵌封面（{}）", meta.cover_diag.unwrap_or_default()),
        });
    }
    // v1.0.22 效能 3：封面快取上限真執行。引用集合由 DB 全部
    // cover_path / pinned_cover 組成，清理次序見 library.rs。
    if let Ok(all) = state.store.load_tracks() {
        let referenced: std::collections::HashSet<String> = all
            .iter()
            .flat_map(|t| [t.cover_path.clone(), t.pinned_cover.clone()])
            .flatten()
            .collect();
        prune_cover_cache(&referenced, COVER_CACHE_CAP_BYTES);
    }
    out
}

#[tauri::command(async)]
fn check_folder_covers_cmd(folders: Vec<String>) -> Vec<FolderImage> {
    let capped: Vec<String> = folders.into_iter().take(2000).collect();
    list_folder_images(&capped)
}

/// 砌 explorer.exe /select 參數。v1.0.13 修：舊版用
/// Command::arg("/select,<path>")，路徑有空格嗰陣 Rust 會將
/// 成個參數用引號包住（"/select,C:\a b\file.flac"），
/// explorer.exe 解析唔到 /select，淨係開個檔案總管出嚟，
/// 唔會去到首歌個位置。正確格式係 /select,"<path>"
/// （引號淨係包路徑），要用 raw_arg 原樣傳入。
/// 順手將 / 轉返 \，同剝走 canonicalize 可能帶嚟嘅 \\?\
/// 前綴（explorer 唔識嗰種路徑）。
fn explorer_select_arg(path: &str) -> String {
    let mut p = path.replace('/', "\\");
    if let Some(rest) = p.strip_prefix("\\\\?\\UNC\\") {
        p = format!("\\\\{}", rest);
    } else if let Some(rest) = p.strip_prefix("\\\\?\\") {
        p = rest.to_string();
    }
    format!("/select,\"{}\"", p)
}

#[tauri::command]
fn reveal_in_explorer_cmd(path: String) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let p = std::path::Path::new(real_path_of(&path));
        if !p.exists() {
            return Err("檔案不存在".to_string());
        }
        /* canonicalize 攞絕對路徑（相對路徑 / 符號連結都跟到
           真檔案），失敗就用原路徑；explorer_select_arg 會
           剝走 \\?\ 前綴。 */
        let abs = std::fs::canonicalize(p)
            .map(|c| c.to_string_lossy().to_string())
            .unwrap_or_else(|_| path.clone());
        std::process::Command::new("explorer.exe")
            .raw_arg(explorer_select_arg(&abs))
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("此平台不支援開啟檔案位置".to_string())
    }
}


/// 左鍵係咪撳住（v1.0.24）：最大化拖標題列還原嗰陣，用戶仲
/// 拖緊視窗，輕推大小要等放開滑鼠先做，唔好中途干擾拖動。
#[cfg(windows)]
fn left_mouse_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000 != 0 }
}
#[cfg(not(windows))]
fn left_mouse_down() -> bool { false }

/// 視窗大小/位置持久化：存 settings player.window_state JSON。
fn save_window_state(window: &tauri::Window, force: bool) {
    if window.is_minimized().unwrap_or(false) { return; }
    let state = window.state::<AppState>();
    if !force {
        if let Ok(mut g) = state.window_save_last.lock() {
            if g.map(|t| t.elapsed() < Duration::from_millis(500)).unwrap_or(false) { return; }
            *g = Some(Instant::now());
        }
    }
    let maximized = window.is_maximized().unwrap_or(false);
    // 最大化時唔覆寫正常 rect，只更新 flag。
    let prev: serde_json::Value = state.store.get_setting("player.window_state").ok().flatten()
        .and_then(|v| serde_json::from_str(&v).ok()).unwrap_or(serde_json::json!({}));
    let (x, y, w, h) = if maximized {
        (prev["x"].as_i64().unwrap_or(0), prev["y"].as_i64().unwrap_or(0),
         prev["w"].as_u64().unwrap_or(1280), prev["h"].as_u64().unwrap_or(800))
    } else {
        // v1.0.24：存 client area 位置（inner）唔存 outer——無邊框
        // 視窗 outer 包含不可見 resize 邊（約 8px），同 inner_size
        // 混用還原嗰陣成個視窗會逐次偏移，最大化還原後更明顯。
        match (window.inner_position(), window.inner_size()) {
            (Ok(p), Ok(s)) => (p.x as i64, p.y as i64, s.width as u64, s.height as u64),
            _ => return,
        }
    };
    if w < 720 || h < 480 { return; }
    let _ = state.store.set_setting("player.window_state",
        &serde_json::json!({"x":x,"y":y,"w":w,"h":h,"maximized":maximized}).to_string());
}
fn restore_window_state(app: &tauri::App) {
    let Some(win) = app.get_webview_window("main") else { return };
    let state = app.state::<AppState>();
    let Some(raw) = state.store.get_setting("player.window_state").ok().flatten() else { return };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else { return };
    let (x, y) = (v["x"].as_i64().unwrap_or(0), v["y"].as_i64().unwrap_or(0));
    let (w, h) = (v["w"].as_u64().unwrap_or(1280).max(720), v["h"].as_u64().unwrap_or(800).max(480));
    // 驗證同任何螢幕有交集，防拔走外置螢幕後飛出畫面外。
    let mut ok = false;
    if let Ok(monitors) = win.available_monitors() {
        for m in monitors {
            let p = m.position(); let s = m.size();
            let overlap_x = (x + w as i64).min(p.x as i64 + s.width as i64) - x.max(p.x as i64);
            let overlap_y = (y + 60).min(p.y as i64 + s.height as i64) - y.max(p.y as i64);
            if overlap_x > 200 && overlap_y > 30 { ok = true; break; }
        }
    }
    if !ok { return; }
    let _ = win.set_size(tauri::PhysicalSize::new(w as u32, h as u32));
    // set_position 設定嘅係 outer 位置；儲存嘅係 inner 位置，
    // 要扣返不可見邊嘅差（inner - outer），client area 先至
    // 返到儲存嗰個位，唔會每次重開都偏一截（v1.0.24）。
    let (dx, dy) = match (win.inner_position(), win.outer_position()) {
        (Ok(i), Ok(o)) => (i.x - o.x, i.y - o.y),
        _ => (0, 0),
    };
    let _ = win.set_position(tauri::PhysicalPosition::new(x as i32 - dx, y as i32 - dy));
    if v["maximized"].as_bool().unwrap_or(false) { let _ = win.maximize(); }
}

fn main() {
    // AUMID 必須喺建立任何視窗／WebView2 之前設定（v1.0.22）：
    // Windows 11 音量混音程式以 AUMID 認程式身份，唔設嘅話
    // 聲音有機會歸去 WebView2 子程序嗰邊顯示。
    audio_devices::set_app_user_model_id();
    let store = Store::open().expect("無法開啟音樂庫資料庫");
    // 還原上次儲存的 Discord Client ID 與效能設定。
    let discord = DiscordClient::new();
    if let Ok(Some(id)) = store.get_setting("discord.client_id") {
        discord.set_client_id(&id);
    }
    let perf = PerfState::default();
    if let Ok(Some(v)) = store.get_setting("perf.power_saving") {
        perf.power_saving
            .store(v == "true", std::sync::atomic::Ordering::Relaxed);
    }
    if let Ok(Some(v)) = store.get_setting("perf.spectrum_in_background") {
        perf.spectrum_in_background
            .store(v == "true", std::sync::atomic::Ordering::Relaxed);
    }

    let app_state = AppState {
        store,
        discord,
        perf,
        last_fs_change: std::sync::Arc::new(Mutex::new(None)),
        thumb_cache_cap: 200 * 1024 * 1024,
        drop_diag: std::sync::Arc::new(Mutex::new(None)),
        smtc: smtc::SmtcState::new(),
        window_save_last: Mutex::new(None),
        window_maximized_last: Mutex::new(None),
        drop_last: std::sync::Arc::new(Mutex::new(None)),
    };
    let _ = app_state.thumb_cache_cap;

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // 單一實例：第二個實例只喚醒已有視窗，不多開進程。
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.set_focus();
            }
        }))
        // 自動更新（v1.0.1 起）：端點與公開鑰匙見 tauri.conf.json。
        // 端點仲係 <OWNER> 佔位符嗰陣更新檢查會失敗，前端會如實顯示
        // 「尚未設定更新伺服器」，唔會 crash。
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            pick_folder_cmd,
            pick_files_cmd,
            export_playlists_file_cmd,
            import_playlists_file_cmd,
            track_meta_cmd,
            upsert_track_cmd,
            add_dropped_paths_cmd,
            read_lyric_cmd,
            get_lyrics_dir_cmd,
            get_central_lyric_cmd,
            get_embedded_lyric_cmd,
            save_central_lyric_cmd,
            set_online_lyrics_cache_cmd,
            online_lyrics_cache_stats_cmd,
            clear_online_lyrics_cache_cmd,
            clear_online_lyrics_cache_for_song_cmd,
            set_lyrics_offset_cmd,
            set_pinned_cover_cmd,
            delete_track_cmd,
            clear_library_cmd,
            scan_folder_cmd,
            load_library_cmd,
            load_playlists_cmd,
            save_playlists_cmd,
            save_library_order_cmd,
            save_setting_cmd,
            load_settings_cmd,
            list_folders_cmd,
            set_background_mode_cmd,
            get_resource_usage_cmd,
            get_update_interval_cmd,
            spectrum_allowed_cmd,
            clear_cover_cache_cmd,
            cache_size_cmd,
            decode_cache_size_cmd,
            clear_decode_cache_cmd,
            discord_connect_cmd,
            discord_set_activity_cmd,
            discord_upload_cover_cmd,
            discord_clear_cmd,
            discord_status_cmd,
            toggle_mini_player_cmd,
            show_main_window_cmd,
            quit_app_cmd,
            minimize_window_cmd,
            clear_webview_cache_cmd,
            toggle_maximize_window_cmd,
            start_drag_cmd,
            get_app_diag_cmd,
            update_smtc_cmd,
            note_html5_drop_cmd,
            save_background_image_cmd,
            save_playlist_cover_cmd,
            clear_playlist_cover_cmd,
            save_custom_icon_cmd,
            clear_background_image_cmd,
            list_audio_devices_cmd,
            set_default_audio_device_cmd,
            probe_audio_codec_cmd,
            decode_audio_cmd,
            reveal_in_explorer_cmd,
            check_folder_covers_cmd,
            repair_covers_cmd,
            install_integrity_cmd,
            open_latest_release_cmd,
            native_migration_status_cmd,
            download_native_installer_cmd,
            delete_old_program_cmd
        ])
        .setup(|app| {
            // ---- 中央歌詞資料夾：啟動嗰陣預先建立（exe 目錄 / lyrics，
            // 寫唔入就退回 %APPDATA%/Music Player/lyrics/），等用戶一眼搵到。----
            let _ = lyrics::ensure_lyrics_dir();
            restore_window_state(app);
            // 主窗 visible:false 等前端還原主題先 show（免閃爍）；
            // 保險絲 3 秒強制 show，前端出事都唔會冇窗。
            {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(3));
                    if let Some(w) = handle.get_webview_window("main") {
                        if !w.is_visible().unwrap_or(true) { let _ = w.show(); let _ = w.set_focus(); }
                    }
                });
            }
            audio_devices::start_audio_session_identity_thread();
            // ---- 系統匣 ----
            let quit = MenuItem::with_id(app, "quit", "結束", true, None::<&str>)?;
            let show = MenuItem::with_id(app, "show", "顯示播放器", true, None::<&str>)?;
            let mini = MenuItem::with_id(app, "mini", "迷你播放器", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &mini, &quit])?;
            let _tray = TrayIconBuilder::with_id("main-tray")
                .icon(app.default_window_icon().unwrap().clone())
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "quit" => app.exit(0),
                    "show" => {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    "mini" => {
                        if let Some(w) = app.get_webview_window("mini-player") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                        if let Some(m) = app.get_webview_window("main") {
                            let _ = m.hide();
                        }
                        emit_mini_visibility(app, true);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    // 左鍵單擊：顯示主視窗；右鍵：選單。
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                })
                .build(app)?;

            // ---- SMTC 媒體鍵（v1.0.21）----
            // 舊版全域註冊媒體鍵，程式一開就搶住成部機啲鍵，其他
            // 程式撳都俾佢截走。改用 Windows SMTC：系統按目前播放
            // 工作階段分派，邊個播緊派俾邊個。初始化要主視窗 hwnd；
            // 失敗只寫診斷（設定 → 診斷 → 媒體鍵診斷），唔阻啟動。
            {
                #[cfg(windows)]
                let hwnd = app
                    .get_webview_window("main")
                    .and_then(|w| w.hwnd().ok())
                    .map(|h| h.0 as isize)
                    .unwrap_or(0);
                #[cfg(not(windows))]
                let hwnd = 0isize;
                if let Some(state) = app.try_state::<AppState>() {
                    smtc::init(app.handle(), &state.smtc, hwnd);
                }
            }

            // ---- 背景低頻計時器：每 5 秒一次，只做兩件事 ----
            // 1) 若檔案監看偵測到變更（debounce），通知前端重新掃描該資料夾；
            // 2) 重新整理資源讀數供「效能」頁顯示。
            // 前景時前端用自己的即時計時器；背景時此為唯一活躍計時器。
            let app_handle = app.handle().clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(5));
                let state = app_handle.state::<AppState>();
                let changed = {
                    let mut g = state.last_fs_change.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(t) = *g {
                        if t.elapsed() > Duration::from_secs(2) {
                            *g = None;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if changed {
                    let _ = app_handle.emit("library-changed", ());
                }
                // v1.0.22 效能 1：資源讀數唔再喺呢度每 5 秒刷新 +
                // 推送（同前端前景每秒 invoke 重複咗，設定冇開都
                // 白做）。改由前端淨喺「設定 → 效能」頁開住嗰陣
                // 每秒經 get_resource_usage_cmd 問一次。
            });

            // ---- 檔案監看：只監看使用者加入過的資料夾，變更時 debounce ----
            // 以 notify 監看；此處以執行緒啟動，事件只記錄時間戳，
            // 實際重掃由上面 5 秒計時器觸發，避免短時間內重複掃描。
            let app_handle2 = app.handle().clone();
            std::thread::spawn(move || {
                use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
                let (tx, rx) = std::sync::mpsc::channel();
                let mut watcher: RecommendedWatcher =
                    match Watcher::new(tx, Config::default().with_poll_interval(Duration::from_secs(5))) {
                        Ok(w) => w,
                        Err(_) => return,
                    };
                let folders = {
                    let state = app_handle2.state::<AppState>();
                    state.store.list_folders().unwrap_or_default()
                };
                for f in folders {
                    let _ = watcher.watch(std::path::Path::new(&f), RecursiveMode::Recursive);
                }
                // 監看器需保持存活；收到事件只更新時間戳。
                // 先把 Arc 複製出來，迴圈內不再借用 State。
                let fs_flag = {
                    let state = app_handle2.state::<AppState>();
                    std::sync::Arc::clone(&state.last_fs_change)
                };
                while let Ok(_ev) = rx.recv() {
                    if let Ok(mut g) = fs_flag.lock() {
                        *g = Some(Instant::now());
                    }
                }
            });

            // ---- 啟動排版輕推（v1.0.6）----
            // 用戶回報兩個睇落唔關事嘅問題，其實同源：(1) 最上面條
            // window bar 唔拉個 window size 一下就拉唔郁成個 window；
            // (2) 成個 UI 最右邊有條黑 bar。WebView2 啟動嗰陣 webview
            // 大小 / 排版未同視窗 client area 完全對齊，標題列
            // hit-test 錯位、右邊留一條未覆蓋嘅邊露出黑色畫布；
            // 用戶自己 resize 一次就即刻正常。呢度啟動後自動輕推
            // 視窗闊度 +1 再還原，觸發一次 WM_SIZE 令 WebView2
            // 重新排版，唔使用戶自己拉。最大化 / 最小化嗰陣唔推。
            {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(400));
                    if let Some(win) = handle.get_webview_window("main") {
                        if win.is_maximized().unwrap_or(false)
                            || win.is_minimized().unwrap_or(false)
                        {
                            return;
                        }
                        if let Ok(size) = win.inner_size() {
                            let _ = win.set_size(tauri::PhysicalSize::new(
                                size.width + 1,
                                size.height,
                            ));
                            std::thread::sleep(Duration::from_millis(60));
                            let _ = win.set_size(size);
                        }
                    }
                });
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            // 主視窗右上角 ✕ = 直接結束整個程式（使用者要求；舊版是
            // prevent_close + hide 縮到系統匣，令「關閉」後程式仍在
            // 背景跑、歌庫狀態亦令人誤以為未儲存）。播放清單 / 設定
            // 已在每次改動時即時寫入 SQLite，結束時不需再等前端。
            // 迷你播放器視窗的 ✕ 只關迷你視窗，不結束程式。
            // 最小化 / 失去焦點 → 進入背景模式：前端 performance.js
            // 會停頻譜、停動畫、降頻更新；後端 Discord 節流至 15 秒。
            if window.label() == "mini-player" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                    // v1.0.5：迷你視窗關閉嗰陣要返返主視窗，唔係程式會
                    // 得返系統匣圖示、畫面乜都冇。
                    if let Some(m) = window.app_handle().get_webview_window("main") {
                        let _ = m.show();
                        let _ = m.set_focus();
                    }
                    emit_mini_visibility(window.app_handle(), false);
                }
                return;
            }
            if window.label() == "main" {
                match event {
                    WindowEvent::CloseRequested { api, .. } => {
                        // 舊版直接 exit(0)：程式即刻死，WebView2 嘅
                        // beforeunload 未必跑得到，debounced / 最後
                        // 改嘅設定寫庫 invoke 亦未必完成——「較完設定
                        // 下次開又唔記得」嘅另一成因。而家先阻止關閉，
                        // 發 app-closing 等前端 flush 設定 / 播放清單，
                        // 400ms 後先真正結束。
                        save_window_state(window, true);
                        api.prevent_close();
                        let _ = window.emit("app-closing", ());
                        let handle = window.app_handle().clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(400));
                            handle.exit(0);
                        });
                    }
                    // 原生拖放（主路徑）：Rust 直接在視窗事件做掃描 + 寫庫，
                    // 再發 mp-drop-done 連同結果返前端合併。呢條路唔依賴
                    // 前端有冇成功註冊 tauri://drag-drop 監聽器——舊版
                    // 只靠前端監聽器 + 轉發 mp-drop-paths，註冊時序一
                    // 出問題（__TAURI__ 未注入就靜靜 return），拖放就
                    // 咩反應都冇。前端的 tauri://drag-drop 路仍然保留，
                    // 兩路以路徑簽名去重（500ms 內同一批只處理一次）。
                    WindowEvent::DragDrop(tauri::DragDropEvent::Enter { paths, .. }) => {
                        let state = window.state::<AppState>();
                        let first = paths
                            .first()
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_default();
                        record_drop_diag(&state, "window-enter", paths.len(), &first, "拖放進入主視窗（原生事件收到）");
                    }
                    WindowEvent::DragDrop(tauri::DragDropEvent::Over { .. }) => {}
                    WindowEvent::DragDrop(tauri::DragDropEvent::Leave) => {
                        let state = window.state::<AppState>();
                        record_drop_diag(&state, "window-leave", 0, "", "拖放離開主視窗（未放下）");
                    }
                    WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, position }) => {
                        let strs: Vec<String> = paths
                            .iter()
                            .map(|p| p.to_string_lossy().to_string())
                            .collect();
                        let first = strs.first().cloned().unwrap_or_default();
                        // v1.0.24 大檢查：掃描搬去背景執行緒，唔好喺
                        // 視窗事件入面同步掃大資料夾凍結成個 UI。
                        let state = window.state::<AppState>();
                        let store = state.store.clone();
                        let drop_last = state.drop_last.clone();
                        let drop_diag = state.drop_diag.clone();
                        let win = window.clone();
                        let (drop_x, drop_y) = (position.x, position.y);
                        std::thread::spawn(move || {
                            match add_dropped_paths_cached_parts(&store, &drop_last, &strs) {
                                Ok(result) => {
                                    record_drop_diag_arc(
                                        &drop_diag,
                                        "window-drop",
                                        strs.len(),
                                        &first,
                                        &format!(
                                            "原生事件路：已掃描 {} 首（{} 個資料夾），圖片 {} 張，歌詞 {} 個",
                                            result.tracks.len(),
                                            result.folders_scanned,
                                            result.images.len(),
                                            result.lyrics.len()
                                        ),
                                    );
                                    let _ = win.emit(
                                        "mp-drop-done",
                                        DropDonePayload { paths: strs, drop_x: Some(drop_x), drop_y: Some(drop_y), result },
                                    );
                                }
                                Err(e) => {
                                    record_drop_diag_arc(&drop_diag, "window-drop", strs.len(), &first, &format!("原生事件路處理失敗：{e}"));
                                    let _ = win.emit("mp-drop-failed", e);
                                }
                            }
                        });
                    }
                    WindowEvent::Focused(false) => {
                        let state = window.state::<AppState>();
                        state.perf.set_background(true);
                        let _ = window.emit("app-background", true);
                    }
                    // Tauri 2 沒有 WindowEvent::Minimized：最小化會觸發
                    // Resized，此處以 is_minimized() 判斷，照樣進入背景模式。
                    WindowEvent::Moved(_) => { save_window_state(window, false); }
                    WindowEvent::Resized(_) => {
                        save_window_state(window, false);
                        // v1.0.24：最大化還原縮細後 cursor / hit-test
                        // 同畫面唔對位——WebView2 bounds 停留喺最大化
                        // 嗰陣嘅大小，撳邊度都偏一截，用戶自己拉一
                        // 下視窗就正常（同啟動嗰陣同源，見啟動排版
                        // 輕推）。偵測到最大化 -> 還原轉換，等動畫
                        // 完咗自動輕推闊度 +1 再還原，觸發 WM_SIZE
                        // 令 WebView2 重新對齊，唔使用戶自己拉。
                        {
                            let state = window.state::<AppState>();
                            let maximized_now = window.is_maximized().unwrap_or(false);
                            let prev = state.window_maximized_last.lock().ok()
                                .and_then(|mut g| g.replace(maximized_now));
                            if prev == Some(true) && !maximized_now
                                && !window.is_minimized().unwrap_or(false)
                            {
                                let handle = window.app_handle().clone();
                                std::thread::spawn(move || {
                                    std::thread::sleep(Duration::from_millis(180));
                                    // 拖標題列還原嗰陣等放開滑鼠先推，
                                    // 最多等約 5 秒，唔好中途干擾拖動。
                                    let mut waited = 0;
                                    while left_mouse_down() && waited < 5000 {
                                        std::thread::sleep(Duration::from_millis(100));
                                        waited += 100;
                                    }
                                    if let Some(win) = handle.get_webview_window("main") {
                                        if win.is_maximized().unwrap_or(false)
                                            || win.is_minimized().unwrap_or(false)
                                        {
                                            return;
                                        }
                                        if let Ok(size) = win.inner_size() {
                                            let _ = win.set_size(tauri::PhysicalSize::new(
                                                size.width + 1,
                                                size.height,
                                            ));
                                            std::thread::sleep(Duration::from_millis(60));
                                            let _ = win.set_size(size);
                                        }
                                    }
                                });
                            }
                        }
                        if window.is_minimized().unwrap_or(false) {
                            let state = window.state::<AppState>();
                            state.perf.set_background(true);
                            let _ = window.emit("app-background", true);
                        }
                    }
                    WindowEvent::Focused(true) => {
                        let state = window.state::<AppState>();
                        state.perf.set_background(false);
                        let _ = window.emit("app-background", false);
                    }
                    _ => {}
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("Music Player 啟動失敗");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// 拖放診斷記錄可以序列化，畀前端 Settings → 說明讀取。
    #[test]
    fn drop_diag_round_trips_through_json() {
        let d = DropDiag {
            at_secs: 1797000000,
            stage: "window-drop".into(),
            count: 3,
            first_path: r"F:\music\song.flac".into(),
            result: "已掃描 3 首".into(),
        };
        let s = serde_json::to_string(&d).unwrap();
        assert!(s.contains("window-drop") && s.contains("song.flac"));
        let back: DropDiag = serde_json::from_str(&s).unwrap();
        assert_eq!(back.count, 3);
        assert_eq!(back.first_path, r"F:\music\song.flac");
    }

    /// explorer /select 參數：引號淨係包路徑，空格 / 中文 /
    /// 日文 / 逗號路徑都啱格式；\\?\ 前綴剝走；/ 轉 \。
    #[test]
    fn explorer_select_arg_quotes_path_only() {
        assert_eq!(
            explorer_select_arg(r"F:\ikik's file\music\FLAC\東方\09. 源流懷古.m4a"),
            r#"/select,"F:\ikik's file\music\FLAC\東方\09. 源流懷古.m4a""#
        );
        assert_eq!(
            explorer_select_arg(r"\\?\F:\music\a,b.flac"),
            r#"/select,"F:\music\a,b.flac""#
        );
        assert_eq!(
            explorer_select_arg("F:/music/song.flac"),
            r#"/select,"F:\music\song.flac""#
        );
    }

    /// 拖放共用路徑的往返測試：單個音訊檔 + 整個資料夾 + .lrc 混合拖入，
    /// 路徑必須原樣寫入 SQLite（絕對路徑不被截短、磁碟機字母不掉），
    /// 掃描結果與資料庫內容一致，且重複拖入不會重複加歌。
    #[test]
    fn dropped_paths_keep_absolute_paths_and_persist_mixed_drop() {
        let base = std::env::temp_dir().join("mp-test-drop");
        let _ = std::fs::remove_dir_all(&base);
        let music = base.join("music");
        std::fs::create_dir_all(music.join("AlbumB")).unwrap();
        // 單檔（假 FLAC：Probe 失敗也不應崩潰，歌仍要列出）。
        std::fs::write(music.join("single.flac"), b"not a flac").unwrap();
        let mut lrc = std::fs::File::create(music.join("single.lrc")).unwrap();
        writeln!(lrc, "[00:01.00]hello").unwrap();
        std::fs::write(music.join("AlbumB").join("song2.flac"), b"not a flac").unwrap();
        std::fs::write(music.join("AlbumB").join("cover.jpg"), b"not an image").unwrap();

        let appdata = base.join("appdata");
        std::fs::create_dir_all(&appdata).unwrap();
        let store = Store::open_in(&appdata).unwrap();

        let file = music.join("single.flac").to_string_lossy().to_string();
        let folder = music.join("AlbumB").to_string_lossy().to_string();
        let lrc_path = music.join("single.lrc").to_string_lossy().to_string();
        // 混合拖入：單檔 + 資料夾 + 歌詞檔。
        let res = add_dropped_paths(&store, &[file.clone(), folder.clone(), lrc_path.clone()]).unwrap();
        assert_eq!(res.tracks.len(), 2, "單檔 + 資料夾內一首，共 2 首");
        // 路徑原樣：輸入咩字串，存入資料庫就係咩字串。
        let mut got: Vec<String> = res.tracks.iter().map(|t| t.path.clone()).collect();
        got.sort();
        assert!(got[0].ends_with("AlbumB/song2.flac") || got[0].ends_with("AlbumB\\song2.flac"));
        assert!(got[1].ends_with("single.flac"));
        assert_eq!(res.lyrics.len(), 1);
        assert_eq!(res.images.len(), 1);
        let loaded = store.load_tracks().unwrap();
        assert_eq!(loaded.len(), 2);
        assert!(loaded.iter().any(|t| t.path == file));
        // 重複拖入同一批：upsert 以路徑為主鍵，不會重複加歌。
        let res2 = add_dropped_paths(&store, &[file.clone(), folder.clone()]).unwrap();
        assert_eq!(res2.tracks.len(), 2);
        assert_eq!(store.load_tracks().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&base);
    }
}
