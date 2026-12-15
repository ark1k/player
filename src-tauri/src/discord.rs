//! Discord Rich Presence：原生 Rust 用戶端，直接連本機 Discord 桌面版。
//!
//!
//! 舊版用 TCP 連 127.0.0.1:6463–6472。嗰個埠係 Discord 嘅 WebSocket RPC
//! 伺服器（已棄用），要先做 HTTP Upgrade 握手，仲要驗證 Origin 標頭——
//! 直接將原生 IPC 訊框（8 字節標頭 + JSON）寫入 TCP，Discord 根本唔會
//! 回應；舊版仲要「讀 READY 失敗亦不視為致命」，結果假裝已連接。
//! 原生程式正確嘅做法係 Discord IPC 命名管道：Windows
//! `\\?\pipe\discord-ipc-0` … `discord-ipc-9`，同一套 8 字節標頭 +
//! JSON 訊框（opcode 0 握手、opcode 1 送訊息），唔經 HTTP。
//! Windows 版而家用命名管道；非 Windows（只係開發用）保留 TCP 後備。
//!
//!
//! 冇有效嘅 Client ID，Discord 一定唔會認得呢個程式。用戶要去
//! discord.com/developers/applications 建立一個 Application，
//! 將佢嘅 Application ID 填入「設定 → Discord → Client ID」。
//! 另外 Discord「設定 → 活動隱私 → 以狀態訊息顯示目前活動」要開住。
//!
//!
//! v1.0.26 修 READY「超時」os error 232：PIPE_NOWAIT 冇資料時
//! ReadFile 回 ERROR_NO_DATA (232)，std 唔會將佢映射做 WouldBlock
//! （舊註解寫錯），read_frame_timeout 一讀就當致命錯誤即刻失敗，
//! Discord 其實未回 READY 之前就斷咗。而家 232 明確映射做
//! WouldBlock 輪詢等 READY；逐條 discord-ipc-0…9 試握手（第一條
//! 開到但唔回應 / 回 ERROR 就試下一條），ERROR / CLOSE 訊框嘅
//! code / message 寫入診斷；SET_ACTIVITY 前 drain 之前嘅回應，
//! 唔俾管道緩衝塞滿。
//!
//! 舊版送 `assets.large_image: "cover" / "app-icon"`——呢啲圖片 key
//! 從來冇上載去任何 Discord Application，無效嘅 key 可以令 Discord
//! 成個 presence 丟棄。而家唔送 assets，只送 details / state /
//! timestamps / type，保證 payload 一定有效。

use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::{self, Read, Write};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum DiscordStatus {
    Connected,
    DiscordNotRunning,
    NoClientId,
    Error(String),
}

/// IPC 串流：命名管道（Windows）或 TCP（非 Windows 後備）。
/// 用 trait object 包住，令 connect / set_activity 唔使分平台寫兩次。
trait IpcStream: Read + Write + Send {}
impl<T: Read + Write + Send> IpcStream for T {}

pub struct DiscordClient {
    stream: Mutex<Option<Box<dyn IpcStream>>>,
    client_id: Mutex<String>,
    last_sent_at: Mutex<u64>,
    last_activity_key: Mutex<String>,
    /// 最後一次連接 / 送出嘅狀態，畀 Settings → 說明顯示。
    last_status: Mutex<DiscordStatus>,
    /// 同上嘅人話原因，例如「Discord 未開啟」。
    last_detail: Mutex<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Activity {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub position_secs: Option<f64>,
    pub paused: bool,
    /// 設定：暫停時是否繼續顯示。
    pub show_when_paused: bool,
    /// 設定：隱藏詳細資訊（只顯示歌名，不顯示歌手/專輯）。
    pub hide_details: bool,
    pub status_text: Option<String>,
    pub app_name: Option<String>,
    pub line1: Option<String>,
    pub line2: Option<String>,
    pub line3: Option<String>,
    pub show_album_cover: bool,
    pub show_time: bool,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn write_frame(
    stream: &mut dyn IpcStream,
    opcode: u32,
    payload: &serde_json::Value,
) -> io::Result<()> {
    let data = serde_json::to_vec(payload).unwrap_or_default();
    // 標頭 + payload 一次寫入：分開寫喺 message-mode 管道會變兩個
    // message，Discord 讀到半個訊框就可能斷線。
    let mut frame = Vec::with_capacity(8 + data.len());
    frame.extend_from_slice(&opcode.to_le_bytes());
    frame.extend_from_slice(&(data.len() as u32).to_le_bytes());
    frame.extend_from_slice(&data);
    stream.write_all(&frame)?;
    stream.flush()
}

/// 讀一個完整訊框，限時內等（命名管道用非阻塞輪詢，避免卡死指令執行緒）。
fn read_frame_timeout(
    stream: &mut dyn IpcStream,
    budget: Duration,
) -> io::Result<(u32, serde_json::Value)> {
    let start = std::time::Instant::now();
    let mut header = [0u8; 8];
    let mut got = 0usize;
    while got < 8 {
        match stream.read(&mut header[got..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "discord pipe closed",
                ))
            }
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if start.elapsed() > budget {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "waiting for READY timed out",
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e),
        }
    }
    let opcode = u32::from_le_bytes(header[0..4].try_into().unwrap());
    let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if len > 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "discord frame too large",
        ));
    }
    let mut buf = vec![0u8; len];
    let mut got = 0usize;
    while got < len {
        match stream.read(&mut buf[got..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "discord pipe closed",
                ))
            }
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if start.elapsed() > budget {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "waiting for READY timed out",
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e),
        }
    }
    Ok((opcode, serde_json::from_slice(&buf).unwrap_or(json!({}))))
}

