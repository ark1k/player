//! 參考式音樂庫掃描：遞迴讀取使用者指定的資料夾，讀取音訊標籤，
//! 只回傳路徑 + 標籤，絕不複製 / 移動音訊檔案。
//!
//! 封面配對規則（v14–v18，必須原樣保留）：
//! - 內嵌封面優先（由前端 jsmediatags / lofty 讀取）。
//! - 資料夾封面嚴格限定同一資料夾：`img.folder == track.folder`，
//!   資料夾取自檔案的相對路徑目錄部分；無相對路徑時取釘住歌曲的資料夾。
//! - 檔名與專輯名相同 → 套用該專輯（同一資料夾內）；
//!   通用封面 cover.jpg / folder.jpg / album.jpg / front.jpg 只套用
//!   該資料夾內唯一的專輯；無專輯標籤的單曲只用同檔名圖片，否則無封面。
//! - 單獨加入的圖片是獨立記錄，各自有自己的 object URL / 唯一 id，
//!   不按檔名去重，不 revokeObjectURL；兩張同名 cover.jpg 在不同
//!   資料夾可共存，各自套用自己資料夾的歌。
//! 這些規則的前端實作在 src/index.html（v18 原樣）；本模組只負責
//! 在原生掃描時提供每首歌、每張圖所屬的 `folder`，令規則有正確輸入。

