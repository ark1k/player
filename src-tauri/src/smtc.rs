//! Windows SMTC（System Media Transport Controls）原生整合（v1.0.21）。
//!
//! 舊版用 tauri-plugin-global-shortcut 全域註冊媒體鍵：程式一開就
//! 搶住成部機嘅媒體鍵，其他程式撳都俾佢截走。改用 Windows
//! SMTC 之後，媒體鍵由系統按「目前播放工作階段」分派——邊個
//! 程式播緊就派俾邊個，唔再搶鍵；鎖屏 / 音量彈窗亦會顯示
//! 歌名、歌手、專輯、封面同進度。
//!
//! 桌面程式唔係 UWP，攞唔到 GetForCurrentView，要經
//! ISystemMediaTransportControlsInterop::GetForWindow(hwnd)。
//! 前端經 update_smtc_cmd 同步 metadata / 播放狀態 / timeline；
//! 系統按鈕事件經 "media-key" 事件返前端（同舊路徑同一入口，
//! 前端去重照舊），seek 要求經 "smtc-seek" 事件（秒）。
//!
//! 非 Windows：所有函數回傳診斷字串話唔支援，唔會 crash。
//! Linux VM 編譯唔到 cfg(windows) 部分，要 Windows build 先證明到。

use serde::Deserialize;
use std::sync::Mutex;
use tauri::AppHandle;

/// 前端同步過嚟嘅播放狀態（update_smtc_cmd 參數）。
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Deserialize)]
pub struct SmtcUpdate {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// 封面檔案路徑（內嵌縮圖 / 指定封面）；冇就 None。
    pub cover_path: Option<String>,
    pub playing: bool,
    /// 有冇揀咗歌（冇歌就停用 SMTC，唔好霸住工作階段）。
    pub has_track: bool,
    pub position_secs: f64,
    pub duration_secs: f64,
}

/// SMTC 診斷：初始化結果 + 最後收到嘅系統按鈕。
#[derive(Debug, Clone, Default)]
pub struct SmtcDiag {
    pub status: String,
    pub last_button: Option<(String, u64)>,
}

pub struct SmtcState {
    pub diag: Mutex<SmtcDiag>,
    #[cfg(windows)]
    controls: Mutex<Option<windows::Media::SystemMediaTransportControls>>,
}

impl SmtcState {
    pub fn new() -> Self {
        Self {
            diag: Mutex::new(SmtcDiag {
                status: "尚未初始化".to_string(),
                last_button: None,
            }),
            #[cfg(windows)]
            controls: Mutex::new(None),
        }
    }