/// Drain 之前 SET_ACTIVITY 嘅回應（Discord 每個指令都 echo 一個
/// 回應訊框，唔讀走管道緩衝遲早塞滿、之後寫入失敗）。串流係
/// 非阻塞嘅，讀到 WouldBlock 為止；回傳 false 表示管道已斷。
fn drain_responses(stream: &mut dyn IpcStream) -> bool {
    let mut buf = [0u8; 8192];
    for _ in 0..64 {
        match stream.read(&mut buf) {
            Ok(0) => return false,
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return true,
            Err(_) => return false,
        }
    }
    true
}

#[cfg(windows)]
mod pipe {
    //! Windows 命名管道串流：用 kernel32 CreateFileW / ReadFile /
    //! WriteFile / CloseHandle 直接宣告（edition 2021，唔使加新 crate）。
    //! 開啟後即設為 PIPE_NOWAIT，令 read_frame_timeout 可以輪詢等 READY，
    //! 唔會喺 Discord 冇回應嗰陣卡死成個 Tauri 指令。
    use std::ffi::OsStr;
    use std::io::{self, Read, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::ptr::null_mut;

    // 注意：唔可以直接存 raw HANDLE（*mut c_void）——佢唔係 Send，
    // 包住佢嘅 PipeStream 就唔可以做 Box<dyn IpcStream>（IpcStream
    // 要求 Send），Windows build 會 E0277。OwnedHandle 本身係 Send，
    // 仲會喺 drop 嗰陣自動 CloseHandle，唔使自己寫 Drop。
    const INVALID_HANDLE: RawHandle = -1isize as RawHandle;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const PIPE_NOWAIT: u32 = 0x0000_0001;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *mut std::ffi::c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: RawHandle,
        ) -> RawHandle;
        fn ReadFile(
            h_file: RawHandle,
            lp_buffer: *mut u8,
            n_number_of_bytes_to_read: u32,
            lp_number_of_bytes_read: *mut u32,
            lp_overlapped: *mut u8,
        ) -> i32;
        fn WriteFile(
            h_file: RawHandle,
            lp_buffer: *const u8,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut u8,
        ) -> i32;
        fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: u32) -> i32;
        fn SetNamedPipeHandleState(
            h_named_pipe: RawHandle,
            lp_mode: *const u32,
            lp_max_collection_count: *const u32,
            lp_collect_data_timeout: *const u32,
        ) -> i32;
    }

    pub struct PipeStream {
        handle: OwnedHandle,
    }

    impl PipeStream {
        pub fn connect(path: &str) -> io::Result<Self> {
            let wide: Vec<u16> = OsStr::new(path)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            // ERROR_PIPE_BUSY (231)：Discord 嘅管道實例暫時全部有人用
            // （例如另一個程式啱啱連緊），等一陣再試，唔好即刻當
            // Discord 未開啟。
            let mut handle = INVALID_HANDLE;
            for attempt in 0..10 {
                handle = unsafe {
                    CreateFileW(
                        wide.as_ptr(),
                        GENERIC_READ | GENERIC_WRITE,
                        0,
                        null_mut(),
                        OPEN_EXISTING,
                        0,
                        null_mut(),
                    )
                };
                if !handle.is_null() && handle != INVALID_HANDLE {
                    break;
                }
                let err = io::Error::last_os_error();
                if err.raw_os_error() != Some(231) || attempt == 9 {
                    return Err(err);
                }
                unsafe { WaitNamedPipeW(wide.as_ptr(), 200) };
            }
            if handle.is_null() || handle == INVALID_HANDLE {
                return Err(io::Error::last_os_error());
            }
            // 先驗證有效先至轉做 OwnedHandle：from_raw_handle 之後
            // 所有權歸 OwnedHandle，drop 時自動 CloseHandle，唔可以再
            // 手動 close，否則 double-close。
            let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
            // 非阻塞讀：冇資料時 ReadFile 回 ERROR_NO_DATA (232)，
            // read() 入面明確映射做 WouldBlock，read_frame_timeout
            // 先至可以輪詢等 READY（std 唔會自動映射 232）。
            let mode = PIPE_NOWAIT;
            let ok = unsafe {
                SetNamedPipeHandleState(handle.as_raw_handle(), &mode, null_mut(), null_mut())
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { handle })
        }
    }

    impl Read for PipeStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let mut read: u32 = 0;
            let ok = unsafe {
                ReadFile(
                    self.handle.as_raw_handle(),
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut read,
                    null_mut(),
                )
            };
            if ok == 0 {
                let err = io::Error::last_os_error();
                return Err(match err.raw_os_error() {
                    // ERROR_NO_DATA：PIPE_NOWAIT 冇資料可讀，唔係錯誤，
                    // 係「未有」——映射做 WouldBlock 等呼叫方輪詢。
                    // v1.0.26 之前冇映射，握手一讀就以 os error 232
                    // 失敗，畫面寫「等 READY 超時」其實係即刻斷。
                    Some(232) => io::Error::new(io::ErrorKind::WouldBlock, err),
                    // ERROR_BROKEN_PIPE / ERROR_PIPE_NOT_CONNECTED：
                    // Discord 已關閉管道，當 EOF 處理。
                    Some(109) | Some(233) => {
                        io::Error::new(io::ErrorKind::UnexpectedEof, err)
                    }
                    _ => err,
                });
            }
            Ok(read as usize)
        }
    }

    impl Write for PipeStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let mut written: u32 = 0;
            let ok = unsafe {
                WriteFile(
                    self.handle.as_raw_handle(),
                    buf.as_ptr(),
                    buf.len() as u32,
                    &mut written,
                    null_mut(),
                )
            };
            if ok == 0 {
                let err = io::Error::last_os_error();
                return Err(match err.raw_os_error() {
                    Some(232) => io::Error::new(io::ErrorKind::WouldBlock, err),
                    Some(109) | Some(233) => {
                        io::Error::new(io::ErrorKind::UnexpectedEof, err)
                    }
                    _ => err,
                });
            }
            Ok(written as usize)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    // 唔使自己寫 Drop：OwnedHandle drop 時自動 CloseHandle。
}