use lofty::file::AudioFile;
use lofty::picture::PictureType;
use lofty::file::TaggedFileExt;
use lofty::probe::Probe;
use lofty::tag::Accessor;
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub const AUDIO_EXTS: [&str; 9] = ["flac", "mp3", "wav", "ogg", "m4a", "aac", "opus", "aiff", "aif"];
pub const IMAGE_EXTS: [&str; 5] = ["jpg", "jpeg", "png", "webp", "gif"];
pub const LYRIC_EXTS: [&str; 2] = ["lrc", "txt"];
pub const GENERIC_COVERS: [&str; 6] = [
    "cover.jpg", "cover.png", "folder.jpg", "folder.png", "album.jpg", "front.jpg",
];
/// 通用封面檔名（唔計副檔名）：cover / folder / album / front 等，
/// jpg / jpeg / png / webp / gif 都算（v1.0.11 refresh 補封面：
/// 用戶放 cover.png / cover.webp 入 folder 都要認到，舊版只認
/// 六個固定檔名，cover.webp 會俾當普通圖、配唔到封面）。
pub const GENERIC_COVER_BASES: [&str; 9] = [
    "cover", "folder", "album", "front", "artwork", "art", "thumb", "thumbnail", "封面",
];
pub fn is_generic_cover_name(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    let mut parts = lower.rsplitn(2, '.');
    let ext = parts.next().unwrap_or("");
    let base = parts.next().unwrap_or("");
    IMAGE_EXTS.contains(&ext) && GENERIC_COVER_BASES.contains(&base)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackMeta {
    pub path: String,
    /// 檔案所在的資料夾（絕對路徑）。封面配對只可在同一 folder 內進行。
    pub folder: String,
    pub file_name: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub sample_rate_hz: Option<u32>,
    pub bit_depth: Option<u8>,
    pub bitrate_kbps: Option<u32>,
    pub has_embedded_cover: bool,
    /// 內嵌封面已抽出到 %APPDATA%/Music Player/thumbs/ 的檔案路徑
    /// （檔名由歌曲路徑雜湊得出，同一首歌永遠是同一檔案）。
    /// 無內嵌封面時為 None，前端改用資料夾封面規則。
    pub cover_path: Option<String>,
    /// 封面診斷（v1.0.14）：內嵌封面讀到咩 / 點解讀唔到，俾前端
    /// 「設定 → 診斷 → 資料夾封面診斷」顯示，唔再靜默失敗。
    #[serde(default)]
    pub cover_diag: Option<String>,
    /// 歌詞原文：掃描時先填內嵌歌詞，同資料夾同名 .lrc/.txt 會覆蓋。
    pub lyrics_text: Option<String>,
    /// .cue 分曲（v1.0.36）：虛擬分曲喺原檔入面嘅開始／結束秒數；
    /// path 係「原檔路徑#cue:曲號」。非分曲三個欄位都係 None。
    #[serde(default)]
    pub cue_start_secs: Option<f64>,
    #[serde(default)]
    pub cue_end_secs: Option<f64>,
    #[serde(default)]
    pub cue_track_no: Option<u32>,
    /// 內嵌 CUE（v1.0.40）：標籤 CUESHEET 欄原文。只喺 Rust 側用嚟
    /// 拆分曲，唔送去前端（成份 cue 文字冇必要過橋）。
    #[serde(skip)]
    pub embedded_cue: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderImage {
    pub path: String,
    /// 圖片所在的資料夾（絕對路徑）。只可套用同一 folder 的歌。
    pub folder: String,
    pub file_name: String,
    pub is_generic_cover: bool,
    /// 檔案修改時間（unix 毫秒）：前端記住查過嘅 folder 圖檔
    /// 修改時間，冇變就唔使重查 / 重套封面，refresh 負擔最低。
    #[serde(default)]
    pub modified_ms: Option<i64>,
    /// v1.0.47：資料夾封面 512px 去重縮圖（%APPDATA% 快取，唔寫入
    /// 歌曲資料夾）；path 保留原圖，全屏可見分頁先用原圖。本身
    /// 已夠細 / CMYK 等唔砌縮圖嗰陣為 None，前端用返 path。
    #[serde(default)]
    pub thumb_path: Option<String>,
}

/// 由路徑砌 FolderImage（掃描同 refresh 補封面共用）。
pub fn folder_image(path: &Path) -> FolderImage {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let modified_ms = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);
    FolderImage {
        path: path.to_string_lossy().to_string(),
        folder: folder_of(path),
        is_generic_cover: is_generic_cover_name(&name),
        file_name: name,
        modified_ms,
        thumb_path: cover_thumb_for_file(path),
    }
}

/// v1.0.11 refresh 補封面：淨係列出指定 folder「入面一層」嘅圖檔
/// （唔遞迴、唔讀標籤），俾前端檢查冇封面嘅歌所屬 folder 有冇
/// 新圖可以補。嚴格同 folder——子 folder 嘅圖唔會拎嚟套。
pub fn list_folder_images(folders: &[String]) -> Vec<FolderImage> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for folder in folders {
        if !seen.insert(folder.clone()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if entry.file_type().map(|t| t.is_file()).unwrap_or(false)
                && IMAGE_EXTS.contains(&ext_of(&path).as_str())
            {
                out.push(folder_image(&path));
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanResult {
    pub tracks: Vec<TrackMeta>,
    pub images: Vec<FolderImage>,
    /// 同資料夾、同檔名的歌詞檔（.lrc / .txt），供前端自動配對。
    pub lyrics: Vec<String>,
    pub folders_scanned: usize,
}

fn ext_of(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn folder_of(p: &Path) -> String {
    p.parent()
        .map(|d| d.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// 內嵌 CUE 文字（v1.0.40）：FLAC/Vorbis/Opus 嘅 CUESHEET 欄、
/// ID3 TXXX 描述 CUESHEET、MP4 ©cue 之類，lofty 統一做
/// ItemKey::Unknown(欄名)；逐個標籤逐項搵，欄名唔分大小楷，
/// 內容要有 TRACK 先算數，免得同名普通文字欄誤觸發拆分曲。
fn embedded_cue_text(tagged: &lofty::file::TaggedFile) -> Option<String> {
    use lofty::tag::{ItemKey, ItemValue};
    for tag in tagged.tags() {
        for item in tag.items() {
            let ItemKey::Unknown(key) = item.key() else { continue };
            let k = key.trim().to_ascii_uppercase().replace([' ', '_', '-'], "");
            if k != "CUESHEET" && k != "CUE" { continue; }
            let text = match item.value() {
                ItemValue::Text(t) | ItemValue::Locator(t) => t.clone(),
                ItemValue::Binary(b) => String::from_utf8_lossy(b).to_string(),
            };
            if text.to_ascii_uppercase().contains("TRACK") && text.len() <= 200_000 {
                return Some(text);
            }
        }
    }
    None
}

/// 內嵌歌詞（FLAC/Vorbis LYRICS、MP3 USLT、M4A ©lyr 等）。
/// 同步版（有時間戳）優先過純文字；多個語言版本並存時唔估邊個啱，
/// 同類入面揀最完整（最長）嗰份。SYLT 二進位幀另外解析做 LRC。
fn clean_embedded_lyrics(text: &str) -> Option<String> {
    let text = text.trim_start_matches('\u{feff}').replace('\0', "");
    let text = text.trim();
    if text.is_empty() || text.len() > 200_000 { return None; }
    Some(text.to_string())
}
fn lyrics_timestamp_count(text: &str) -> usize {
    // 內嵌歌詞可以成段冇換行，逐個 [mm:ss] 數，唔好逐行數。
    let bytes = text.as_bytes();
    let mut count = 0;
    let mut i = 0;
    while i + 6 < bytes.len() {
        if bytes[i] == b'['
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2].is_ascii_digit()
            && bytes[i + 3] == b':'
            && bytes[i + 4].is_ascii_digit()
            && bytes[i + 5].is_ascii_digit()
            && (bytes[i + 6] == b']' || bytes[i + 6] == b'.' || bytes[i + 6] == b':')
        {
            count += 1;
            i += 6;
        } else {
            i += 1;
        }
    }
    count
}
fn choose_embedded_lyrics(candidates: Vec<String>) -> Option<String> {
    let mut best: Option<String> = None;
    for cand in candidates {
        let Some(cand) = clean_embedded_lyrics(&cand) else { continue };
        let better = match &best {
            None => true,
            Some(cur) => {
                let cand_sync = lyrics_timestamp_count(&cand) >= 2;
                let cur_sync = lyrics_timestamp_count(cur) >= 2;
                cand_sync && !cur_sync || cand_sync == cur_sync && cand.len() > cur.len()
            }
        };
        if better { best = Some(cand); }
    }
    best
}
fn decode_id3_text(bytes: &[u8], encoding: u8) -> String {
    match encoding {
        1 | 2 => {
            let mut units: Vec<u16> = bytes.chunks_exact(2)
                .map(|c| if encoding == 2 { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) })
                .collect();
            if units.first() == Some(&0xFEFF) { units.remove(0); }
            if units.first() == Some(&0xFFFE) {
                units = units.into_iter().map(|u| u.swap_bytes()).collect();
                if units.first() == Some(&0xFEFF) { units.remove(0); }
            }
            String::from_utf16_lossy(&units)
        }
        3 => String::from_utf8_lossy(bytes).to_string(),
        _ => bytes.iter().map(|b| *b as char).collect(),
    }
}
fn id3_terminator_len(encoding: u8) -> usize { if encoding == 1 || encoding == 2 { 2 } else { 1 } }
fn find_id3_terminator(bytes: &[u8], encoding: u8) -> Option<usize> {
    if encoding == 1 || encoding == 2 {
        bytes.chunks_exact(2).position(|c| c == [0, 0]).map(|i| i * 2)
    } else {
        bytes.iter().position(|b| *b == 0)
    }
}
/// ID3 SYLT：encoding + 語言(3) + 時間格式(1) + 內容類型(1) +
/// 描述 + (文字 + u32 時間戳)*。時間格式 2 = 毫秒，1 = MPEG 幀
/// （約 26.122ms/幀，只作近似）；內容類型 1 = 歌詞。
fn parse_sylt(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 7 { return None; }
    let encoding = bytes[0];
    let timestamp_format = bytes[4];
    let content_type = bytes[5];
    if content_type != 0 && content_type != 1 { return None; }
    let term = id3_terminator_len(encoding);
    let desc_end = 6 + find_id3_terminator(&bytes[6..], encoding)?;
    let mut pos = desc_end + term;
    let mut lines = Vec::new();
    while pos < bytes.len() {
        let Some(rel_end) = find_id3_terminator(&bytes[pos..], encoding) else { break };
        let text = decode_id3_text(&bytes[pos..pos + rel_end], encoding);
        pos += rel_end + term;
        if pos + 4 > bytes.len() { break; }
        let stamp = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as f64;
        pos += 4;
        let secs = if timestamp_format == 1 { stamp * 0.026122 } else { stamp / 1000.0 };
        let text = text.trim();
        if !text.is_empty() {
            lines.push(format!("[{:02}:{:05.2}]{}", (secs / 60.0) as u32, secs % 60.0, text));
        }
    }
    if lines.len() >= 2 { Some(lines.join("\n")) } else { None }
}
fn embedded_lyrics_text(tagged: &lofty::file::TaggedFile) -> Option<String> {
    use lofty::tag::{ItemKey, ItemValue};
    let mut candidates = Vec::new();
    for tag in tagged.tags() {
        for item in tag.items() {
            let is_lyrics = match item.key() {
                ItemKey::Lyrics => true,
                ItemKey::Unknown(key) => {
                    let k = key.trim().to_ascii_uppercase().replace([' ', '_', '-'], "");
                    if k == "SYLT" {
                        if let ItemValue::Binary(b) = item.value() {
                            if let Some(text) = parse_sylt(b) { candidates.push(text); }
                        }
                        continue;
                    }
                    matches!(k.as_str(), "LYRICS" | "UNSYNCEDLYRICS" | "SYNCEDLYRICS" | "LYRIC" | "\u{a9}LYR")
                }
                _ => false,
            };
            if !is_lyrics { continue; }
            match item.value() {
                ItemValue::Text(t) | ItemValue::Locator(t) => candidates.push(t.clone()),
                ItemValue::Binary(b) => candidates.push(decode_id3_text(b, 3)),
            }
        }
    }
    choose_embedded_lyrics(candidates)
}
/// 淨讀內嵌歌詞：舊音樂庫切歌嗰陣即時補讀，唔使重新加入／掃描。
pub fn embedded_lyrics_for_audio(audio: &Path) -> Option<String> {
    let tagged = Probe::open(audio).and_then(|p| p.read()).ok()?;
    embedded_lyrics_text(&tagged)
}

/// 淨讀內嵌 CUE（唔抽封面、唔寫快取）：舊庫遷移/同步逐檔查用。
/// 回傳揀好嗰段：FILE 名對上呢個檔優先，唔對就第一段有分曲嘅。
pub fn embedded_cue_for_audio(audio: &Path) -> Option<CueFile> {
    let tagged = Probe::open(audio).and_then(|p| p.read()).ok()?;
    let text = embedded_cue_text(&tagged)?;
    pick_embedded_cue(&text, audio)
}
/// 由內嵌 cue 文字揀段（純函數，方便測試）：多段嗰陣揀 FILE
/// 檔名/stem 對上呢個音訊檔嗰段，冇對上就第一段。
pub fn pick_embedded_cue(text: &str, audio: &Path) -> Option<CueFile> {
    let files = parse_cue(text);
    if files.is_empty() { return None; }
    // 多 FILE 已分好檔案（每段得一條 INDEX 01）：成份 cue 唔用嚟拆，
    // 音訊檔本身就係一首歌（v1.0.40 修重複虛擬分曲）。
    if cue_is_split_multi_file(&files) { return None; }
    let audio_name = audio.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let stem = cue_norm_name(&audio.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
    for f in &files {
        let ref_name = Path::new(&f.file).file_name()
            .map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if (!ref_name.is_empty() && ref_name == audio_name)
            || (!f.file.is_empty() && cue_ref_stem(&f.file) == stem) {
            // 段入面得一條 INDEX 01 = 呢個檔本身一首歌，唔拆
            // （段尾可能掛住下一首嘅 TRACK/INDEX 00，拆就會多首重複）。
            return if cue_section_splittable(f) { Some(f.clone()) } else { None };
        }
    }
    files.into_iter().find(|f| cue_section_splittable(f))
}

/// 淨探測檔案時長（唔讀標籤唔抽封面）：CUE 同步重算邊界用，
/// cue 改咗加新分曲嗰陣舊分曲結束時間唔可以當檔案總長。
pub fn audio_duration_secs(path: &Path) -> Option<f64> {
    let tagged = Probe::open(path).and_then(|p| p.read()).ok()?;
    let d = tagged.properties().duration().as_secs_f64();
    if d > 0.0 { Some(d) } else { None }
}

pub fn read_track_meta(path: &Path) -> TrackMeta {
    let mut meta = TrackMeta {
        path: path.to_string_lossy().to_string(),
        folder: folder_of(path),
        file_name: path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        title: None,
        artist: None,
        album: None,
        duration_secs: None,
        sample_rate_hz: None,
        bit_depth: None,
        bitrate_kbps: None,
        has_embedded_cover: false,
        cover_path: None,
        cover_diag: None,
        lyrics_text: None,
        cue_start_secs: None,
        cue_end_secs: None,
        cue_track_no: None,
        embedded_cue: None,
    };
    match Probe::open(path).and_then(|p| p.read()) {
        Ok(tagged) => {
            let props = tagged.properties();
            meta.duration_secs = Some(props.duration().as_secs_f64());
            meta.sample_rate_hz = props.sample_rate();
            meta.bit_depth = props.bit_depth();
            meta.bitrate_kbps = normalize_bitrate_kbps(props.audio_bitrate());
            if let Some(tag) = tagged.primary_tag() {
                meta.title = tag.title().map(|t| t.to_string());
                meta.artist = tag.artist().map(|t| t.to_string());
                meta.album = tag.album().map(|t| t.to_string());
            }
            meta.embedded_cue = embedded_cue_text(&tagged);
            meta.lyrics_text = embedded_lyrics_text(&tagged);
            /* v1.0.14 修內嵌封面靜默失敗：舊版淨查 primary_tag 第一張
               非空圖。MP3 有 ID3v2 APIC + APE/ID3v1、FLAC 黐住 ID3
               嗰陣，封面可能喺第二個標籤；第一張圖亦可能係歌手圖/
               背面/細圖示而唔係正面封面。而家查晒所有標籤，優先
               CoverFront，逐張驗 magic bytes 認唔認到係真圖檔，
               認唔到就試下一張；全部唔得先至冇封面，並寫明原因
               入 cover_diag 俾診斷頁顯示。 */
            let mut pics: Vec<&lofty::picture::Picture> = tagged
                .tags()
                .iter()
                .flat_map(|t| t.pictures().iter())
                .filter(|pic| !pic.data().is_empty())
                .collect();
            pics.sort_by_key(|pic| match pic.pic_type() {
                PictureType::CoverFront => 0,
                PictureType::Other => 1,
                _ => 2,
            });
            if pics.is_empty() {
                meta.cover_diag = Some("冇內嵌封面（所有標籤都冇圖片）".to_string());
            } else {
                let mut last_err = String::new();
                for pic in &pics {
                    let mime = pic.mime_type().map(|m| m.to_string()).unwrap_or_default();
                    match write_embedded_cover(path, pic.data(), &mime) {
                        Some(cp) => {
                            meta.has_embedded_cover = true;
                            meta.cover_diag = Some(format!(
                                "內嵌封面 OK（{}，{} bytes，{} 張候選圖）",
                                image_ext_of(pic.data(), &mime),
                                pic.data().len(),
                                pics.len()
                            ));
                            meta.cover_path = Some(cp);
                            break;
                        }
                        None => {
                            last_err = format!(
                                "內嵌圖寫唔入縮圖快取或格式認唔到（mime={}，{} bytes，開頭 {:02x?}）",
                                if mime.is_empty() { "冇標明" } else { &mime },
                                pic.data().len(),
                                &pic.data()[..pic.data().len().min(4)]
                            );
                        }
                    }
                }
                if meta.cover_path.is_none() {
                    meta.cover_diag = Some(last_err);
                }
            }
        }
        Err(e) => {
            meta.cover_diag = Some(format!("標籤讀取失敗：{e}"));
        }
    }
    meta
}

/// Lofty 的 `audio_bitrate()` 已經係 kbps（唔係 bps），所以直接用，
/// 唔可以再 /1000——舊版 `/1000` 將 ~1000 kbps 的 FLAC 變成 1 kbps，
/// 封面徽章先會顯示「FLAC · 48 kHz · 24 bit · 1 kbps」。萬一某格式
/// 回傳的是 bps（數值大得唔合理，例如 > 20000 kbps），先至 /1000。
pub fn normalize_bitrate_kbps(raw: Option<u32>) -> Option<u32> {
    raw.map(|b| if b > 20000 { b / 1000 } else { b })
}
/// 檔名由歌曲絕對路徑雜湊得出，同一首歌重掃時寫回同一檔案。
pub fn thumb_cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("APPDATA") {
        PathBuf::from(dir).join("Music Player").join("thumbs")
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".music-player").join("thumbs")
    } else {
        PathBuf::from(".music-player").join("thumbs")
    }
}

/// 由 magic bytes 認圖檔格式（唔信標籤入面嘅 mime 字串：好多
/// MP3 APIC 嘅 mime 寫錯 / 空白，舊版一律當 jpg 寫入，PNG/BMP
/// 數據入咗 .jpg 檔，WebView 有時解唔到就灰格）。認唔到回 None，
/// 呼叫方試下一張候選圖，唔好寫爛檔出嚟扮有封面。
pub fn image_ext_of(data: &[u8], mime: &str) -> &'static str {
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpg"
    } else if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        "webp"
    } else if data.starts_with(b"GIF8") {
        "gif"
    } else if data.starts_with(b"BM") {
        "bmp"
    } else if mime.contains("png") {
        "png"
    } else if mime.contains("webp") {
        "webp"
    } else if mime.contains("gif") {
        "gif"
    } else if mime.contains("bmp") {
        "bmp"
    } else if mime.contains("jpeg") || mime.contains("jpg") {
        "jpg"
    } else {
        ""
    }
}


/// 由圖檔頭讀尺寸（唔使解碼成張圖）：PNG IHDR / GIF / BMP /
/// JPEG SOF / WebP VP8·VP8L·VP8X。讀唔到回 None——驗證嗰陣
/// 當爛圖處理，唔好再扮有封面。
pub fn image_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() >= 24 && data.starts_with(&[0x89, b'P', b'N', b'G']) {
        let w = u32::from_be_bytes(data[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(data[20..24].try_into().ok()?);
        return Some((w, h));
    }
    if data.len() >= 10 && data.starts_with(b"GIF8") {
        let w = u16::from_le_bytes(data[6..8].try_into().ok()?) as u32;
        let h = u16::from_le_bytes(data[8..10].try_into().ok()?) as u32;
        return Some((w, h));
    }
    if data.len() >= 26 && data.starts_with(b"BM") {
        let w = i32::from_le_bytes(data[18..22].try_into().ok()?).unsigned_abs();
        let h = i32::from_le_bytes(data[22..26].try_into().ok()?).unsigned_abs();
        return Some((w, h));
    }
    if data.len() >= 30 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        match &data[12..16] {
            b"VP8X" => {
                let w = 1 + (data[24] as u32 | ((data[25] as u32) << 8) | ((data[26] as u32) << 16));
                let h = 1 + (data[27] as u32 | ((data[28] as u32) << 8) | ((data[29] as u32) << 16));
                return Some((w, h));
            }
            b"VP8L" if data.len() >= 25 => {
                let b0 = data[21] as u32; let b1 = data[22] as u32;
                let b2 = data[23] as u32; let b3 = data[24] as u32;
                let w = 1 + (b0 | ((b1 & 0x3F) << 8));
                let h = 1 + ((b1 >> 6) | (b2 << 2) | ((b3 & 0x0F) << 10));
                return Some((w, h));
            }
            b"VP8 " if data.len() >= 30 => {
                let w = (u16::from_le_bytes(data[26..28].try_into().ok()?) & 0x3FFF) as u32;
                let h = (u16::from_le_bytes(data[28..30].try_into().ok()?) & 0x3FFF) as u32;
                return Some((w, h));
            }
            _ => return None,
        }
    }
    if data.len() >= 4 && data.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2usize;
        while i + 9 < data.len() {
            if data[i] != 0xFF { i += 1; continue; }
            let marker = data[i + 1];
            if marker == 0xD9 || marker == 0xDA { break; }
            if (0xD0..=0xD7).contains(&marker) || marker == 0x01 { i += 2; continue; }
            let len = u16::from_be_bytes(data[i + 2..i + 4].try_into().ok()?) as usize;
            if len < 2 { return None; }
            if matches!(marker, 0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF) {
                let h = u16::from_be_bytes(data[i + 5..i + 7].try_into().ok()?) as u32;
                let w = u16::from_be_bytes(data[i + 7..i + 9].try_into().ok()?) as u32;
                return Some((w, h));
            }
            i += 2 + len;
        }
    }
    None
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoverFileInfo {
    pub ext: String,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
}

/// 驗證一個已存封面檔係咪真係用得：檔案存在、唔係空、magic
/// bytes 同副檔名吻合、尺寸讀得到而且唔係 1×1 之類佔位細圖、
/// JPEG/PNG 尾巴完整（截斷檔 WebView 解唔到會灰格）。
/// v1.0.14 失敗教訓：DB cover_path 指住舊爛縮圖，refresh 又淨係
/// 補「冇封面」嘅歌，爛封面永遠冇人驗證、永遠灰格。
pub fn validate_cover_file(path: &Path) -> Result<CoverFileInfo, String> {
    let data = std::fs::read(path).map_err(|e| format!("封面檔讀唔到（{e}）"))?;
    if data.len() < 64 {
        return Err(format!("封面檔太細（{} bytes），似係爛檔/佔位圖", data.len()));
    }
    let ext = image_ext_of(&data, "");
    if ext.is_empty() {
        return Err("封面檔格式認唔到（magic bytes 唔係 jpg/png/webp/gif/bmp）".to_string());
    }
    let file_ext = ext_of(path);
    let norm = if file_ext == "jpeg" { "jpg".to_string() } else { file_ext };
    if norm != ext {
        return Err(format!("封面檔副檔名 .{norm} 同真格式 {ext} 唔吻合"));
    }
    if ext == "jpg" && !data.ends_with(&[0xFF, 0xD9]) {
        return Err("JPEG 封面截斷（冇 FFD9 結尾）".to_string());
    }
    if ext == "png" && !data.ends_with(b"IEND\xaeB`\x82") {
        return Err("PNG 封面截斷（冇 IEND 結尾）".to_string());
    }
    let (w, h) = image_dimensions(&data).ok_or_else(|| "封面尺寸讀唔到，似係爛圖".to_string())?;
    if w < 16 || h < 16 {
        return Err(format!("封面尺寸得 {w}×{h}，似係佔位細圖"));
    }
    Ok(CoverFileInfo { ext: ext.to_string(), bytes: data.len() as u64, width: w, height: h })
}

/// JPEG SOF 入面嘅色彩成分數量：1=灰階、3=YCbCr/RGB、
/// 4=CMYK/YCCK。讀唔到回 None。
/// v1.0.36 綠塊封面根源之一：CMYK/YCCK JPEG 經 image crate
/// 解碼會變成深綠/鮮綠色塊（色空間轉換唔啱），但檔本身係
/// 合法 JPEG，magic/尺寸/尾巴驗證全部過，WebView 直接解
/// 原圖反而正常。所以 4 成分 JPEG 唔好砌縮圖，直接用原圖。
pub fn jpeg_component_count(data: &[u8]) -> Option<u8> {
    if data.len() < 4 || !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut i = 2usize;
    while i + 9 < data.len() {
        if data[i] != 0xFF { i += 1; continue; }
        let marker = data[i + 1];
        if marker == 0xD9 || marker == 0xDA { break; }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 { i += 2; continue; }
        let len = u16::from_be_bytes(data[i + 2..i + 4].try_into().ok()?) as usize;
        if len < 2 { return None; }
        if matches!(marker, 0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF) {
            // SOF: 長度(2) 精度(1) 高(2) 闊(2) 成分數(1)
            return data.get(i + 9).copied();
        }
        i += 2 + len;
    }
    None
}

/// 像素層面嘅「爛縮圖」偵測：解碼失敗砌出嚟嘅縮圖通常係
/// 幾塊實色（尤其綠色色塊），量化後顏色種類極少而且綠色
/// 像素佔絕大多數。真封面就算綠色主題都有文字/層次，量化
/// 顏色唔會得咁少。解唔到碼亦當異常。
pub fn cover_pixels_suspicious(data: &[u8]) -> bool {
    let img = match image::load_from_memory(data) {
        // 先縮到細樣本先轉 RGB 抽樣，唔好成張原圖轉一份像素陣列。
        Ok(img) => img.thumbnail(64, 64).to_rgb8(),
        Err(_) => return true,
    };
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return true;
    }
    let step = ((w as u64 * h as u64) / 4096).max(1) as usize;
    let mut colours = std::collections::HashSet::new();
    let mut n = 0u64;
    let mut green = 0u64;
    for (i, px) in img.pixels().enumerate() {
        if i % step != 0 { continue; }
        let [r, g, b] = px.0;
        colours.insert(((r >> 4) as u16) << 8 | ((g >> 4) as u16) << 4 | (b >> 4) as u16);
        if g > 90 && g > r.saturating_add(40) && g > b.saturating_add(40) {
            green += 1;
        }
        n += 1;
    }
    // v1.0.38 放寬：實機綠塊有黑/白形狀同 JPEG 雜訊，舊門檻
    // （綠 ≥75% + ≤10 色）捉唔到，重新整理唔觸發修復。
    n > 0 && ((green * 100 >= n * 55 && colours.len() <= 24)
        || (green * 100 >= n * 75 && colours.len() <= 40))
}