    fn set_status(&self, status: String) {
        if let Ok(mut g) = self.diag.lock() {
            g.status = status;
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn record_button(&self, action: &str) {
        if let Ok(mut g) = self.diag.lock() {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            g.last_button = Some((action.to_string(), secs));
        }
    }
}

/// 初始化 SMTC（setup 時以主視窗 hwnd 呼叫一次）。
/// 失敗只寫診斷，唔阻程式啟動；前端 mediaSession 亦已停用，
/// 失敗即媒體鍵冇反應，診斷行會講明原因俾用戶截圖。
pub fn init(app: &AppHandle, state: &SmtcState, hwnd: isize) {
    #[cfg(windows)]
    {
        match win::init(app, state, hwnd) {
            Ok(()) => state.set_status(
                "SMTC 已啟用：媒體鍵由 Windows 按目前播放工作階段分派，唔再全域搶鍵。".to_string(),
            ),
            Err(e) => state.set_status(format!("SMTC 初始化失敗：{e}")),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (app, hwnd);
        state.set_status("非 Windows 平台，SMTC 不適用。".to_string());
    }
}

/// 前端同步 metadata / 狀態 / timeline。回傳診斷字串。
pub fn update(state: &SmtcState, u: &SmtcUpdate) -> String {
    #[cfg(windows)]
    {
        match win::update(state, u) {
            Ok(()) => {
                // 診斷寫明最近送出嘅工作階段內容同身份，俾用戶
                // 截圖核對外部程式（例如 Discord Music Presence）
                // 係咪應該偵測到；佢哋只支援白名單播放器，未支援
                // 嘅要經 Help → Submit detected media players 申請。
                let msg = if u.has_track {
                    format!(
                        "SMTC 工作階段已送出：{}（{}），身份 com.musicplayer.app。",
                        if u.title.is_empty() { "（無標題）" } else { u.title.as_str() },
                        if u.playing { "播放中" } else { "已暫停" }
                    )
                } else {
                    "SMTC 工作階段已停用（未揀歌）。".to_string()
                };
                state.set_status(msg.clone());
                msg
            }
            Err(e) => {
                let msg = format!("SMTC 更新失敗：{e}");
                state.set_status(msg.clone());
                msg
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = u;
        state
            .diag
            .lock()
            .map(|g| g.status.clone())
            .unwrap_or_default()
    }
}

#[cfg(windows)]
mod win {
    use super::{SmtcState, SmtcUpdate};
    use tauri::{AppHandle, Emitter, Manager};
    use windows::core::HSTRING;
    use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
    use windows::Media::{
        MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
        SystemMediaTransportControls, SystemMediaTransportControlsButton,
        SystemMediaTransportControlsButtonPressedEventArgs,
        SystemMediaTransportControlsTimelineProperties,
    };
    use windows::Storage::Streams::RandomAccessStreamReference;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;

    fn secs_to_timespan(secs: f64) -> TimeSpan {
        let v = if secs.is_finite() && secs > 0.0 {
            secs
        } else {
            0.0
        };
        TimeSpan {
            Duration: (v * 10_000_000.0) as i64,
        }
    }

    /// 本地路徑 → file:/// URI（逐 byte percent-encode 非 ASCII 同
    /// 保留字元，中文路徑先入到 Uri::CreateUri）。
    fn file_uri(path: &str) -> String {
        let normalized = path.replace('\\', "/");
        let mut out = String::from("file:///");
        for b in normalized.bytes() {
            let c = b as char;
            if c.is_ascii_alphanumeric() || "/:._-~!$&'()*+,;=@".contains(c) {
                out.push(c);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out
    }

    pub fn init(app: &AppHandle, state: &SmtcState, hwnd: isize) -> Result<(), String> {
        let interop: ISystemMediaTransportControlsInterop =
            windows::core::factory::<SystemMediaTransportControls, _>()
                .map_err(|e| format!("攞唔到 SMTC interop factory：{e}"))?;
        let controls: SystemMediaTransportControls =
            unsafe { interop.GetForWindow(HWND(hwnd as *mut core::ffi::c_void)) }
                .map_err(|e| format!("GetForWindow 失敗：{e}"))?;

        // 未有歌之前唔啟用工作階段：外部 SMTC 讀取程式（例如
        // Discord Music Presence）靠 SessionsChanged / 列舉工作
        // 階段偵測播放器，開機就掛一個 Stopped 空工作階段冇
        // metadata，部分讀取程式會當佢唔存在或者快取咗唔再睇。
        // 第一次有歌 update 先啟用，工作階段嗰陣先出現。
        controls.SetIsEnabled(false).map_err(|e| e.to_string())?;
        controls.SetIsPlayEnabled(true).map_err(|e| e.to_string())?;
        controls
            .SetIsPauseEnabled(true)
            .map_err(|e| e.to_string())?;
        controls.SetIsNextEnabled(true).map_err(|e| e.to_string())?;
        controls
            .SetIsPreviousEnabled(true)
            .map_err(|e| e.to_string())?;
        controls.SetIsStopEnabled(true).map_err(|e| e.to_string())?;
        controls
            .SetPlaybackStatus(MediaPlaybackStatus::Stopped)
            .map_err(|e| e.to_string())?;

        // 系統按鈕 → 前端 media-key 事件（同舊全域鍵同一入口，
        // 前端 handleMediaKey 去重照舊；迷你視窗會再轉發）。
        let app2 = app.clone();
        controls
            .ButtonPressed(&TypedEventHandler::<
                SystemMediaTransportControls,
                SystemMediaTransportControlsButtonPressedEventArgs,
            >::new(move |_, args| {
                if let Some(args) = args.as_ref() {
                    if let Ok(button) = args.Button() {
                        let action = match button {
                            SystemMediaTransportControlsButton::Play => Some("play"),
                            SystemMediaTransportControlsButton::Pause => Some("pause"),
                            SystemMediaTransportControlsButton::Next => Some("next"),
                            SystemMediaTransportControlsButton::Previous => Some("previous"),
                            SystemMediaTransportControlsButton::Stop => Some("stop"),
                            _ => None,
                        };
                        if let Some(action) = action {
                            if let Some(st) = app2.try_state::<crate::AppState>() {
                                st.smtc.record_button(action);
                            }
                            let _ = app2.emit("media-key", action);
                        }
                    }
                }
                Ok(())
            }))
            .map_err(|e| format!("註冊 ButtonPressed 失敗：{e}"))?;

        // 鎖屏 / 系統彈窗拖進度 → 前端 seek。
        let app3 = app.clone();
        let _ = controls.PlaybackPositionChangeRequested(&TypedEventHandler::<
            SystemMediaTransportControls,
            PlaybackPositionChangeRequestedEventArgs,
        >::new(move |_, args| {
            if let Some(args) = args.as_ref() {
                if let Ok(pos) = args.RequestedPlaybackPosition() {
                    let secs = pos.Duration as f64 / 10_000_000.0;
                    if secs.is_finite() && secs >= 0.0 {
                        let _ = app3.emit("smtc-seek", secs);
                    }
                }
            }
            Ok(())
        }));

        if let Ok(mut g) = state.controls.lock() {
            *g = Some(controls);
        }
        Ok(())
    }

    pub fn update(state: &SmtcState, u: &SmtcUpdate) -> Result<(), String> {
        let guard = state.controls.lock().map_err(|e| e.to_string())?;
        let controls = match guard.as_ref() {
            Some(c) => c,
            None => return Err("SMTC 未初始化成功".to_string()),
        };

        if !u.has_track {
            // 冇歌：停用工作階段，媒體鍵派返俾其他程式。
            let _ = controls.SetIsEnabled(false);
            let _ = controls.SetPlaybackStatus(MediaPlaybackStatus::Stopped);
            return Ok(());
        }
        // 先寫 metadata / timeline，最後先啟用 + 設播放狀態：
        // 外部讀取程式收到工作階段出現 / 狀態改變嗰陣即刻讀
        // metadata，順序調轉會讀到上一首或者空標題而跳過。
        let updater = controls.DisplayUpdater().map_err(|e| e.to_string())?;
        updater
            .SetType(MediaPlaybackType::Music)
            .map_err(|e| e.to_string())?;
        let music = updater.MusicProperties().map_err(|e| e.to_string())?;
        music
            .SetTitle(&HSTRING::from(u.title.as_str()))
            .map_err(|e| e.to_string())?;
        music
            .SetArtist(&HSTRING::from(u.artist.as_str()))
            .map_err(|e| e.to_string())?;
        music
            .SetAlbumTitle(&HSTRING::from(u.album.as_str()))
            .map_err(|e| e.to_string())?;
        // AlbumArtist 同 Artist 一齊填：部分外部讀取程式用
        // AlbumArtist 做歌手欄，留空會顯示空白甚至跳過成首。
        let _ = music.SetAlbumArtist(&HSTRING::from(u.artist.as_str()));

        // 封面：有路徑先 set；失敗唔好成個 update 死，淨係冇圖。
        match u.cover_path.as_deref().filter(|p| !p.is_empty()) {
            Some(path) if std::path::Path::new(path).is_file() => {
                if let Ok(uri) = Uri::CreateUri(&HSTRING::from(file_uri(path).as_str())) {
                    if let Ok(stream) = RandomAccessStreamReference::CreateFromUri(&uri) {
                        let _ = updater.SetThumbnail(&stream);
                    }
                }
            }
            // 路徑唔存在就清走縮圖，唔好留一個開唔到嘅 stream
            // 俾外部讀取程式讀 metadata 嗰陣出錯。
            _ => {
                let _ = updater.SetThumbnail(None::<&RandomAccessStreamReference>);
            }
        }
        updater.Update().map_err(|e| e.to_string())?;

        // Timeline：start/end/position 三樣齊先顯示進度。
        if u.duration_secs.is_finite() && u.duration_secs > 0.0 {
            let props =
                SystemMediaTransportControlsTimelineProperties::new().map_err(|e| e.to_string())?;
            props
                .SetStartTime(secs_to_timespan(0.0))
                .map_err(|e| e.to_string())?;
            props
                .SetEndTime(secs_to_timespan(u.duration_secs))
                .map_err(|e| e.to_string())?;
            props
                .SetMinSeekTime(secs_to_timespan(0.0))
                .map_err(|e| e.to_string())?;
            props
                .SetMaxSeekTime(secs_to_timespan(u.duration_secs))
                .map_err(|e| e.to_string())?;
            props
                .SetPosition(secs_to_timespan(u.position_secs.min(u.duration_secs)))
                .map_err(|e| e.to_string())?;
            controls
                .UpdateTimelineProperties(&props)
                .map_err(|e| e.to_string())?;
        }
        controls.SetIsEnabled(true).map_err(|e| e.to_string())?;
        controls
            .SetPlaybackStatus(if u.playing {
                MediaPlaybackStatus::Playing
            } else {
                MediaPlaybackStatus::Paused
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}