/// 開第 index 條 IPC 串流：Windows 試 discord-ipc-0…9 命名管道；
/// 非 Windows 試 127.0.0.1:6463–6472 TCP（只係開發後備）。
/// 逐條試而唔係開到第一條就算：第一條可能係另一個 Discord
/// 版本（PTB / Canary）或者殘留管道，開得到但握手唔回應，
/// 要試埋下一條先算搵唔到。
fn open_candidate(index: u8) -> Option<Box<dyn IpcStream>> {
    #[cfg(windows)]
    {
        let path = format!(r"\\?\pipe\discord-ipc-{}", index);
        pipe::PipeStream::connect(&path)
            .ok()
            .map(|s| Box::new(s) as Box<dyn IpcStream>)
    }
    #[cfg(not(windows))]
    {
        use std::net::TcpStream;
        let port = 6463u16 + index as u16;
        TcpStream::connect(("127.0.0.1", port)).ok().and_then(|s| {
            // 非阻塞，令 read_frame_timeout / drain_responses 同
            // Windows 管道一樣用 WouldBlock 輪詢。
            s.set_nonblocking(true).ok()?;
            Some(Box::new(s) as Box<dyn IpcStream>)
        })
    }
}

fn candidate_label(index: u8) -> String {
    #[cfg(windows)]
    {
        format!("discord-ipc-{}", index)
    }
    #[cfg(not(windows))]
    {
        format!("127.0.0.1:{}", 6463u16 + index as u16)
    }
}