/// 已存封面檔像素係咪異常（綠塊爛縮圖）。讀唔到檔當異常。
pub fn cover_file_pixels_suspicious(path: &Path) -> bool {
    // 原圖有同內容縮圖就驗縮圖，refresh 唔逐張全尺寸解碼原圖。
    let probe_path = thumb_path_for_orig(path)
        .filter(|p| p.is_file())
        .unwrap_or_else(|| path.to_path_buf());
    match std::fs::read(&probe_path) {
        Ok(data) => cover_pixels_suspicious(&data),
        Err(_) => true,
    }
}

/// 快取原圖路徑推返同內容縮圖路徑（c<hash>-orig.<ext> →
/// c<hash>-t512v2o<ext>.jpg），推唔到回 None。
fn thumb_path_for_orig(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_string_lossy().to_string();
    let pos = name.find("-orig.")?;
    let ext = &name[pos + 6..];
    if ext.is_empty() { return None; }
    Some(path.with_file_name(format!("{}-t512v2o{}.jpg", &name[..pos], ext)))
}

/// 縮圖檔名係咪舊版格式（-t512o…，v1.0.36 之前砌嘅，
/// 可能係綠塊爛圖，要驗像素先可以繼續用）。
pub fn is_old_cover_thumb_path(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    is_deduped_cover_path(path) && name.contains("-t512o") && !name.contains("-t512v2o")
}

/// 縮圖路徑推返原圖路徑（新舊格式都得），推唔到回 None。
pub fn orig_path_for_thumb(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_string_lossy().to_string();
    let pos = name.find("-t512")?;
    let rest = &name[pos + 5..]; // "o{ext}.jpg" 或 "v2o{ext}.jpg"
    let rest = rest.strip_prefix("v2").unwrap_or(rest);
    let orig_ext = rest.strip_prefix('o')?.trim_end_matches(".jpg");
    if orig_ext.is_empty() { return None; }
    Some(path.with_file_name(format!("{}-orig.{}", &name[..pos], orig_ext)))
}

/// 原圖係咪 4 成分（CMYK/YCCK）JPEG：係嘅話縮圖唔可信，
/// 要直接用原圖俾 WebView 解。
pub fn orig_is_cmyk_jpeg(thumb_path: &Path) -> bool {
    let Some(orig) = orig_path_for_thumb(thumb_path) else { return false };
    let Ok(mut f) = std::fs::File::open(&orig) else { return false };
    use std::io::Read;
    let mut head = vec![0u8; 65536];
    let n = f.read(&mut head).unwrap_or(0);
    head.truncate(n);
    jpeg_component_count(&head) == Some(4)
}

/// 封面快取上限（bytes）：縮圖 + 原圖一齊計，超過就清最舊。
pub const COVER_CACHE_CAP_BYTES: u64 = 200 * 1024 * 1024;
/// 縮圖最長邊：清單 42px、專輯組 200px、清單頁 172px，512
/// 夠高清屏；全屏大封面用返原圖，唔靠縮圖撐。
const COVER_THUMB_MAX: u32 = 512;

fn write_cache_file(dir: &Path, name: &str, data: &[u8]) -> Option<PathBuf> {
    let out = dir.join(name);
    if let Ok(m) = std::fs::metadata(&out) {
        if m.len() as usize == data.len() {
            touch_if_old(&out);
            return Some(out);
        }
    }
    /* 先寫暫存再改名，寫一半斷電唔會留低半截爛檔扮完整封面。
       暫存名帶程序 id + 目標名雜湊，唔同封面並行寫唔撞。 */
    let mut h = DefaultHasher::new();
    name.hash(&mut h);
    let tmp = dir.join(format!(".tmp-{:016x}-{}.part", h.finish(), std::process::id()));
    std::fs::write(&tmp, data).ok()?;
    if std::fs::rename(&tmp, &out).is_err() {
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(&out, data).ok()?;
    }
    Some(out)
}

/// 用緊嘅快取檔唔好俾上限清理當最舊刪走：重用嗰陣若 mtime
/// 已經超過一日就更新做而家（唔係每次掃描都寫 metadata）。
fn touch_if_old(path: &Path) {
    if let Ok(m) = std::fs::metadata(path) {
        if let Ok(modified) = m.modified() {
            if modified.elapsed().map(|d| d.as_secs() > 86400).unwrap_or(false) {
                if let Ok(f) = std::fs::OpenOptions::new().write(true).open(path) {
                    let _ = f.set_modified(std::time::SystemTime::now());
                }
            }
        }
    }
}

/// 砌 512 縮圖 JPEG。解唔到 / 尺寸誇張（防解壓炸彈食爆記憶體）
/// 就回 None，呼叫方退返用原圖做封面路徑——寧願大啲，唔好灰格。
/// 透明圖轉 JPEG 會冇咗透明底（變黑底）：封面本身幾乎都係實心
/// 方圖，呢個取捨換嚟細好多嘅檔案；全屏仍然用原圖，透明照舊。
fn make_cover_thumb(data: &[u8]) -> Option<Vec<u8>> {
    let (w, h) = image_dimensions(data)?;
    if w == 0 || h == 0 || w > 8000 || h > 8000 || (w as u64) * (h as u64) > 40_000_000 {
        return None;
    }
    if w <= COVER_THUMB_MAX && h <= COVER_THUMB_MAX {
        return None; // 本身已經夠細，唔使再壓，呼叫方直接用原圖檔
    }
    // CMYK/YCCK JPEG 經 image crate 解碼會變綠塊，唔砌縮圖，
    // 呼叫方用原圖（WebView 解得啱）。
    if jpeg_component_count(data) == Some(4) {
        return None;
    }
    let img = image::load_from_memory(data).ok()?;
    let thumb = img.thumbnail(COVER_THUMB_MAX, COVER_THUMB_MAX);
    let mut buf = std::io::Cursor::new(Vec::new());
    thumb
        .to_rgb8()
        .write_to(&mut buf, image::ImageFormat::Jpeg)
        .ok()?;
    let out = buf.into_inner();
    // 砌出嚟係綠塊色塊就唔好用，退返原圖；原圖本身都係
    // 咁嘅話一樣退原圖，等前端資料夾封面補救。
    if cover_pixels_suspicious(&out) {
        return None;
    }
    Some(out)
}

/// 內嵌封面入快取（v1.0.22 效能 3）：以封面內容雜湊去重，
/// 同一專輯十首歌同一張封面只存一份原圖 + 一份 512 縮圖，
/// 唔再逐首存原圖。回傳縮圖路徑俾清單 / 專輯組 / 底部欄用；
/// 全屏大封面由前端按檔名推返原圖路徑（-t512v2o{原副檔名} →
/// -orig.{原副檔名}），質素不變。縮圖整唔到就回傳原圖路徑。
fn write_embedded_cover(_song_path: &Path, data: &[u8], mime: &str) -> Option<String> {
    let ext = image_ext_of(data, mime);
    if ext.is_empty() || data.len() < 16 {
        return None;
    }
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    let content = h.finish();
    let dir = thumb_cache_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    // v1.0.24 大檢查：縮圖已喺快取就直接用，唔好每首重掃都
    // 重新解碼 / resize / encode 同一張專輯封面。
    // v1.0.36：檔名加 v2 版本，舊版可能砌錯嘅綠塊縮圖唔再
    // 被內容雜湊命中重用（清空音樂庫唔清縮圖快取，重加同一
    // 首歌舊版會攞返同一張爛縮圖，永遠唔識好）。重用前亦
    // 要驗證檔案完整 + 像素唔係綠塊，爛咗刪走重新砌。
    let thumb_name = format!("c{content:016x}-t512v2o{ext}.jpg");
    let thumb_path = dir.join(&thumb_name);
    if std::fs::metadata(&thumb_path).map(|m| m.len() > 0).unwrap_or(false) {
        if validate_cover_file(&thumb_path).is_ok()
            && !cover_file_pixels_suspicious(&thumb_path)
        {
            touch_if_old(&thumb_path);
            return Some(thumb_path.to_string_lossy().to_string());
        }
        let _ = std::fs::remove_file(&thumb_path);
    }
    let orig = write_cache_file(&dir, &format!("c{content:016x}-orig.{ext}"), data)?;
    if let Some(thumb_data) = make_cover_thumb(data) {
        if let Some(thumb) = write_cache_file(
            &dir,
            &thumb_name,
            &thumb_data,
        ) {
            return Some(thumb.to_string_lossy().to_string());
        }
    }
    Some(orig.to_string_lossy().to_string())
}

/// 資料夾 / 釘選封面砌去重 512 縮圖（v1.0.47）：同內嵌封面共用
/// 內容雜湊檔名同 %APPDATA% thumbs 快取，唔寫入歌曲資料夾，
/// 亦唔複製原圖入快取（原圖留喺原位，全屏先讀）。本身已夠細、
/// CMYK（砌縮圖會綠塊）或砌唔到就回 None，呼叫方用返原圖，
/// 唔好灰格。已存在縮圖先驗完整 + 像素，爛咗刪走重新砌，
/// 綠塊修復照常。
pub fn cover_thumb_for_file(path: &Path) -> Option<String> {
    let data = std::fs::read(path).ok()?;
    let ext = image_ext_of(&data, "");
    if ext.is_empty() || data.len() < 16 {
        return None;
    }
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    let content = h.finish();
    let thumb_name = format!("c{content:016x}-t512v2o{ext}.jpg");
    let dir = thumb_cache_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let thumb_path = dir.join(&thumb_name);
    if std::fs::metadata(&thumb_path).map(|m| m.len() > 0).unwrap_or(false) {
        if validate_cover_file(&thumb_path).is_ok()
            && !cover_file_pixels_suspicious(&thumb_path)
        {
            touch_if_old(&thumb_path);
            return Some(thumb_path.to_string_lossy().to_string());
        }
        let _ = std::fs::remove_file(&thumb_path);
    }
    let thumb_data = make_cover_thumb(&data)?;
    // 綠塊原圖砌出嚟嘅縮圖 make_cover_thumb 已擋；呢度再驗一次，
    // 唔好將異常縮圖當正常封面派出去。
    if cover_pixels_suspicious(&thumb_data) {
        return None;
    }
    write_cache_file(&dir, &thumb_name, &thumb_data)
        .map(|p| p.to_string_lossy().to_string())
}

/// 呢個封面路徑係咪 v1.0.22 新格式（內容去重）。舊格式係
/// 「歌曲雜湊-內容雜湊.副檔名」逐首一份原圖，repair 嗰陣
/// 見到就重新抽取遷移去新格式，舊檔之後俾上限清理當無引用刪。
pub fn is_deduped_cover_path(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    // 用 bytes 檢查，唔好 slice 字串：非 ASCII 檔名 byte 17
    // 唔係 char boundary 嗰陣 slice 會 panic。
    let b = name.as_bytes();
    b.len() > 18
        && b[0] == b'c'
        && b[1..17].iter().all(|c| c.is_ascii_hexdigit())
        && b[17] == b'-'
}

/// 封面快取上限清理：總量超過 cap 就刪最舊，次序係
/// (1) 無引用嘅檔（舊格式遷移剩低、已刪歌曲嘅封面）；
/// (2) 有引用嘅原圖（全屏會退返用 512 縮圖，唔灰格）；
/// (3) 有引用嘅縮圖（清單暫時冇圖，撳重新整理會重新抽取）。
/// referenced 係 DB 入面全部 cover_path / pinned_cover。
/// 回傳釋放 bytes。只刪 thumbs 目錄入面嘅檔。
pub fn prune_cover_cache(referenced: &std::collections::HashSet<String>, cap: u64) -> u64 {
    prune_cover_cache_in(&thumb_cache_dir(), referenced, cap)
}

fn prune_cover_cache_in(
    dir: &Path,
    referenced: &std::collections::HashSet<String>,
    cap: u64,
) -> u64 {
    // 縮圖檔名推返原圖檔名：原圖俾引用住嘅縮圖保護，唔會當
    // 無引用第一批刪走（但第二批仍然可刪）。預先砌集合，
    // 唔好逐檔掃全部引用（1000 檔 × 1000 引用）。
    let protected_orig_names: std::collections::HashSet<String> = referenced
        .iter()
        .filter_map(|r| {
            let rn = Path::new(r).file_name()?.to_string_lossy().to_string();
            let pos = rn.find("-t512")?;
            let rest = &rn[pos + 5..];
            let rest = rest.strip_prefix("v2").unwrap_or(rest);
            let orig_ext = rest.strip_prefix('o')?.trim_end_matches(".jpg");
            Some(format!("{}-orig.{}", &rn[..pos], orig_ext))
        })
        .collect();
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime, u8)> = Vec::new();
    let mut total: u64 = 0;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let len = meta.len();
            total += len;
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            // 縮圖檔名推返原圖檔名：原圖俾引用住嘅縮圖保護，
            // 唔會當無引用第一批刪走（但第二批仍然可刪）。
            let is_referenced = referenced.contains(&path.to_string_lossy().to_string())
                || protected_orig_names.contains(&name);
            // 資料夾封面縮圖唔喺 DB 引用入面，唔好當無引用第一批
            // 刪走：先刪原圖（無引用再有引用），縮圖最後先刪。
            let bucket = if name.contains("-orig.") {
                if is_referenced { 1 } else { 0 }
            } else if is_referenced {
                3
            } else {
                2
            };
            files.push((path, len, meta.modified().unwrap_or(std::time::UNIX_EPOCH), bucket));
        }
    }
    if total <= cap {
        return 0;
    }
    files.sort_by(|a, b| a.3.cmp(&b.3).then(a.2.cmp(&b.2)));
    let mut freed: u64 = 0;
    for (path, len, _, _) in files {
        if total - freed <= cap {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            freed += len;
        }
    }
    freed
}

/// 讀取與歌曲同資料夾、同檔名的歌詞檔內容（.lrc 優先，其次 .txt）。
pub fn lyric_text_for(song_path: &Path) -> Option<String> {
    let stem = song_path.file_stem()?.to_string_lossy().to_string();
    let dir = song_path.parent()?;
    for ext in ["lrc", "txt"] {
        let cand = dir.join(format!("{stem}.{ext}"));
        if let Ok(txt) = crate::lyrics::read_text_file(&cand) {
            if !txt.trim().is_empty() && txt.len() <= 200_000 {
                return Some(crate::lyrics::strip_marker(&txt));
            }
        }
    }
    None
}

/// 遞迴掃描一個資料夾。只讀取標籤，不複製任何檔案。
/// `max_depth` 預設 8，避免誤掃整個磁碟機；掃描在背景執行緒進行。
#[allow(dead_code)]
pub fn scan_folder(root: &Path, max_depth: usize) -> ScanResult { scan_folder_cue(root, max_depth, true) }
/// v1.0.39：cue_enabled=false（總開關熄）掃描唔拆分曲，成個檔一首。
pub fn scan_folder_cue(root: &Path, max_depth: usize, cue_enabled: bool) -> ScanResult {
    let mut tracks = Vec::new();
    let mut images = Vec::new();
    let mut lyrics = Vec::new();
    let mut folders = 0usize;
    for entry in WalkDir::new(root)
        .max_depth(max_depth)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let path = entry.path();
        if entry.file_type().is_dir() {
            folders += 1;
            continue;
        }
        let ext = ext_of(path);
        if AUDIO_EXTS.contains(&ext.as_str()) {
            tracks.extend(read_track_metas_cue(path, cue_enabled));
        } else if IMAGE_EXTS.contains(&ext.as_str()) {
            images.push(folder_image(path));
        } else if LYRIC_EXTS.contains(&ext.as_str()) {
            lyrics.push(path.to_string_lossy().to_string());
        }
    }
    tracks.sort_by(|a, b| a.path.cmp(&b.path));
    for tr in tracks.iter_mut() {
        if tr.cue_track_no.is_none() {
            // 同名歌詞檔優先過內嵌歌詞；冇同名檔先保留內嵌嗰份。
            if let Some(sidecar) = lyric_text_for(Path::new(&tr.path)) {
                tr.lyrics_text = Some(sidecar);
            }
        }
    }
    ScanResult {
        tracks,
        images,
        lyrics,
        folders_scanned: folders,
    }
}