impl DiscordClient {
    pub fn new() -> Self {
        Self {
            stream: Mutex::new(None),
            client_id: Mutex::new(String::new()),
            last_sent_at: Mutex::new(0),
            last_activity_key: Mutex::new(String::new()),
            last_status: Mutex::new(DiscordStatus::DiscordNotRunning),
            last_detail: Mutex::new("未連接".to_string()),
        }
    }

    pub fn set_client_id(&self, id: &str) {
        if let Ok(mut c) = self.client_id.lock() {
            let trimmed: String = id.chars().filter(|c| !c.is_whitespace()).collect();
            if *c != trimmed {
                // Client ID 變咗：舊連線屬於舊應用，要斷開重連。
                *c = trimmed;
                if let Ok(mut s) = self.stream.lock() {
                    *s = None;
                }
            }
        }
    }

    fn note(&self, status: DiscordStatus, detail: &str) {
        if let Ok(mut s) = self.last_status.lock() {
            *s = status;
        }
        if let Ok(mut d) = self.last_detail.lock() {
            *d = detail.to_string();
        }
    }

    /// 診斷用：最後一次狀態 + 人話原因。
    pub fn status_detail(&self) -> (DiscordStatus, String) {
        let s = self
            .last_status
            .lock()
            .map(|s| s.clone())
            .unwrap_or(DiscordStatus::DiscordNotRunning);
        let d = self
            .last_detail
            .lock()
            .map(|d| d.clone())
            .unwrap_or_default();
        (s, d)
    }

    /// 嘗試連接本機 Discord。一定要收到 READY 訊框先算連接成功——
    /// 讀唔到 / 超時 / 唔係 READY 一律當失敗，絕不假裝已連接。
    /// Discord 未開啟時回傳 DiscordNotRunning；Client ID 未填回傳 NoClientId。
    /// 逐條管道試握手：第一條開到但唔回 READY（殘留 / 另一版本
    /// Discord）就試下一條，全部失敗先報最後一條嘅原因入診斷。
    pub fn connect(&self) -> DiscordStatus {
        let client_id = self.client_id.lock().map(|c| c.clone()).unwrap_or_default();
        if client_id.is_empty() {
            let st = DiscordStatus::NoClientId;
            self.note(st.clone(), "未填寫 Client ID：去 discord.com/developers 建立 Application，填入「設定 → Discord」");
            return st;
        }
        if !(17..=20).contains(&client_id.len())
            || !client_id.chars().all(|c| c.is_ascii_digit())
        {
            let st = DiscordStatus::Error("Client ID 格式唔啱".into());
            self.note(
                st.clone(),
                "Client ID 應該係 17–20 位數字（Application ID），唔好填 Client Secret 或 Bot Token",
            );
            return st;
        }
        if self.is_connected() {
            let st = DiscordStatus::Connected;
            self.note(st.clone(), "已連接 Discord");
            return st;
        }
        let mut opened_any = false;
        let mut last_error = String::new();
        for index in 0..10u8 {
            let mut stream = match open_candidate(index) {
                Some(s) => s,
                None => continue,
            };
            opened_any = true;
            let label = candidate_label(index);
            let hs = json!({ "v": 1, "client_id": client_id });
            if let Err(e) = write_frame(stream.as_mut(), 0, &hs) {
                last_error = format!("{} 握手寫入失敗：{}", label, e);
                continue;
            }
            // 等 READY（最多 3 秒）。PIPE_NOWAIT 冇資料回 232，
            // 已映射做 WouldBlock 輪詢，唔會再即刻失敗扮超時。
            match read_frame_timeout(stream.as_mut(), Duration::from_secs(3)) {
                Ok((opcode, v)) => {
                    let evt = v.get("evt").and_then(|e| e.as_str()).unwrap_or("");
                    if opcode == 1 && evt == "READY" {
                        if let Ok(mut guard) = self.stream.lock() {
                            *guard = Some(stream);
                        }
                        let st = DiscordStatus::Connected;
                        self.note(st.clone(), &format!("已連接 Discord（{}）", label));
                        return st;
                    }
                    // ERROR / CLOSE 訊框帶 code / message，寫入診斷
                    // 分辨 Client ID 無效定其他原因，唔好淨係話唔係 READY。
                    let code = v
                        .get("data")
                        .and_then(|d| d.get("code"))
                        .map(|c| c.to_string())
                        .unwrap_or_default();
                    let message = v
                        .get("data")
                        .and_then(|d| d.get("message"))
                        .and_then(|m| m.as_str())
                        .unwrap_or("");
                    last_error = format!(
                        "{} 回應唔係 READY（opcode {}，evt {}{}{}）",
                        label,
                        opcode,
                        if evt.is_empty() { "無" } else { evt },
                        if code.is_empty() {
                            String::new()
                        } else {
                            format!("，code {}", code)
                        },
                        if message.is_empty() {
                            String::new()
                        } else {
                            format!("：{}", message.chars().take(120).collect::<String>())
                        }
                    );
                }
                Err(e) => {
                    last_error = if e.kind() == io::ErrorKind::TimedOut {
                        format!("{} 3 秒內收唔到 READY 回應", label)
                    } else {
                        format!("{} 等 READY 失敗：{}", label, e)
                    };
                }
            }
        }
        if !opened_any {
            let st = DiscordStatus::DiscordNotRunning;
            self.note(
                st.clone(),
                "搵唔到 Discord：請先開啟 Discord 桌面版（命名管道 discord-ipc 未出現）",
            );
            return st;
        }
        let st = DiscordStatus::Error(last_error.clone());
        self.note(
            st.clone(),
            &format!(
                "已搵到 Discord 管道但握手失敗：{}。請確認 Client ID 係 Application ID、Discord 桌面版已登入",
                last_error
            ),
        );
        st
    }