/// ---------- .cue 分曲（v1.0.36） ----------
/// 一個音訊檔配同資料夾 .cue：按 TRACK 拆做虛擬分曲，唔切檔、
/// 唔複製。虛擬 path =「原檔路徑#cue:曲號」，DB 主鍵、播放清單、
/// 歌詞快取／偏移全部逐分曲分開；真檔案路徑由前端剝走後綴還原。
#[derive(Debug, Clone, PartialEq)]
pub struct CueTrack {
    pub no: u32,
    pub title: Option<String>,
    pub performer: Option<String>,
    pub start_secs: f64,
    pub pregap_secs: Option<f64>,
    pub pregap_dur_secs: Option<f64>,
    /// INDEX 01 係咪寫喺同一段 FILE 入面。已分好檔案 cue 嘅下一首
    /// TRACK/INDEX 00 掛喺上一段尾、INDEX 01 喺下一段，嗰首唔屬於
    /// 上一段，展開嗰陣要剔走，唔係會多首重複歌。
    pub has_index01: bool,
    /// TRACK 類型係咪 AUDIO；data track（MODE1/2048 等）唔係歌。
    pub is_audio: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct CueFile {
    pub file: String,
    pub album_title: Option<String>,
    pub album_performer: Option<String>,
    pub tracks: Vec<CueTrack>,
    /// 呢段 FILE 入面 INDEX 01 嘅數目。已分好檔案嘅多 FILE cue
    /// 每段得一條（INDEX 01 00:00:00，下一首嘅 TRACK/INDEX 00
    /// 掛喺上一段尾）；合併檔一段有多條。拆唔拆靠呢個數判斷，
    /// 唔靠 tracks.len()（段尾 stub 會令 tracks 多一首）。
    pub index01_count: usize,
}
/// 多 FILE 已分好檔案 cue：每段 FILE 得一條 INDEX 01，即係每首歌
/// 已經係獨立檔案，cue 只係成張碟嘅目錄，唔可以再展開虛擬分曲，
/// 否則每首歌會多一首時長錯誤嘅重複分曲（v1.0.40）。
pub fn cue_is_split_multi_file(files: &[CueFile]) -> bool {
    files.len() > 1 && files.iter().all(|f| f.index01_count == 1)
}
/// 一段入面真正屬於呢個檔、可以展開嘅分曲：AUDIO track，而且
/// INDEX 01 喺同一段（第一首冇寫 INDEX 01 當由 0:00 開始，
/// 容忍呢種寫法；段尾下一首嘅 stub 冇 INDEX 01 會被剔走）。
fn cue_included_tracks(cue: &CueFile) -> Vec<&CueTrack> {
    cue.tracks.iter().enumerate()
        .filter(|(i, t)| t.is_audio && (t.has_index01 || (*i == 0 && t.pregap_secs.is_none())))
        .map(|(_, t)| t)
        .collect()
}
/// 呢段可唔可以安全拆分曲：至少兩首屬於呢個檔嘅分曲、曲號
/// 唔重複（重複曲號虛擬 path 會撞主鍵，唔確定就唔拆，成個檔一首）。
pub fn cue_section_splittable(cue: &CueFile) -> bool {
    let included = cue_included_tracks(cue);
    if included.len() < 2 { return false; }
    let mut seen = std::collections::HashSet::new();
    included.iter().all(|t| seen.insert(t.no))
}
fn cue_unquote(v: &str) -> String {
    let v = v.trim();
    if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
        v[1..v.len() - 1].trim().to_string()
    } else {
        v.to_string()
    }
}
fn cue_time(v: &str) -> Option<f64> {
    // mm:ss:ff（ff = 1/75 秒）；亦接受 mm:ss.xx
    let v = v.trim().trim_matches('"');
    // mm:ss.ff / mm:ss,ff（小數秒寫法）先轉做 mm:ss:ff 形狀再計
    if let Some((ms, frac)) = v.rsplit_once(['.', ',']) {
        if ms.contains(':') && frac.chars().all(|c| c.is_ascii_digit()) && !frac.is_empty() {
            let mut it = ms.split(':');
            if let (Some(m), Some(sec)) = (it.next(), it.next()) {
                if let (Ok(m), Ok(sec), Ok(f)) = (m.parse::<f64>(), sec.parse::<f64>(), frac.parse::<f64>()) {
                    return Some(m * 60.0 + sec + f / 10f64.powi(frac.len() as i32));
                }
            }
        }
    }
    let parts: Vec<&str> = v.split(':').collect();
    if parts.len() == 3 {
        let m: f64 = parts[0].parse().ok()?;
        let sec: f64 = parts[1].parse().ok()?;
        let f: f64 = parts[2].parse().ok()?;
        Some(m * 60.0 + sec + f / 75.0)
    } else if parts.len() == 2 {
        let m: f64 = parts[0].parse().ok()?;
        let sec: f64 = parts[1].parse().ok()?;
        Some(m * 60.0 + sec)
    } else {
        None
    }
}
pub fn parse_cue(text: &str) -> Vec<CueFile> {
    // BOM 唔剝走第一行指令會認唔到（例如 BOM+FILE）；CRLF 靠 trim。
    let text = text.trim_start_matches('\u{feff}');
    let mut files: Vec<CueFile> = Vec::new();
    let mut album_title: Option<String> = None;
    let mut album_performer: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() { continue; }
        let mut split = line.splitn(2, char::is_whitespace);
        let cmd = split.next().unwrap_or("").to_ascii_uppercase();
        let rest = split.next().unwrap_or("").trim();
        match cmd.as_str() {
            "FILE" => {
                // FILE "name.flac" APE / WAVE / MP3 / BINARY / FLAC…：
                // 尾嘅類型 token 唔理係咩都接受（有啲 cue 寫 APE）；
                // 冇引號而檔名有空格嗰陣，剝走尾 token 就係成個檔名。
                let name = if rest.starts_with('"') {
                    rest[1..].split('"').next().unwrap_or("").to_string()
                } else if rest.starts_with('\'') {
                    rest[1..].split('\'').next().unwrap_or("").to_string()
                } else {
                    let mut parts: Vec<&str> = rest.split_whitespace().collect();
                    if parts.len() > 1 {
                        let last = parts[parts.len() - 1].to_ascii_uppercase();
                        if ["WAVE","APE","MP3","BINARY","MOTOROLA","FLAC","AIFF","OGG","WAV","AAC","M4A"].contains(&last.as_str()) {
                            parts.pop();
                        }
                    }
                    parts.join(" ")
                };
                files.push(CueFile {
                    file: name,
                    album_title: album_title.clone(),
                    album_performer: album_performer.clone(),
                    tracks: Vec::new(),
                    index01_count: 0,
                });
            }
            "TRACK" => {
                if files.is_empty() {
                    // 冇 FILE 行嘅 cue：開一個冇檔名嘅段，配對靠同 stem / 同資料夾唯一音訊檔
                    files.push(CueFile { file: String::new(), album_title: album_title.clone(), album_performer: album_performer.clone(), tracks: Vec::new(), index01_count: 0 });
                }
                if let Some(f) = files.last_mut() {
                    let mut parts = rest.split_whitespace();
                    let no: u32 = parts.next().and_then(|n| n.parse().ok())
                        .unwrap_or((f.tracks.len() + 1) as u32);
                    // TRACK nn AUDIO 先係歌；MODE1/2048、CDI 等 data
                    // track 唔展開。冇寫類型當 AUDIO（容忍）。
                    let is_audio = parts.next()
                        .map(|t| t.eq_ignore_ascii_case("AUDIO"))
                        .unwrap_or(true);
                    f.tracks.push(CueTrack { no, title: None, performer: None, start_secs: 0.0, pregap_secs: None, pregap_dur_secs: None, has_index01: false, is_audio });
                }
            }
            "TITLE" => {
                let v = cue_unquote(rest);
                if let Some(t) = files.last_mut().and_then(|f| f.tracks.last_mut()) {
                    t.title = Some(v);
                } else if let Some(f) = files.last_mut() {
                    f.album_title = Some(v.clone());
                    album_title = Some(v);
                } else {
                    album_title = Some(v);
                }
            }
            "PERFORMER" => {
                let v = cue_unquote(rest);
                if let Some(t) = files.last_mut().and_then(|f| f.tracks.last_mut()) {
                    t.performer = Some(v);
                } else if let Some(f) = files.last_mut() {
                    f.album_performer = Some(v.clone());
                    album_performer = Some(v);
                } else {
                    album_performer = Some(v);
                }
            }
            "INDEX" => {
                let mut it = rest.split_whitespace();
                let idx: u32 = it.next().and_then(|n| n.parse().ok()).unwrap_or(1);
                let secs = it.next().and_then(cue_time);
                if idx == 1 {
                    // INDEX 01 計入而家呢段 FILE，就算首歌嘅 TRACK
                    // 宣告喺上一段尾（已分好檔案 cue 嘅寫法）都照計，
                    // 每段一條就係已分好檔案，唔拆。
                    if let Some(f) = files.last_mut() { f.index01_count += 1; }
                }
                if let (Some(t), Some(secs)) = (
                    files.last_mut().and_then(|f| f.tracks.last_mut()),
                    secs,
                ) {
                    if idx == 0 { t.pregap_secs = Some(secs); }
                    else if idx == 1 { t.start_secs = secs; t.has_index01 = true; }
                }
            }
            "PREGAP" => {
                if let (Some(t), Some(secs)) = (
                    files.last_mut().and_then(|f| f.tracks.last_mut()),
                    cue_time(rest.split_whitespace().next().unwrap_or("")),
                ) {
                    t.pregap_dur_secs = Some(secs);
                }
            }
            _ => {}
        }
    }
    // 最尾一段可能得 INDEX 01 冇 TRACK（已分好檔案 cue 最後一首
    // 嘅 TRACK 宣告喺上一段尾），嗰段都要保留，先數得啱段數同
    // 對得返最後一首嘅獨立檔案。
    files.retain(|f| !f.tracks.is_empty() || f.index01_count > 0);
    files
}
/// 由原檔 meta + cue 展開虛擬分曲。pregap（INDEX 00）屬上一首：
/// 時長／邊界 = 下一首 INDEX 01 減自己 INDEX 01；最後一首去到檔案結尾。
/// INDEX 00 只係下一首嘅 pregap 起點，唔做切歌邊界，否則上一首會喺
/// 中段被切走、下一首時長亦會短咗成段 pregap。
pub fn expand_cue_tracks(base: &TrackMeta, cue: &CueFile) -> Vec<TrackMeta> {
    let total = base.duration_secs.unwrap_or(0.0);
    let included = cue_included_tracks(cue);
    let mut out = Vec::new();
    for (i, t) in included.iter().enumerate() {
        let start = t.start_secs.max(0.0);
        if total > 0.0 && start >= total { continue; }
        let end = included.get(i + 1)
            .map(|n| n.start_secs)
            .filter(|e| *e > start)
            .or(if total > start { Some(total) } else { None });
        let mut m = base.clone();
        m.path = format!("{}#cue:{}", base.path, t.no);
        m.title = t.title.clone().or_else(|| Some(format!("Track {:02}", t.no)));
        m.artist = t.performer.clone()
            .or_else(|| cue.album_performer.clone())
            .or_else(|| base.artist.clone());
        m.album = cue.album_title.clone().or_else(|| base.album.clone());
        m.duration_secs = end.map(|e| (e - start).max(0.0));
        m.cue_start_secs = Some(start);
        m.cue_end_secs = end;
        m.cue_track_no = Some(t.no);
        m.lyrics_text = None; // 同名 .lrc 係成個檔嘅，唔套落分曲
        out.push(m);
    }
    out
}
/// 檔名正規化比較：去空格/標點/大小楷，全形半形差異都當同名。
fn cue_norm_name(v: &str) -> String {
    v.chars()
        .map(|c| {
            let c = if ('\u{ff01}'..='\u{ff5e}').contains(&c) {
                char::from_u32(c as u32 - 0xfee0).unwrap_or(c)
            } else { c };
            c.to_lowercase().next().unwrap_or(c)
        })
        .filter(|c| c.is_alphanumeric())
        .collect()
}
fn cue_ref_stem(file: &str) -> String {
    Path::new(file).file_stem().map(|n| cue_norm_name(&n.to_string_lossy())).unwrap_or_default()
}
/// 一個資料夾入面嘅 cue 索引（畀成批舊庫遷移共用，唔使逐首重掃資料夾）。
pub struct CueFolderIndex {
    cues: Vec<(PathBuf, Vec<CueFile>)>,
    audio_files: Vec<PathBuf>,
}
pub fn cue_folder_index(dir: &Path) -> CueFolderIndex {
    let mut cue_paths: Vec<PathBuf> = Vec::new();
    let mut audio_files: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.filter_map(|e| e.ok()) {
            let p = e.path();
            if !p.is_file() { continue; }
            if ext_of(&p) == "cue" { cue_paths.push(p); }
            else if is_audio_path(&p) { audio_files.push(p); }
        }
    }
    cue_paths.sort();
    audio_files.sort();
    let cues = cue_paths.into_iter().filter_map(|p| {
        let text = crate::lyrics::read_text_file(&p).ok()?;
        let parsed = parse_cue(&text);
        if parsed.is_empty() { None } else { Some((p, parsed)) }
    }).collect();
    CueFolderIndex { cues, audio_files }
}
impl CueFolderIndex {
    /// 配對優先次序：FILE 檔名完全對上 > FILE stem 對上（副檔名唔同，
    /// 例如 cue 寫 .wav 實際係 .flac）> cue 檔同 stem（單段）>
    /// 資料夾得一個音訊檔而 cue 單段（檔名完全唔同都配）。
    pub fn match_audio(&self, audio: &Path) -> Option<CueFile> {
        let audio_name = audio.file_name()?.to_string_lossy().to_lowercase();
        let stem = cue_norm_name(&audio.file_stem()?.to_string_lossy());
        // 多 FILE 已分好檔案 cue 成份跳過：每首歌已經係獨立檔案，
        // 唔拆虛擬分曲（拆咗會多首時長錯誤嘅重複歌）。段唔可以
        // 安全拆（得一首屬於呢個檔、曲號重複等）同樣跳過。
        // 同一優先級有兩份唔同內容嘅 cue 都對上呢個檔：唔確定
        // 用邊份，唔拆，成個檔一首（內容相同就當一份）。
        let signature = |f: &CueFile| f.tracks.iter()
            .map(|t| format!("{}|{:?}|{:?}|{}|{:?}", t.no, t.title, t.performer, t.start_secs, t.pregap_secs))
            .collect::<Vec<_>>().join(";");
        let pick = |candidates: Vec<&CueFile>| -> Option<Option<CueFile>> {
            // None = 呢級冇候選，去下一級；Some(None) = 有候選但
            // 內容互相矛盾，唔拆；Some(Some) = 唯一候選。
            if candidates.is_empty() { return None; }
            let sig = signature(candidates[0]);
            if candidates.iter().all(|f| signature(f) == sig) {
                Some(Some(candidates[0].clone()))
            } else {
                Some(None)
            }
        };
        let usable: Vec<&Vec<CueFile>> = self.cues.iter().map(|(_, f)| f)
            .filter(|f| !cue_is_split_multi_file(f)).collect();
        // 1. FILE 完全對上
        let cands: Vec<&CueFile> = usable.iter().flat_map(|files| files.iter())
            .filter(|f| cue_section_splittable(f))
            .filter(|f| {
                let ref_name = Path::new(&f.file).file_name()
                    .map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                !ref_name.is_empty() && ref_name == audio_name
            }).collect();
        if let Some(r) = pick(cands) { return r; }
        // 2. FILE stem 對上（副檔名唔同）
        let cands: Vec<&CueFile> = usable.iter().flat_map(|files| files.iter())
            .filter(|f| cue_section_splittable(f))
            .filter(|f| !f.file.is_empty() && cue_ref_stem(&f.file) == stem).collect();
        if let Some(r) = pick(cands) { return r; }
        // 3. cue 檔同 stem、單段（FILE 寫錯名都配；冇 FILE 行都得）
        let cands: Vec<&CueFile> = self.cues.iter()
            .filter(|(_, files)| !cue_is_split_multi_file(files) && files.len() == 1
                && cue_section_splittable(&files[0]))
            .filter(|(cue_path, _)| {
                cue_path.file_stem().map(|n| cue_norm_name(&n.to_string_lossy())).unwrap_or_default() == stem
            })
            .map(|(_, files)| &files[0]).collect();
        if let Some(r) = pick(cands) { return r; }
        // 4. 資料夾得一個音訊檔、得一個 cue 單段：點寫都係配呢個檔
        if self.audio_files.len() == 1 && self.cues.len() == 1 && self.cues[0].1.len() == 1
            && cue_section_splittable(&self.cues[0].1[0]) {
            return Some(self.cues[0].1[0].clone());
        }
        None
    }
    /// 同資料夾有冇外置 .cue 引用呢個音訊檔（唔理拆唔拆得）：
    /// 有外置 cue 但唔拆嗰陣，唔好再用內嵌 CUESHEET 拆，兩邊
    /// 講法唔同嗰陣以睇得到嘅外置檔為準，成個檔一首。
    pub fn references_audio(&self, audio: &Path) -> bool {
        let Some(audio_name) = audio.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return false };
        let stem = cue_norm_name(&audio.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
        for (cue_path, files) in &self.cues {
            for f in files {
                let ref_name = Path::new(&f.file).file_name()
                    .map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                if (!ref_name.is_empty() && ref_name == audio_name)
                    || (!f.file.is_empty() && cue_ref_stem(&f.file) == stem) {
                    return true;
                }
            }
            if files.len() == 1 {
                let cue_stem = cue_path.file_stem()
                    .map(|n| cue_norm_name(&n.to_string_lossy())).unwrap_or_default();
                if cue_stem == stem { return true; }
            }
        }
        false
    }
    /// 舊庫遷移用：呢個音訊檔係咪屬於一份多 FILE 已分好檔案 cue，
    /// 係就回傳「曲號 → 嗰首歌嘅獨立檔案路徑」對照，畀之前錯誤
    /// 拆出嚟嘅虛擬分曲喺播放清單入面對返啱嘅分好檔案。
    /// 曲號次序同 FILE 段次序一一對應（每段一首）。
    pub fn split_cue_remap(&self, audio: &Path) -> Option<Vec<(u32, PathBuf)>> {
        let audio_name = audio.file_name()?.to_string_lossy().to_lowercase();
        let stem = cue_norm_name(&audio.file_stem()?.to_string_lossy());
        for (_, files) in &self.cues {
            if !cue_is_split_multi_file(files) { continue; }
            let belongs = files.iter().any(|f| {
                let ref_name = Path::new(&f.file).file_name()
                    .map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                (!ref_name.is_empty() && ref_name == audio_name)
                    || (!f.file.is_empty() && cue_ref_stem(&f.file) == stem)
            });
            if !belongs { continue; }
            return Some(split_cue_remap_of(files, &self.audio_files));
        }
        None
    }
}
/// 已分好檔案 cue 嘅曲號 → 獨立檔案對照：曲目出現次序同 FILE
/// 段次序對應；段嘅 FILE 名喺資料夾音訊檔入面搵返實際檔案
/// （副檔名唔同用 stem 對），搵唔到嗰首就唔入對照。
fn split_cue_remap_of(files: &[CueFile], audio_files: &[PathBuf]) -> Vec<(u32, PathBuf)> {
    let track_nos: Vec<u32> = files.iter().flat_map(|f| f.tracks.iter().map(|t| t.no)).collect();
    let mut out = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let Some(&no) = track_nos.get(i) else { continue };
        let ref_name = Path::new(&f.file).file_name()
            .map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let rs = cue_ref_stem(&f.file);
        let found = audio_files.iter().find(|a| {
            a.file_name().map(|n| n.to_string_lossy().to_lowercase()) == Some(ref_name.clone())
        }).or_else(|| audio_files.iter().find(|a| {
            !rs.is_empty()
                && a.file_stem().map(|n| cue_norm_name(&n.to_string_lossy())) == Some(rs.clone())
        }));
        if let Some(p) = found { out.push((no, p.clone())); }
    }
    out
}
/// 內嵌已分好檔案 cue 嘅曲號 → 獨立檔案對照（舊庫遷移用）：
/// 內嵌 CUESHEET 係多 FILE 已分好檔案寫法嗰陣先有對照。
pub fn embedded_split_cue_remap(audio: &Path) -> Option<Vec<(u32, PathBuf)>> {
    let tagged = Probe::open(audio).and_then(|p| p.read()).ok()?;
    let text = embedded_cue_text(&tagged)?;
    let files = parse_cue(&text);
    if !cue_is_split_multi_file(&files) { return None; }
    let dir = audio.parent()?;
    let index = cue_folder_index(dir);
    Some(split_cue_remap_of(&files, &index.audio_files))
}
/// 搵同資料夾入面引用呢個音訊檔嘅 .cue（容忍 FILE 副檔名唔同等寫法）。
#[allow(dead_code)] // 主要畀測試用；正式路徑經 CueFolderIndex
pub fn cue_for_audio(audio: &Path) -> Option<CueFile> {
    let dir = audio.parent()?;
    cue_folder_index(dir).match_audio(audio)
}
/// 讀一個音訊檔：有 cue 就展開分曲，冇就一首。
#[allow(dead_code)]
pub fn read_track_metas(path: &Path) -> Vec<TrackMeta> { read_track_metas_cue(path, true) }
pub fn read_track_metas_cue(path: &Path, cue_enabled: bool) -> Vec<TrackMeta> {
    let base = read_track_meta(path);
    if cue_enabled {
        // 外置 .cue 優先（用戶改得、睇得到，改咗重新整理即跟）；
        // 冇外置先用內嵌 CUESHEET（v1.0.40），搬檔唔漏分曲資料。
        let index = path.parent().map(cue_folder_index);
        let cue = index.as_ref().and_then(|i| i.match_audio(path))
            .or_else(|| {
                // 有外置 cue 引用呢個檔但唔拆（已分好檔案等）：
                // 唔好用內嵌 CUESHEET 拆，兩邊衝突以外部為準。
                if index.as_ref().map(|i| i.references_audio(path)).unwrap_or(false) {
                    None
                } else {
                    base.embedded_cue.as_deref().and_then(|t| pick_embedded_cue(t, path))
                }
            });
        if let Some(cue) = cue {
            let expanded = expand_cue_tracks(&base, &cue);
            if expanded.len() > 1 { return expanded; }
        }
    }
    vec![base]
}
/// 直接讀 .cue 檔：引用嘅音訊檔喺同資料夾就展開（拖放 .cue 用）。
/// FILE 副檔名唔同 / 檔名唔同嗰陣退而求其次：同 stem 音訊檔、
/// cue 同 stem 音訊檔、資料夾唯一音訊檔。
#[allow(dead_code)]
pub fn read_cue_metas(cue_path: &Path) -> Vec<TrackMeta> { read_cue_metas_cue(cue_path, true) }
/// 總開關熄嗰陣拖入 .cue：只加引用嘅音訊檔本身（整檔一首），唔拆。
pub fn read_cue_metas_cue(cue_path: &Path, cue_enabled: bool) -> Vec<TrackMeta> {
    let Ok(text) = crate::lyrics::read_text_file(cue_path) else { return Vec::new() };
    let dir = cue_path.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    let index = cue_folder_index(&dir);
    let cue_stem = cue_path.file_stem().map(|n| cue_norm_name(&n.to_string_lossy())).unwrap_or_default();
    let parsed = parse_cue(&text);
    // 多 FILE 已分好檔案：每首歌已經係獨立檔案，拖入 .cue 只加
    // 嗰啲檔案本身做普通歌，唔展開虛擬分曲（唔理總開關）。
    let split_multi = cue_is_split_multi_file(&parsed);
    let mut out = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for f in parsed {
        let ref_name = Path::new(&f.file).file_name().map(|n| n.to_os_string());
        let mut audio: Option<PathBuf> = None;
        if let Some(name) = &ref_name {
            let exact = dir.join(name);
            if exact.is_file() && is_audio_path(&exact) { audio = Some(exact); }
        }
        if audio.is_none() && !f.file.is_empty() {
            let rs = cue_ref_stem(&f.file);
            audio = index.audio_files.iter().find(|a| {
                a.file_stem().map(|n| cue_norm_name(&n.to_string_lossy())) == Some(rs.clone())
            }).cloned();
        }
        // 已分好檔案 cue 每段對應一首獨立歌，段嘅檔案唔喺度就跳過，
        // 唔好退而求其次配錯其他檔案。
        if audio.is_none() && !split_multi {
            audio = index.audio_files.iter().find(|a| {
                a.file_stem().map(|n| cue_norm_name(&n.to_string_lossy())) == Some(cue_stem.clone())
            }).cloned();
        }
        if audio.is_none() && !split_multi && index.audio_files.len() == 1 {
            audio = Some(index.audio_files[0].clone());
        }
        if let Some(audio) = audio {
            if !seen.insert(audio.to_string_lossy().to_lowercase()) { continue; }
            let base = read_track_meta(&audio);
            if cue_enabled && !split_multi && cue_section_splittable(&f) {
                out.extend(expand_cue_tracks(&base, &f));
            } else {
                out.push(base);
            }
        }
    }
    out
}
pub fn is_cue_path(p: &Path) -> bool { ext_of(p) == "cue" }
/// 虛擬分曲 path 剝走 #cue:N 後綴還原真檔案路徑。
pub fn real_path_of(path: &str) -> &str {
    match path.rfind("#cue:") {
        Some(i) if path[i + 5..].chars().all(|c| c.is_ascii_digit()) && i + 5 < path.len() => &path[..i],
        _ => path,
    }
}