    pub fn disconnect(&self) {
        if let Ok(mut s) = self.stream.lock() {
            *s = None;
        }
        self.note(DiscordStatus::DiscordNotRunning, "已中斷連接");
    }

    pub fn is_connected(&self) -> bool {
        self.stream.lock().map(|s| s.is_some()).unwrap_or(false)
    }

    /// 送出 Rich Presence。背景模式下由呼叫方節流：最多每 15 秒一次，
    /// 且只有曲目 / 播放狀態改變時才送。`force` 為 true 時（切歌 /
    /// 播放暫停）不受節流限制。
    /// 未連接時會即時重試連接（切歌 / 播放 / 暫停 / 每 15 秒都會試），
    /// 所以 Discord 後開都唔使重開播放器。
    pub fn set_activity(&self, activity: &Activity, force: bool) -> DiscordStatus {
        let key = format!(
            "{}|{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{}|{}",
            activity.title,
            activity.artist,
            activity.paused,
            activity
                .position_secs
                .filter(|p| p.is_finite())
                .map(|p| (p / 15.0) as u64)
                .unwrap_or(0),
            activity.album, activity.line1, activity.line2, activity.line3,
            activity.status_text.as_deref().unwrap_or(""),
            activity.show_time
        );
        {
            let last = self.last_sent_at.lock().map(|t| *t).unwrap_or(0);
            let last_key = self
                .last_activity_key
                .lock()
                .map(|k| k.clone())
                .unwrap_or_default();
            // 非強制更新：同一活動 15 秒內不重送。
            if !force && last_key == key && now_secs().saturating_sub(last) < 15 {
                return if self.is_connected() {
                    DiscordStatus::Connected
                } else {
                    DiscordStatus::DiscordNotRunning
                };
            }
        }
        if !self.is_connected() {
            let st = self.connect();
            if st != DiscordStatus::Connected {
                return st;
            }
        }
        let details = if activity.hide_details {
            activity.title.clone()
        } else {
            activity
                .line1
                .clone()
                .unwrap_or_else(|| activity.title.clone())
        };
        let state = if activity.hide_details {
            None
        } else {
            activity.line2.clone().or_else(|| {
                if activity.artist.is_empty() {
                    None
                } else {
                    Some(activity.artist.clone())
                }
            })
        };
        // 注意：唔送 assets。large_image key 必須係已上載去 Discord
        // Application 嘅圖片，呢個程式冇上載過任何圖片，送無效 key
        // 可以令 Discord 成個 presence 丟棄。只送 details / state /
        // timestamps / type，保證 payload 一定有效。
        let mut act = json!({
        "details": details,
        "type": 2
        });
        if let Some(state) = state {
            if !state.is_empty() {
                act["state"] = json!(state);
            }
        }
        if let Some(t) = &activity.status_text {
            if !t.is_empty() {
                // 自訂狀態文本：放喺 details 前面（Discord 冇專屬欄位）。
                let d = act["details"].as_str().unwrap_or("").to_string();
                act["details"] = json!(if d.is_empty() {
                    t.clone()
                } else {
                    format!("{} — {}", t, d)
                });
            }
        }
        if let Some(l3) = &activity.line3 {
            if !l3.is_empty() && !activity.hide_details {
                // 第三行：Discord activity 只有 details + state 兩行，
                // 併入 state（用「 · 」分隔），唔會丟失。
                let s = act["state"].as_str().unwrap_or("").to_string();
                act["state"] = json!(if s.is_empty() {
                    l3.clone()
                } else {
                    format!("{} · {}", s, l3)
                });
            }
        }
        if activity.show_time {
            if let (Some(dur), Some(pos)) = (activity.duration_secs, activity.position_secs) {
                if !activity.paused {
                    let now = now_secs();
                    let pos = if pos.is_finite() { pos.clamp(0.0, 86400.0) } else { 0.0 };
                    let dur = if dur.is_finite() { dur.clamp(0.0, 86400.0) } else { 0.0 };
                    let pos = if dur > 0.0 { pos.min(dur) } else { pos };
                    let start = now.saturating_sub(pos as u64);
                    act["timestamps"] = json!({
                    "start": start,
                    "end": start.saturating_add(dur as u64),
                    });
                }
            }
        }
        if activity.paused && !activity.show_when_paused {
            // 設定為暫停時不顯示：清除活動。
            return self.clear_activity();
        }
        // Discord details/state 上限 128 字元，超長成個 presence 會俾丟棄。
        for field in ["details", "state"] {
            if let Some(v) = act[field].as_str() {
                if v.chars().count() > 128 {
                    act[field] = json!(v.chars().take(127).collect::<String>() + "…");
                }
            }
        }
        let payload = json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": std::process::id(), "activity": act},
        "nonce": format!("mp-{}-{}", std::process::id(), now_secs()),
        });
        let mut guard = match self.stream.lock() {
            Ok(g) => g,
            Err(_) => return DiscordStatus::Error("discord lock poisoned".into()),
        };
        if let Some(stream) = guard.as_mut() {
            // 先 drain 之前 SET_ACTIVITY 嘅回應，唔俾管道緩衝塞滿；
            // 管道已斷就清走連線，畀下一次更新重新連接。
            if !drain_responses(stream.as_mut()) {
                *guard = None;
                drop(guard);
                let st = self.connect();
                if st != DiscordStatus::Connected {
                    return st;
                }
                return self.set_activity(activity, true);
            }
            match write_frame(stream.as_mut(), 1, &payload) {
                Ok(()) => {
                    if let Ok(mut t) = self.last_sent_at.lock() {
                        *t = now_secs();
                    }
                    if let Ok(mut k) = self.last_activity_key.lock() {
                        *k = key;
                    }
                    let st = DiscordStatus::Connected;
                    self.note(st.clone(), "已連接 Discord，正在顯示目前歌曲");
                    st
                }
                Err(e) => {
                    *guard = None;
                    let st = DiscordStatus::Error(format!("傳送失敗：{}", e));
                    drop(guard);
                    self.note(
                        st.clone(),
                        "傳送 presence 失敗（Discord 可能已關閉），下次播放時會再試",
                    );
                    st
                }
            }
        } else {
            DiscordStatus::DiscordNotRunning
        }
    }

    pub fn clear_activity(&self) -> DiscordStatus {
        if let Ok(mut k) = self.last_activity_key.lock() { k.clear(); }
        if let Ok(mut t) = self.last_sent_at.lock() { *t = 0; }
        let payload = json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": std::process::id(), "activity": null},
        "nonce": format!("mp-clear-{}-{}", std::process::id(), now_secs()),
        });
        let mut guard = match self.stream.lock() {
            Ok(g) => g,
            Err(_) => return DiscordStatus::Error("discord lock poisoned".into()),
        };
        if let Some(stream) = guard.as_mut() {
            if !drain_responses(stream.as_mut()) {
                *guard = None;
                drop(guard);
                self.note(DiscordStatus::DiscordNotRunning, "Discord 管道已斷開");
                return DiscordStatus::DiscordNotRunning;
            }
            match write_frame(stream.as_mut(), 1, &payload) {
                Ok(()) => {
                    let st = DiscordStatus::Connected;
                    drop(guard);
                    self.note(st.clone(), "已連接 Discord（活動已清除）");
                    st
                }
                Err(e) => {
                    *guard = None;
                    let st = DiscordStatus::Error(format!("清除失敗：{}", e));
                    drop(guard);
                    self.note(st.clone(), "清除 presence 失敗（Discord 可能已關閉）");
                    st
                }
            }
        } else {
            DiscordStatus::DiscordNotRunning
        }
    }
}