pub fn is_audio_path(p: &Path) -> bool {
    AUDIO_EXTS.contains(&ext_of(p).as_str())
}

pub fn parent_folder(p: &str) -> String {
    PathBuf::from(p)
        .parent()
        .map(|d| d.to_string_lossy().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;


    #[test]
    fn cue_parse_and_expand_two_tracks_with_pregap() {
        let cue = parse_cue("PERFORMER \"Album Artist\"\nTITLE \"Album\"\nFILE \"album.flac\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"First\"\n    PERFORMER \"A\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Second (Instrumental)\"\n    INDEX 00 03:28:00\n    INDEX 01 03:30:00\n");
        assert_eq!(cue.len(), 1);
        assert_eq!(cue[0].tracks.len(), 2);
        let mut base = read_track_meta(std::path::Path::new("album.flac"));
        base.path = "C:\\Music\\album.flac".to_string();
        base.duration_secs = Some(600.0);
        let out = expand_cue_tracks(&base, &cue[0]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].path, "C:\\Music\\album.flac#cue:1");
        assert_eq!(out[0].duration_secs, Some(210.0)); // pregap 屬上一首，去到下一首 INDEX 01
        assert_eq!(out[1].cue_start_secs, Some(210.0));
        assert_eq!(out[1].duration_secs, Some(390.0));
        assert_eq!(out[1].artist.as_deref(), Some("Album Artist"));
        assert_eq!(real_path_of(&out[1].path), "C:\\Music\\album.flac");
    }

    #[test]
    fn cue_ape_type_four_tracks_pregaps_and_performers() {
        // FILE 類型寫 APE（唔係 WAVE）都要接受；pregap 屬上一首，邊界係下一首 INDEX 01
        let cue = parse_cue("REM GENRE Anime\nPERFORMER \"Album Artist\"\nTITLE \"Album\"\nFILE \"album disc.flac\" APE\n  TRACK 01 AUDIO\n    TITLE \"First Song\"\n    PERFORMER \"Singer A\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Second Song\"\n    PERFORMER \"Singer B\"\n    INDEX 00 04:55:00\n    INDEX 01 04:57:00\n  TRACK 03 AUDIO\n    TITLE \"First Song (Instrumental)\"\n    PERFORMER \"Singer A\"\n    INDEX 00 09:50:00\n    INDEX 01 09:52:00\n  TRACK 04 AUDIO\n    TITLE \"Second Song (Instrumental)\"\n    PERFORMER \"Singer B\"\n    INDEX 00 14:45:00\n    INDEX 01 14:47:00\n");
        assert_eq!(cue.len(), 1);
        assert_eq!(cue[0].file, "album disc.flac");
        assert_eq!(cue[0].tracks.len(), 4);
        let mut base = read_track_meta(std::path::Path::new("album disc.flac"));
        base.path = "C:\\Music\\album disc.flac".to_string();
        base.duration_secs = Some(1180.0);
        let out = expand_cue_tracks(&base, &cue[0]);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0].artist.as_deref(), Some("Singer A"));
        assert_eq!(out[1].artist.as_deref(), Some("Singer B"));
        assert_eq!(out[0].duration_secs, Some(297.0)); // 去到第二首 INDEX 01，pregap 計入第一首
        assert_eq!(out[2].cue_start_secs, Some(592.0));
        assert!(out[2].title.as_deref().unwrap().contains("Instrumental"));
        assert!(out[3].title.as_deref().unwrap().contains("Instrumental"));
    }

    #[test]
    fn cue_long_pregap_belongs_to_previous_track() {
        // INDEX 00 距 INDEX 01 好遠嗰陣，上一首唔可以喺 INDEX 00 被切走
        let cue = parse_cue("FILE \"album.flac\" APE\n  TRACK 01 AUDIO\n    TITLE \"One\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Two\"\n    INDEX 00 02:32:25\n    INDEX 01 04:57:14\n  TRACK 03 AUDIO\n    TITLE \"One (Instrumental)\"\n    INDEX 00 07:23:31\n    INDEX 01 09:45:41\n  TRACK 04 AUDIO\n    TITLE \"Two (Instrumental)\"\n    INDEX 00 14:40:04\n    INDEX 01 14:42:01\n");
        let mut base = read_track_meta(std::path::Path::new("album.flac"));
        base.path = "C:\\Music\\album.flac".to_string();
        base.duration_secs = Some(1040.0);
        let out = expand_cue_tracks(&base, &cue[0]);
        let d: Vec<f64> = out.iter().map(|t| t.duration_secs.unwrap()).collect();
        assert!((d[0] - 297.19).abs() < 0.01, "{d:?}"); // 約 4:57
        assert!((d[1] - 288.36).abs() < 0.01, "{d:?}"); // 約 4:48
        assert!((d[2] - 296.47).abs() < 0.01, "{d:?}"); // 約 4:56
        assert_eq!(out[0].cue_end_secs, out[1].cue_start_secs);
        assert_eq!(out[1].cue_end_secs, out[2].cue_start_secs);
    }

    #[test]
    fn cue_matching_tolerates_ext_and_name_mismatch() {
        let dir = std::env::temp_dir().join("mp-test-cue-match");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("disc.flac"), b"x").unwrap();
        // FILE 寫 .wav、實際 .flac；cue 同 stem
        std::fs::write(dir.join("disc.cue"),
            "FILE \"disc.wav\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"One\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Two\"\n    INDEX 01 03:00:00\n").unwrap();
        let m = cue_for_audio(&dir.join("disc.flac")).expect("ext mismatch should match");
        assert_eq!(m.tracks.len(), 2);
        // FILE 名完全唔同、cue 同 stem
        std::fs::write(dir.join("disc.cue"),
            "FILE \"something else.wav\" APE\n  TRACK 01 AUDIO\n    TITLE \"One\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Two\"\n    INDEX 01 03:00:00\n").unwrap();
        assert!(cue_for_audio(&dir.join("disc.flac")).is_some());
        // 冇 FILE 行、cue 同 stem
        std::fs::write(dir.join("disc.cue"),
            "  TRACK 01 AUDIO\n    TITLE \"One\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Two\"\n    INDEX 01 03:00:00\n").unwrap();
        assert!(cue_for_audio(&dir.join("disc.flac")).is_some());
        // 多一個音訊檔 + cue 唔同名：唔亂配
        std::fs::write(dir.join("other.flac"), b"x").unwrap();
        std::fs::rename(dir.join("disc.cue"), dir.join("unrelated.cue")).unwrap();
        assert!(cue_for_audio(&dir.join("disc.flac")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn embedded_cue_pick_segment_and_parse() {
        // 內嵌 CUESHEET 冇 FILE 行都得；多段揀 FILE 對上嗰段
        let text = "PERFORMER \"Album Artist\"\nTITLE \"Album\"\nFILE \"disc1.flac\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"D1 One\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"D1 Two\"\n    INDEX 01 03:00:00\nFILE \"disc2.flac\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"D2 One\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"D2 Two\"\n    INDEX 01 04:00:00\n";
        let cue = pick_embedded_cue(text, Path::new("C:\\Music\\disc2.flac")).unwrap();
        assert_eq!(cue.tracks.len(), 2);
        assert_eq!(cue.tracks[0].title.as_deref(), Some("D2 One"));
        // 冇 FILE 行：第一段照用
        let cue2 = pick_embedded_cue("TRACK 01 AUDIO\n TITLE \"One\"\n INDEX 01 00:00:00\nTRACK 02 AUDIO\n TITLE \"Two\"\n INDEX 01 02:00:00\n",
            Path::new("C:\\Music\\whatever.flac")).unwrap();
        assert_eq!(cue2.tracks.len(), 2);
        // 唔係 cue 內容：None
        assert!(pick_embedded_cue("hello world", Path::new("x.flac")).is_none());
    }

    #[test]
    fn cue_multi_file_split_tracks_are_not_expanded() {
        // 已分好檔案寫法：每首歌一個 FILE，下一首嘅 TRACK/INDEX 00
        // 掛喺上一段尾，INDEX 01 00:00:00 喺自己段入面。每段得一條
        // INDEX 01，成份 cue 唔可以展開虛擬分曲，否則每首歌多一首
        // 時長錯誤嘅重複分曲。
        let text = "REM GENRE Vocaloid\nPERFORMER \"Singer\"\nTITLE \"Album\"\nFILE \"01 - Singer - First.wav\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"First\"\n    PERFORMER \"Singer\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Second\"\n    PERFORMER \"Singer\"\n    INDEX 00 03:29:35\nFILE \"02 - Singer - Second.wav\" WAVE\n    INDEX 01 00:00:00\n  TRACK 03 AUDIO\n    TITLE \"Third\"\n    PERFORMER \"Singer\"\n    INDEX 00 02:40:40\nFILE \"03 - Singer - Third.wav\" WAVE\n    INDEX 01 00:00:00\n";
        let parsed = parse_cue(text);
        assert_eq!(parsed.len(), 3);
        assert!(parsed.iter().all(|f| f.index01_count == 1), "{parsed:?}");
        assert!(cue_is_split_multi_file(&parsed));
        // 內嵌同一份 cue 都唔拆
        assert!(pick_embedded_cue(text, Path::new("02 - Singer - Second.flac")).is_none());
        // 合規寫法（TRACK 宣告喺自己段入面）一樣係已分好檔案
        let compliant = parse_cue("FILE \"01.wav\" WAVE\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\nFILE \"02.wav\" WAVE\n  TRACK 02 AUDIO\n    INDEX 01 00:00:00\n");
        assert!(cue_is_split_multi_file(&compliant));
        // 多 FILE 但每段多首（兩張碟合併檔）唔係已分好，照拆
        let discs = parse_cue("FILE \"disc1.flac\" WAVE\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 01 03:00:00\nFILE \"disc2.flac\" WAVE\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 01 04:00:00\n");
        assert!(!cue_is_split_multi_file(&discs));

        let dir = std::env::temp_dir().join("mp-test-cue-split-multi");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["01 - Singer - First.flac", "02 - Singer - Second.flac", "03 - Singer - Third.flac"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        std::fs::write(dir.join("album.cue"), text).unwrap();
        // 每個分好檔案都唔配 cue 拆分，讀出嚟係普通一首
        for n in ["01 - Singer - First.flac", "02 - Singer - Second.flac", "03 - Singer - Third.flac"] {
            assert!(cue_for_audio(&dir.join(n)).is_none(), "{n}");
            let metas = read_track_metas(&dir.join(n));
            assert_eq!(metas.len(), 1, "{n}");
            assert!(metas[0].cue_track_no.is_none(), "{n}");
        }
        // 拖入 .cue：加三個分好檔案本身，冇虛擬分曲、冇重複
        let metas = read_cue_metas(&dir.join("album.cue"));
        assert_eq!(metas.len(), 3);
        assert!(metas.iter().all(|m| m.cue_track_no.is_none() && !m.path.contains("#cue:")));
        // 舊庫遷移對照：曲號 2 對返第二個分好檔案
        let index = cue_folder_index(&dir);
        let remap = index.split_cue_remap(&dir.join("01 - Singer - First.flac")).expect("split remap");
        assert_eq!(remap.len(), 3);
        assert_eq!(remap[1].0, 2);
        assert!(remap[1].1.ends_with("02 - Singer - Second.flac"), "{remap:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cue_variants_safe_fallbacks() {
        let base = |dur: f64| {
            let mut b = read_track_meta(Path::new("x.flac"));
            b.path = "C:\\Music\\x.flac".to_string();
            b.duration_secs = Some(dur);
            b
        };
        // 混雜多 FILE：第一段兩首、第二段一首（第三首 stub 掛喺
        // 第一段尾）——第一段拆兩首唔多 stub，第二段唔拆。
        let mixed = parse_cue("FILE \"a.flac\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"One\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Two\"\n    INDEX 01 03:00:00\n  TRACK 03 AUDIO\n    TITLE \"Three\"\n    INDEX 00 05:50:00\nFILE \"b.flac\" WAVE\n    INDEX 01 00:00:00\n");
        assert!(!cue_is_split_multi_file(&mixed));
        assert!(cue_section_splittable(&mixed[0]));
        assert!(!cue_section_splittable(&mixed[1]));
        let out = expand_cue_tracks(&base(360.0), &mixed[0]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1].duration_secs, Some(180.0));
        // 淨 INDEX 00、冇 INDEX 01：唔拆
        let no01 = parse_cue("FILE \"a.flac\" WAVE\n  TRACK 01 AUDIO\n    INDEX 00 00:00:00\n  TRACK 02 AUDIO\n    INDEX 00 03:00:00\n");
        assert!(!cue_section_splittable(&no01[0]));
        // 曲號唔連續但唔重複：照拆，保留原曲號；曲號重複：唔拆
        let nonseq = parse_cue("FILE \"a.flac\" WAVE\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n  TRACK 03 AUDIO\n    INDEX 01 03:00:00\n  TRACK 07 AUDIO\n    INDEX 01 06:00:00\n");
        assert!(cue_section_splittable(&nonseq[0]));
        assert_eq!(expand_cue_tracks(&base(540.0), &nonseq[0])[2].cue_track_no, Some(7));
        let dupno = parse_cue("FILE \"a.flac\" WAVE\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n  TRACK 01 AUDIO\n    INDEX 01 03:00:00\n");
        assert!(!cue_section_splittable(&dupno[0]));
        // 冇引號 FILE（檔名有空格）+ BOM + CRLF + unicode 標題
        let bom = parse_cue("\u{feff}FILE my album file.flac WAVE\r\n  TRACK 01 AUDIO\r\n    TITLE \"一首歌\"\r\n    INDEX 01 00:00:00\r\n  TRACK 02 AUDIO\r\n    TITLE \"二首歌\"\r\n    INDEX 01 03:00:00\r\n");
        assert_eq!(bom[0].file, "my album file.flac");
        assert!(cue_section_splittable(&bom[0]));
        assert_eq!(expand_cue_tracks(&base(360.0), &bom[0])[0].title.as_deref(), Some("一首歌"));
        // FLAGS/ISRC/CATALOG/REM/PREGAP/POSTGAP 唔影響拆分
        let misc = parse_cue("CATALOG 1234567890123\nREM COMMENT \"x\"\nPERFORMER \"Disc Artist\"\nFILE \"a.flac\" WAVE\n  TRACK 01 AUDIO\n    FLAGS DCP\n    ISRC JPXXX0000001\n    INDEX 01 00:00:00\n    POSTGAP 00:02:00\n  TRACK 02 AUDIO\n    PREGAP 00:02:00\n    INDEX 01 03:02:00\n");
        assert!(cue_section_splittable(&misc[0]));
        let out = expand_cue_tracks(&base(360.0), &misc[0]);
        assert_eq!(out.len(), 2);
        // 冇歌名用 Track NN，歌手用碟級 PERFORMER
        assert_eq!(out[0].title.as_deref(), Some("Track 01"));
        assert_eq!(out[0].artist.as_deref(), Some("Disc Artist"));
        // 隱藏 pregap 歌：第一首 INDEX 00 喺 0、INDEX 01 之後，
        // 唔另外拆隱藏歌，分曲由 INDEX 01 開始
        let hidden = parse_cue("FILE \"a.flac\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"One\"\n    INDEX 00 00:00:00\n    INDEX 01 02:00:00\n  TRACK 02 AUDIO\n    TITLE \"Two\"\n    INDEX 01 05:00:00\n");
        let out = expand_cue_tracks(&base(480.0), &hidden[0]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].cue_start_secs, Some(120.0));
        // data track 唔展開，audio 分曲照拆
        let data = parse_cue("FILE \"a.flac\" WAVE\n  TRACK 01 MODE1/2048\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"One\"\n    INDEX 01 01:00:00\n  TRACK 03 AUDIO\n    TITLE \"Two\"\n    INDEX 01 04:00:00\n");
        assert!(cue_section_splittable(&data[0]));
        let out = expand_cue_tracks(&base(420.0), &data[0]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].cue_track_no, Some(2));
    }

    #[test]
    fn cue_folder_variants_safe_fallbacks() {
        let dir = std::env::temp_dir().join("mp-test-cue-variants");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("album.flac"), b"x").unwrap();
        std::fs::write(dir.join("other.flac"), b"x").unwrap();
        // 同 stem 兩份內容唔同嘅 cue 都引用同一檔：唔確定，唔拆
        std::fs::write(dir.join("a.cue"),
            "FILE \"album.flac\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"One\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Two\"\n    INDEX 01 03:00:00\n").unwrap();
        std::fs::write(dir.join("b.cue"),
            "FILE \"album.flac\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"Uno\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Dos\"\n    INDEX 01 04:00:00\n").unwrap();
        assert!(cue_for_audio(&dir.join("album.flac")).is_none());
        // 內容相同嘅兩份 cue：當一份，照拆
        std::fs::copy(dir.join("a.cue"), dir.join("b.cue")).unwrap();
        assert!(cue_for_audio(&dir.join("album.flac")).is_some());
        // cue 喺子資料夾：唔配上層音訊檔，普通一首
        std::fs::remove_file(dir.join("a.cue")).unwrap();
        std::fs::remove_file(dir.join("b.cue")).unwrap();
        std::fs::write(dir.join("sub").join("album.cue"),
            "FILE \"album.flac\" WAVE\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 01 03:00:00\n").unwrap();
        assert!(cue_for_audio(&dir.join("album.flac")).is_none());
        // 重複 FILE 段（同一檔寫兩次）：拖入 cue 只拆一次，唔重複
        std::fs::write(dir.join("dup.cue"),
            "FILE \"album.flac\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"One\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Two\"\n    INDEX 01 03:00:00\nFILE \"album.flac\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"One\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Two\"\n    INDEX 01 03:00:00\n").unwrap();
        let metas = read_cue_metas(&dir.join("dup.cue"));
        assert_eq!(metas.len(), 2, "{metas:?}");
        // 引用檔案唔存在（已分好檔案 cue 缺一首）：拖入 cue 只加
        // 存在嗰啲分好檔案，唔配錯其他檔案
        std::fs::write(dir.join("01.flac"), b"x").unwrap();
        std::fs::write(dir.join("split.cue"),
            "FILE \"01.wav\" WAVE\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 00 03:00:00\nFILE \"02.wav\" WAVE\n    INDEX 01 00:00:00\n").unwrap();
        let metas = read_cue_metas(&dir.join("split.cue"));
        assert_eq!(metas.len(), 1, "{metas:?}");
        assert!(metas[0].path.ends_with("01.flac"));
        assert!(metas[0].cue_track_no.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }


    #[test]
    fn embedded_lyrics_prefer_synced_and_parse_sylt() {
        let chosen = choose_embedded_lyrics(vec![
            "plain line one\nplain line two".to_string(),
            "[00:01.00]one\n[00:02.00]two".to_string(),
        ]).unwrap();
        assert!(chosen.contains("[00:01.00]one"));
        let mut sylt = vec![3u8];
        sylt.extend_from_slice(b"jpn");
        sylt.extend_from_slice(&[2, 1]);
        sylt.push(0); // 空描述
        sylt.extend_from_slice("一行".as_bytes()); sylt.push(0);
        sylt.extend_from_slice(&1500u32.to_be_bytes());
        sylt.extend_from_slice("二行".as_bytes()); sylt.push(0);
        sylt.extend_from_slice(&62500u32.to_be_bytes());
        assert_eq!(parse_sylt(&sylt).unwrap(), "[00:01.50]一行\n[01:02.50]二行");
    }

    #[test]
    fn mp3_uslt_embedded_lyrics_are_read() {
        fn frame(id: &str, body: &[u8]) -> Vec<u8> {
            let mut v = id.as_bytes().to_vec();
            v.extend_from_slice(&(body.len() as u32).to_be_bytes());
            v.extend_from_slice(&[0, 0]);
            v.extend_from_slice(body);
            v
        }
        let mut uslt = vec![3u8];
        uslt.extend_from_slice(b"jpn");
        uslt.push(0);
        uslt.extend_from_slice("[00:01.00]内嵌歌詞\n[00:02.00]第二行".as_bytes());
        let tag = frame("USLT", &uslt);
        let size = tag.len();
        let mut mp3 = b"ID3".to_vec();
        mp3.extend_from_slice(&[3, 0, 0]);
        mp3.extend_from_slice(&[
            ((size >> 21) & 0x7F) as u8,
            ((size >> 14) & 0x7F) as u8,
            ((size >> 7) & 0x7F) as u8,
            (size & 0x7F) as u8,
        ]);
        mp3.extend_from_slice(&tag);
        for _ in 0..20 {
            let mut f = vec![0xFF, 0xFB, 0x90, 0x00];
            f.resize(417, 0);
            mp3.extend_from_slice(&f);
        }
        let dir = std::env::temp_dir().join("mp-test-uslt");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let song = dir.join("song.mp3");
        std::fs::write(&song, &mp3).unwrap();
        assert!(read_track_meta(&song).lyrics_text.unwrap().contains("内嵌歌詞"));
        assert!(embedded_lyrics_for_audio(&song).unwrap().contains("第二行"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_folder_returns_tracks_images_and_lyrics_without_crashing_on_bad_flac() {
        let dir = std::env::temp_dir().join("mp-test-scan");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("AlbumA")).unwrap();
        // 不是有效的 FLAC：Probe 會失敗，但掃描不應崩潰，歌仍要列出（標籤為空）。
        std::fs::write(dir.join("AlbumA").join("song1.flac"), b"not a flac").unwrap();
        std::fs::write(dir.join("AlbumA").join("cover.jpg"), b"not an image").unwrap();
        let mut lrc = std::fs::File::create(dir.join("AlbumA").join("song1.lrc")).unwrap();
        writeln!(lrc, "[00:01.00]hello").unwrap();
        let res = scan_folder(&dir, 8);
        assert_eq!(res.tracks.len(), 1);
        assert_eq!(res.tracks[0].folder, dir.join("AlbumA").to_string_lossy());
        assert!(res.tracks[0].lyrics_text.as_deref().unwrap_or("").contains("hello"));
        assert_eq!(res.images.len(), 1);
        assert!(res.images[0].is_generic_cover);
        assert_eq!(res.lyrics.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bitrate_stays_in_kbps() {
        // Lofty 回傳的已經係 kbps：~1000 kbps 的 FLAC 絕對唔可以變 1。
        assert_eq!(normalize_bitrate_kbps(Some(1000)), Some(1000));
        assert_eq!(normalize_bitrate_kbps(Some(1411)), Some(1411));
        assert_eq!(normalize_bitrate_kbps(Some(320)), Some(320));
        // 萬一某格式回傳 bps，先至 /1000。
        assert_eq!(normalize_bitrate_kbps(Some(1_411_000)), Some(1411));
        assert_eq!(normalize_bitrate_kbps(None), None);
    }

    #[test]
    fn generic_cover_names_cover_all_image_exts() {
        for n in ["cover.jpg", "cover.jpeg", "cover.png", "cover.webp", "folder.png", "front.webp", "album.jpeg", "封面.png", "COVER.JPG"] {
            assert!(is_generic_cover_name(n), "{n}");
        }
        for n in ["back.jpg", "cover.txt", "mycover.jpg", "cover"] {
            assert!(!is_generic_cover_name(n), "{n}");
        }
    }

    #[test]
    fn list_folder_images_only_direct_folder_with_mtime() {
        let dir = std::env::temp_dir().join("mp-test-cover-recheck");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("cover.png"), b"img").unwrap();
        std::fs::write(dir.join("sub").join("cover.jpg"), b"img").unwrap();
        std::fs::write(dir.join("song.flac"), b"audio").unwrap();
        let imgs = list_folder_images(&[dir.to_string_lossy().to_string(), dir.to_string_lossy().to_string()]);
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].file_name, "cover.png");
        assert!(imgs[0].is_generic_cover);
        assert!(imgs[0].modified_ms.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_ext_uses_magic_bytes_not_mime() {
        assert_eq!(image_ext_of(b"\xff\xd8\xff\xe0xxxxxxxxxxxx", "image/png"), "jpg");
        assert_eq!(image_ext_of(b"\x89PNG\r\n\x1a\nxxxxxxxx", ""), "png");
        assert_eq!(image_ext_of(b"RIFFxxxxWEBPxxxx", ""), "webp");
        assert_eq!(image_ext_of(b"GIF89axxxxxxxxxx", ""), "gif");
        assert_eq!(image_ext_of(b"BMxxxxxxxxxxxxxx", ""), "bmp");
        assert_eq!(image_ext_of(b"not an image at all", ""), "");
        assert_eq!(image_ext_of(b"not an image at all", "image/jpeg"), "jpg");
    }

    #[test]
    fn mp3_id3_apic_embedded_cover_is_extracted() {
        // 砌一個真 ID3v2.3 MP3（TIT2 + APIC 正面封面 JPEG）+ MPEG frame，
        // 驗證 read_track_meta 抽到內嵌封面（用戶 Marcia MP3 嗰種情況）。
        fn frame(id: &str, body: &[u8]) -> Vec<u8> {
            let mut v = id.as_bytes().to_vec();
            v.extend_from_slice(&(body.len() as u32).to_be_bytes());
            v.extend_from_slice(&[0, 0]);
            v.extend_from_slice(body);
            v
        }
        let mut tit2 = vec![3u8];
        tit2.extend_from_slice("紅に染まる恋の花".as_bytes());
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0];
        jpeg.extend_from_slice(&[0x11u8; 200]);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        let mut apic = vec![0u8];
        apic.extend_from_slice(b"image/jpeg\0");
        apic.push(3); // CoverFront
        apic.push(0); // 空描述
        apic.extend_from_slice(&jpeg);
        let mut tag = frame("TIT2", &tit2);
        tag.extend(frame("APIC", &apic));
        let size = tag.len();
        let mut mp3 = b"ID3".to_vec();
        mp3.extend_from_slice(&[3, 0, 0]);
        mp3.extend_from_slice(&[
            ((size >> 21) & 0x7F) as u8,
            ((size >> 14) & 0x7F) as u8,
            ((size >> 7) & 0x7F) as u8,
            (size & 0x7F) as u8,
        ]);
        mp3.extend_from_slice(&tag);
        for _ in 0..20 {
            let mut f = vec![0xFF, 0xFB, 0x90, 0x00];
            f.resize(417, 0);
            mp3.extend_from_slice(&f);
        }
        let dir = std::env::temp_dir().join("mp-test-apic");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let song = dir.join("01. Marcia - song.mp3");
        std::fs::write(&song, &mp3).unwrap();
        std::fs::write(dir.join("cover.jpg"), &jpeg).unwrap();
        let meta = read_track_meta(&song);
        assert_eq!(meta.title.as_deref(), Some("紅に染まる恋の花"));
        assert!(meta.has_embedded_cover, "diag: {:?}", meta.cover_diag);
        let cp = meta.cover_path.expect("cover_path");
        assert!(cp.ends_with(".jpg"), "{cp}");
        assert_eq!(std::fs::read(&cp).unwrap(), jpeg);
        let imgs = list_folder_images(&[dir.to_string_lossy().to_string()]);
        assert_eq!(imgs.len(), 1);
        assert!(imgs[0].is_generic_cover);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_cover_file_rejects_missing_truncated_and_placeholder() {
        let dir = std::env::temp_dir().join("mp-test-cover-validate");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(validate_cover_file(&dir.join("nope.jpg")).is_err());
        // 截斷 JPEG：有頭冇尾
        let trunc = dir.join("trunc.jpg");
        let mut d = vec![0xFF, 0xD8, 0xFF, 0xE0];
        d.resize(200, 0x11);
        std::fs::write(&trunc, &d).unwrap();
        assert!(validate_cover_file(&trunc).unwrap_err().contains("截斷"));
        // 1x1 PNG 佔位圖
        let tiny = dir.join("tiny.png");
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&1u32.to_be_bytes());
        png.extend_from_slice(&1u32.to_be_bytes());
        png.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        png.resize(80, 0);
        png.extend_from_slice(b"IEND\xaeB`\x82");
        std::fs::write(&tiny, &png).unwrap();
        assert!(validate_cover_file(&tiny).unwrap_err().contains("佔位"));
        // 正常尺寸 JPEG（SOF0 300x300 + FFD9）
        let ok = dir.join("ok.jpg");
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01, 0x2C, 0x01, 0x2C, 0x03, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1];
        jpg.resize(300, 0x22);
        jpg.extend_from_slice(&[0xFF, 0xD9]);
        std::fs::write(&ok, &jpg).unwrap();
        let info = validate_cover_file(&ok).unwrap();
        assert_eq!((info.width, info.height), (300, 300));
        // 副檔名唔吻合
        let wrong = dir.join("wrong.png");
        std::fs::write(&wrong, &jpg).unwrap();
        assert!(validate_cover_file(&wrong).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cover_thumb_dedupes_by_content_and_resizes() {
        // 砌一張真 1024×1024 PNG，兩首唔同歌同一張封面：
        // 應該回傳同一個 512 縮圖路徑，原圖只存一份。
        let img = image::RgbImage::from_pixel(1024, 1024, image::Rgb([200, 30, 30]));
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut buf, image::ImageFormat::Png)
            .unwrap();
        let png = buf.into_inner();
        let a = write_embedded_cover(Path::new("D:\\Music\\A\\1.flac"), &png, "image/png").unwrap();
        let b = write_embedded_cover(Path::new("D:\\Music\\A\\2.flac"), &png, "image/png").unwrap();
        assert_eq!(a, b, "同一封面內容應該去重到同一縮圖");
        assert!(a.contains("-t512v2opng.jpg"), "{a}");
        let info = validate_cover_file(Path::new(&a)).unwrap();
        assert_eq!((info.width, info.height), (512, 512));
        // 原圖推得返、尺寸不變（全屏質素）。
        let orig = a.replace("-t512v2opng.jpg", "-orig.png");
        let oinfo = validate_cover_file(Path::new(&orig)).unwrap();
        assert_eq!((oinfo.width, oinfo.height), (1024, 1024));
        assert!(is_deduped_cover_path(Path::new(&a)));
        let _ = std::fs::remove_file(&a);
        let _ = std::fs::remove_file(&orig);
    }

    #[test]
    fn folder_cover_thumb_dedupes_and_keeps_original_in_place() {
        // 資料夾大圖：砌 512 去重縮圖入快取，原圖留原位唔複製。
        let dir = std::env::temp_dir().join("mp-test-folder-thumb");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut img = image::RgbImage::new(1200, 900);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x + y) % 239) as u8]);
        }
        let png = encode_png(img);
        let a = dir.join("cover.png");
        let b = dir.join("front.png");
        std::fs::write(&a, &png).unwrap();
        std::fs::write(&b, &png).unwrap();
        let ta = cover_thumb_for_file(&a).expect("thumb a");
        let tb = cover_thumb_for_file(&b).expect("thumb b");
        assert_eq!(ta, tb, "同一內容去重同一縮圖");
        assert!(ta.contains("-t512v2opng.jpg"), "{ta}");
        assert!(!ta.starts_with(&dir.to_string_lossy().to_string()), "縮圖唔可以寫入歌曲 folder: {ta}");
        let info = validate_cover_file(Path::new(&ta)).unwrap();
        assert_eq!((info.width, info.height), (512, 384));
        // folder_image 帶縮圖、path 保留原圖。
        let fi = folder_image(&a);
        assert_eq!(fi.path, a.to_string_lossy().to_string());
        assert_eq!(fi.thumb_path.as_deref(), Some(ta.as_str()));
        // 細圖唔砌縮圖，用返原圖。
        let small = dir.join("small.png");
        std::fs::write(&small, encode_png(image::RgbImage::from_pixel(100, 100, image::Rgb([10, 20, 30])))).unwrap();
        assert!(cover_thumb_for_file(&small).is_none());
        let _ = std::fs::remove_file(&ta);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_cover_cache_deletes_unreferenced_then_orig_then_thumb() {
        let dir = std::env::temp_dir().join("mp-test-cover-prune");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old-format.jpg"), vec![0u8; 100]).unwrap();
        std::fs::write(dir.join("c0123456789abcdef-orig.png"), vec![0u8; 100]).unwrap();
        let thumb = dir.join("c0123456789abcdef-t512opng.jpg");
        std::fs::write(&thumb, vec![0u8; 100]).unwrap();
        let referenced: std::collections::HashSet<String> =
            [thumb.to_string_lossy().to_string()].into_iter().collect();
        // cap 150：先刪無引用舊檔，再刪原圖，縮圖保留。
        let freed = prune_cover_cache_in(&dir, &referenced, 150);
        assert_eq!(freed, 200);
        assert!(thumb.is_file());
        assert!(!dir.join("c0123456789abcdef-orig.png").is_file());
        assert!(!dir.join("old-format.jpg").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn encode_png(img: image::RgbImage) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut buf, image::ImageFormat::Png)
            .unwrap();
        buf.into_inner()
    }

    #[test]
    fn green_block_pixels_are_suspicious_but_real_cover_is_not() {
        // 上下兩塊綠（解碼失敗縮圖嘅樣）要捉到。
        let mut img = image::RgbImage::new(256, 256);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let _ = x;
            *px = if y < 128 { image::Rgb([0, 110, 0]) } else { image::Rgb([90, 255, 90]) };
        }
        assert!(cover_pixels_suspicious(&encode_png(img)));
        // 綠色主題但有層次/文字嘅真封面唔可以誤殺。
        let mut img = image::RgbImage::new(256, 256);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([
                (x % 200) as u8,
                (120 + (y % 120)) as u8,
                ((x + y) % 180) as u8,
            ]);
        }
        assert!(!cover_pixels_suspicious(&encode_png(img)));
        // 實機樣：綠約六成 + 黑白形狀 + 多種綠色階（顏色 >10）
        // 都要捉到。
        let mut img = image::RgbImage::new(256, 256);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = if y < 150 {
                image::Rgb([((x / 32) * 8) as u8, (140 + (x / 16) * 6) as u8, ((y / 32) * 8) as u8])
            } else if x < 128 {
                image::Rgb([10, 30, 10])
            } else {
                image::Rgb([230, 230, 230])
            };
        }
        assert!(cover_pixels_suspicious(&encode_png(img)));
    }

    #[test]
    fn jpeg_component_count_reads_sof() {
        // 砌最小 JPEG 頭：SOI + APP0 + SOF0（4 成分 = CMYK）。
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        jpg.extend_from_slice(&[0u8; 14]);
        jpg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x14, 0x08, 0x02, 0x00, 0x02, 0x00, 0x04]);
        jpg.extend_from_slice(&[0u8; 12]);
        assert_eq!(jpeg_component_count(&jpg), Some(4));
        let mut jpg3 = jpg.clone();
        let n = jpg3.len();
        jpg3[n - 13] = 3;
        assert_eq!(jpeg_component_count(&jpg3), Some(3));
        assert_eq!(jpeg_component_count(b"not a jpeg"), None);
    }

    #[test]
    fn broken_cached_thumb_is_regenerated_not_reused() {
        // 正常封面砌縮圖後，人手將快取縮圖換成綠塊爛圖，
        // 再寫一次應該重新砌，唔可以攞返爛圖（清空重加場景）。
        let mut img = image::RgbImage::new(1024, 1024);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8]);
        }
        let png = encode_png(img);
        let a = write_embedded_cover(Path::new("D:\\Music\\B\\1.flac"), &png, "image/png").unwrap();
        let mut green = image::RgbImage::new(512, 512);
        for (_, y, px) in green.enumerate_pixels_mut() {
            *px = if y < 256 { image::Rgb([0, 110, 0]) } else { image::Rgb([90, 255, 90]) };
        }
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(green)
            .write_to(&mut buf, image::ImageFormat::Jpeg)
            .unwrap();
        std::fs::write(&a, buf.into_inner()).unwrap();
        assert!(cover_file_pixels_suspicious(Path::new(&a)));
        let b = write_embedded_cover(Path::new("D:\\Music\\B\\1.flac"), &png, "image/png").unwrap();
        assert_eq!(a, b);
        assert!(!cover_file_pixels_suspicious(Path::new(&b)), "爛縮圖應該俾重新砌嘅正常縮圖取代");
        let orig = b.replace("-t512v2opng.jpg", "-orig.png");
        let _ = std::fs::remove_file(&b);
        let _ = std::fs::remove_file(&orig);
    }

    #[test]
    fn old_thumb_path_detection_and_orig_derivation() {
        let old = Path::new("C:\\thumbs\\c0123456789abcdef-t512ojpg.jpg");
        assert!(is_old_cover_thumb_path(old));
        assert_eq!(
            orig_path_for_thumb(old).unwrap().file_name().unwrap().to_string_lossy(),
            "c0123456789abcdef-orig.jpg"
        );
        let new = Path::new("C:\\thumbs\\c0123456789abcdef-t512v2opng.jpg");
        assert!(!is_old_cover_thumb_path(new));
        assert_eq!(
            orig_path_for_thumb(new).unwrap().file_name().unwrap().to_string_lossy(),
            "c0123456789abcdef-orig.png"
        );
    }

    #[test]
    fn embedded_cover_path_is_deterministic_for_a_song() {
        // 注意：store 的測試會在同一進程改 APPDATA，所以這裡只比較檔名
        // （雜湊部分），不比較完整目錄，避免測試互相干擾。
        let p = Path::new("D:\\Music\\AlbumA\\song.flac");
        let fake: &[u8] = b"\xff\xd8\xff\xe0fake-jpeg-data-0123456789";
        let a = write_embedded_cover(p, fake, "image/jpeg");
        let b = write_embedded_cover(p, fake, "image/jpeg");
        let name = |s: &Option<String>| {
            s.as_ref().map(|v| Path::new(v).file_name().unwrap().to_string_lossy().to_string())
        };
        assert_eq!(name(&a), name(&b));
        assert!(name(&a).unwrap().ends_with(".jpg"));
        if let Some(f) = a { let _ = std::fs::remove_file(f); }
    }
}
