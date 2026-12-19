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
//! 成個 presence 丟棄。而家淨係用戶喺設定填咗已上載嘅 Asset Key
//! 先送 assets；本機專輯封面冇辦法直接送俾 Discord。冇填就唔送
//! assets，卡片圖片位置會顯示 Discord Application 嘅 App Icon，
//! 未上載圖示嗰陣就係「?」預設圖——嗰個要去開發者頁面上載，
//! 程式呢邊冇得代替。
//!
//! v1.0.27 即時更新：前端切歌 / 播放 / 暫停 / seek 即刻 force 送
//! （250ms 合併），唔再靠 updateMiniPlayer（原生模式嗰度提早
//! return，舊版實際淨靠 15 秒定時器，所以暫停 / 切歌唔刷新）。
//! 送出後讀 Discord 回應訊框驗證：ERROR 就寫入診斷，帶 assets /
//! timestamps 俾拒絕嗰陣剝走再送一次，唔好成張卡停喺舊歌。
//! timestamps 淨係長度有效（>1 秒）先送，end 一定大過 start，
//! 唔再出現停喺 0:00。
//!
//! 卡片欄位跟一般「聆聽中」卡片：details = 歌名（第 1 行）、
//! state = 歌手（第 2 行）、assets.large_text = 專輯（第 3 行），
//! timestamps 顯示進度條。專輯唔再併入 state 同歌手同一行；
//! 未填 Asset Key（冇 large_image）都照送 large_text，令專輯名
//! 有機會獨立一行顯示。俾 Discord 拒絕嗰陣先逐級退：剝走圖片、
//! 再將專輯併返入 state，至少專輯名唔會消失。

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

/// 內置 Discord Application ID：用戶唔填 Client ID 嗰陣用呢個，
/// 唔喺設定介面顯示；用戶自己填咗就覆寫。Application ID 本身
/// 唔係秘密（公開喺每個用家嘅卡片度），唔好同 Client Secret 混淆。
const BUILTIN_CLIENT_ID: &str = "1581058465831325840";

pub struct DiscordClient {
    /// 串行化 connect / set / clear：Tauri async command 可以並行，
    /// 舊版兩個 connect 競態會開兩條管道、互相覆寫 stream，activity
    /// 可能送去之後被丟棄嗰條連線，暫停清除就清唔到顯示緊嗰張卡。
    operation_lock: Mutex<()>,
    stream: Mutex<Option<Box<dyn IpcStream>>>,
    client_id: Mutex<String>,
    last_sent_at: Mutex<u64>,
    last_activity_key: Mutex<String>,
    /// 最後一次連接 / 送出嘅狀態，畀 Settings → 說明顯示。
    last_status: Mutex<DiscordStatus>,
    /// 同上嘅人話原因，例如「Discord 未開啟」。
    last_detail: Mutex<String>,
    /// 封面上載診斷（圖床 / 失敗原因），同連接狀態一齊顯示。
    last_cover_detail: Mutex<String>,
    /// 前端狀態序號：async command 到達次序唔保證，舊嘅播放更新
    /// 遲過暫停清除到達嗰陣要丟棄，唔好令已清除卡片復活。
    last_seq: Mutex<u64>,
    activity_visible: Mutex<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CoverUpload {
    pub url: String,
    pub host: String,
    pub ttl_secs: u64,
    pub detail: String,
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
    /// 播放速度倍率（速度 / 移調設定）：timestamps 要按實際
    /// 行速計，唔係 1× 嗰陣進度條先唔會漂。舊前端冇呢欄。
    #[serde(default)]
    pub playback_rate: Option<f64>,
    /// 已上載去 Discord Application 嘅圖片 Asset Key（可選）。
    #[serde(default)]
    pub large_image_key: Option<String>,
    /// 已上載去臨時圖床嘅封面連結（可選）：有就用佢做卡片圖，
    /// 每首歌唔同封面；冇先至用 large_image_key / App Icon。
    #[serde(default)]
    pub large_image_url: Option<String>,
}

fn nonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("mp-{}-{}", std::process::id(), nanos)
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

/// 送一個 SET_ACTIVITY 並讀 Discord 回應驗證。
/// Ok(None) = 已送出（收到成功回應，或者 400ms 內未有回應——
/// 唔好為咗等回應卡住更新，遲到嘅回應下次 drain 會清走）；
/// Ok(Some(msg)) = Discord 回 ERROR，msg 係 code / message；
/// Err = 管道已斷。
fn send_and_verify(
    stream: &mut dyn IpcStream,
    activity: &serde_json::Value,
) -> io::Result<Option<String>> {
    let payload = json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": std::process::id(), "activity": activity },
        "nonce": nonce(),
    });
    write_frame(stream, 1, &payload)?;
    match read_frame_timeout(stream, Duration::from_millis(400)) {
        Ok((opcode, v)) => {
            let evt = v.get("evt").and_then(|e| e.as_str()).unwrap_or("");
            if opcode == 2 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "discord closed pipe",
                ));
            }
            if evt == "ERROR" {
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
                return Ok(Some(format!(
                    "Discord 拒絕 presence（code {}{}）",
                    code,
                    if message.is_empty() {
                        String::new()
                    } else {
                        format!("：{}", message.chars().take(120).collect::<String>())
                    }
                )));
            }
            Ok(None)
        }
        // 超時 / 殘留半個訊框：當已送出，唔好誤報失敗。
        Err(e)
            if e.kind() == io::ErrorKind::TimedOut
                || e.kind() == io::ErrorKind::InvalidData =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

impl DiscordClient {
    pub fn new() -> Self {
        Self {
            operation_lock: Mutex::new(()),
            stream: Mutex::new(None),
            client_id: Mutex::new(String::new()),
            last_sent_at: Mutex::new(0),
            last_activity_key: Mutex::new(String::new()),
            last_status: Mutex::new(DiscordStatus::DiscordNotRunning),
            last_detail: Mutex::new("未連接".to_string()),
            last_cover_detail: Mutex::new(String::new()),
            last_seq: Mutex::new(0),
            activity_visible: Mutex::new(false),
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

    pub fn note_cover(&self, detail: &str) {
        if let Ok(mut d) = self.last_cover_detail.lock() {
            *d = detail.to_string();
        }
    }

    fn accept_seq(&self, seq: Option<u64>) -> bool {
        let Some(seq) = seq.filter(|v| *v > 0) else {
            return true;
        };
        if let Ok(mut last) = self.last_seq.lock() {
            if seq < *last {
                return false;
            }
            *last = seq;
        }
        true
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
        let cover = self
            .last_cover_detail
            .lock()
            .map(|d| d.clone())
            .unwrap_or_default();
        if cover.is_empty() {
            (s, d)
        } else {
            (s, format!("{}；封面：{}", d, cover))
        }
    }

    /// 嘗試連接本機 Discord。一定要收到 READY 訊框先算連接成功——
    /// 讀唔到 / 超時 / 唔係 READY 一律當失敗，絕不假裝已連接。
    /// Discord 未開啟時回傳 DiscordNotRunning；Client ID 未填回傳 NoClientId。
    /// 逐條管道試握手：第一條開到但唔回 READY（殘留 / 另一版本
    /// Discord）就試下一條，全部失敗先報最後一條嘅原因入診斷。
    pub fn connect(&self) -> DiscordStatus {
        let _op = self.operation_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.connect_locked()
    }

    fn connect_locked(&self) -> DiscordStatus {
        let client_id = self.client_id.lock().map(|c| c.clone()).unwrap_or_default();
        let client_id = if client_id.trim().is_empty() {
            BUILTIN_CLIENT_ID.to_string()
        } else {
            client_id
        };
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
        self.set_activity_seq(activity, force, None)
    }

    pub fn set_activity_seq(
        &self,
        activity: &Activity,
        force: bool,
        seq: Option<u64>,
    ) -> DiscordStatus {
        let _op = self.operation_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !self.accept_seq(seq) {
            return self.status_detail().0;
        }
        self.set_activity_locked(activity, force)
    }

    fn set_activity_locked(&self, activity: &Activity, force: bool) -> DiscordStatus {
        let key = format!(
            "{}|{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{}|{}|{}|{}|{}|{:?}",
            activity.title,
            activity.artist,
            activity.paused,
            // 位置唔入 key：timestamps 會自己行，非強制定時更新
            // 唔應該每 10 秒重送同一張卡，食 Discord 更新額度，
            // 令之後嘅暫停清除俾限速丟棄。seek / 播放 / 暫停
            // 都係 force，照即刻送。
            0u64,
            activity.album, activity.line1, activity.line2, activity.line3,
            activity.status_text.as_deref().unwrap_or(""),
            activity.show_time,
            activity.show_album_cover,
            activity.hide_details,
            activity.show_when_paused,
            activity.large_image_key,
        );
        let key = format!("{}|{:?}", key, activity.app_name.as_deref().map(|v| v.trim()));
        let key = format!("{}|{:?}", key, activity.large_image_url);
        let key = format!(
            "{}|{}",
            key,
            activity
                .playback_rate
                .filter(|r| r.is_finite())
                .map(|r| (r * 100.0) as i64)
                .unwrap_or(100)
        );
        {
            let last = self.last_sent_at.lock().map(|t| *t).unwrap_or(0);
            let last_key = self
                .last_activity_key
                .lock()
                .map(|k| k.clone())
                .unwrap_or_default();
            // 非強制更新：同一活動不重送（force 事件同前端
            // 16 秒後備重送會處理俾限速丟棄嘅更新）。
            let _ = last;
            if !force && last_key == key {
                return if self.is_connected() {
                    DiscordStatus::Connected
                } else {
                    DiscordStatus::DiscordNotRunning
                };
            }
        }
        if !self.is_connected() {
            let st = self.connect_locked();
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
        // assets 見下面：淨係用戶填咗已上載嘅 Asset Key 先送。
        let mut act = json!({
        "details": details,
        "type": 2
        });
        // 應用程式名稱覆寫：activity.name 就係卡片頂行
        // 「正在聽 X」嘅 X（Discord 官方 SetName 同一欄位）。
        // 舊版前端有送 app_name 入嚟，Rust 收到但冇寫入
        // SET_ACTIVITY，所以改咩名卡片都照顯示註冊名。
        // 留空唔送，Discord 用返應用程式註冊名稱。
        if let Some(name) = activity
            .app_name
            .as_deref()
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
        {
            act["name"] = json!(name.chars().take(128).collect::<String>());
        }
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
        if activity.show_time && !activity.paused {
            if let (Some(dur), Some(pos)) = (activity.duration_secs, activity.position_secs) {
                // 長度未載入（0 / NaN）就唔送 timestamps：舊版照送
                // start=end=而家，Discord 卡片時間停喺 0:00 唔郁。
                // loadedmetadata 之後前端會 force 再送一次補返。
                if dur.is_finite() && dur > 1.0 && pos.is_finite() {
                    // 暫停嗰陣上面 show_time && !paused 已經唔送
                    // timestamps，Discord 計時即刻停；繼續播放嗰陣
                    // 前端 force 再送，start 用而家減返已播位置
                    // （除返速度），進度由暫停位置接住行，唔會跳。
                    let now = now_secs();
                    let dur = dur.clamp(0.0, 86400.0);
                    let pos = pos.clamp(0.0, dur);
                    let rate = activity
                        .playback_rate
                        .filter(|r| r.is_finite())
                        .map(|r| r.clamp(0.25, 4.0))
                        .unwrap_or(1.0);
                    let start = now.saturating_sub((pos / rate) as u64);
                    let end = now.saturating_add(((dur - pos) / rate).ceil() as u64);
                    if end > start {
                        act["timestamps"] = json!({ "start": start, "end": end });
                    }
                }
            }
        }
        // 卡片第三行（預設專輯）：放 assets.large_text，唔併入
        // state。Discord「聆聽中」卡片會將 large_text 獨立一行
        // 顯示喺歌手下面（同串流服務嘅卡片一樣：歌名 / 歌手 /
        // 專輯分三行）；併入 state 就會同歌手擠同一行。
        // 圖片：淨係用戶填咗已上載嘅 Asset Key 先送 large_image，
        // 本機封面送唔到俾 Discord；但未填 Key 都照送 large_text，
        // 專輯名唔應該因為冇圖就消失。第 3 行揀「無」/ 空就唔送
        // large_text，唔好用歌名頂替製造重複行。
        if !activity.hide_details {
            let mut assets = serde_json::Map::new();
            if activity.show_album_cover {
                if let Some(url) = activity
                    .large_image_url
                    .as_deref()
                    .map(|u| u.trim())
                    .filter(|u| {
                        u.len() <= 512
                            && (u.starts_with("https://litter.catbox.moe/")
                                || u.starts_with("https://tmpfiles.org/dl/")
                                || u.starts_with("https://uguu.se/")
                                || u.starts_with("https://a.uguu.se/"))
                            && u.chars().all(|c| !c.is_whitespace() && c != '"' && c != '<' && c != '>')
                    })
                {
                    assets.insert("large_image".into(), json!(url));
                } else if let Some(key) = activity
                    .large_image_key
                    .as_deref()
                    .map(|k| k.trim())
                    .filter(|k| {
                        !k.is_empty()
                            && k.len() <= 32
                            && k.chars()
                                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                    })
                {
                    assets.insert("large_image".into(), json!(key));
                }
            }
            if let Some(l3) = activity
                .line3
                .as_deref()
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
            {
                assets.insert(
                    "large_text".into(),
                    json!(l3.chars().take(128).collect::<String>()),
                );
            }
            if !assets.is_empty() {
                act["assets"] = serde_json::Value::Object(assets);
            }
        }
        if activity.paused && !activity.show_when_paused {
            // 設定為暫停時不顯示：清除活動。
            return self.clear_activity_locked();
        }
        // Discord details/state 上限 128 字元，超長成個 presence 會俾丟棄。
        for field in ["details", "state"] {
            if let Some(v) = act[field].as_str() {
                if v.chars().count() > 128 {
                    act[field] = json!(v.chars().take(127).collect::<String>() + "…");
                }
            }
        }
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
                let st = self.connect_locked();
                if st != DiscordStatus::Connected {
                    return st;
                }
                return self.set_activity_locked(activity, true);
            }
            // 送出並驗證回應。俾 Discord 拒絕（例如 Asset Key 未
            // 上載、timestamps 唔啱）嗰陣，剝走 assets / timestamps
            // 再送一次，至少歌名歌手即時更新，唔好成張卡停喺舊歌；
            // 診斷會寫明拒絕原因。
            let mut act = act;
            let mut stripped_note = String::new();
            // 逐級退讓，唔好一拒絕就乜都剝走：
            // 1) 有 large_image 先淨剝圖片，保留 large_text（專輯行）
            //    同 timestamps 再試；
            // 2) 仲俾拒絕先剝走 assets / timestamps，並將專輯併返
            //    入 state（歌手 · 專輯），專輯名至少仲顯示到。
            let mut fallback_stage = 0u8;
            let result = loop {
                match send_and_verify(stream.as_mut(), &act) {
                    Ok(None) => break Ok(()),
                    Ok(Some(msg)) => {
                        // 名稱欄俾拒絕（舊 Discord 唔接受 name）：
                        // 先淨剝 name 再試，保留封面 / 專輯 / 進度，
                        // 唔好成張卡因為改名失敗而停喺舊歌。
                        if act.get("name").is_some() {
                            if let Some(obj) = act.as_object_mut() {
                                obj.remove("name");
                            }
                            if stripped_note.is_empty() {
                                stripped_note = format!("自訂應用程式名稱被 Discord 拒絕（{}）", msg);
                            }
                            continue;
                        }
                        if fallback_stage == 0
                            && act
                                .get("assets")
                                .and_then(|a| a.get("large_image"))
                                .is_some()
                        {
                            if let Some(assets) =
                                act.get_mut("assets").and_then(|a| a.as_object_mut())
                            {
                                assets.remove("large_image");
                                if assets.is_empty() {
                                    if let Some(obj) = act.as_object_mut() {
                                        obj.remove("assets");
                                    }
                                }
                            }
                            fallback_stage = 1;
                            stripped_note = msg;
                            continue;
                        }
                        let had_extra =
                            act.get("assets").is_some() || act.get("timestamps").is_some();
                        if had_extra && fallback_stage < 2 {
                            let album_line = act
                                .get("assets")
                                .and_then(|a| a.get("large_text"))
                                .and_then(|v| v.as_str())
                                .map(|v| v.to_string());
                            if let Some(obj) = act.as_object_mut() {
                                obj.remove("assets");
                                obj.remove("timestamps");
                            }
                            if let Some(album_line) = album_line {
                                let state = act
                                    .get("state")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let merged = if state.is_empty() {
                                    album_line
                                } else if state == album_line {
                                    state
                                } else {
                                    format!("{} · {}", state, album_line)
                                };
                                act["state"] =
                                    json!(merged.chars().take(128).collect::<String>());
                            }
                            fallback_stage = 2;
                            if stripped_note.is_empty() {
                                stripped_note = msg;
                            }
                            continue;
                        }
                        break Err(msg);
                    }
                    Err(e) => break Err(format!("傳送失敗：{}", e)),
                }
            };
            match result {
                Ok(()) => {
                    if let Ok(mut t) = self.last_sent_at.lock() {
                        *t = now_secs();
                    }
                    if let Ok(mut k) = self.last_activity_key.lock() {
                        *k = key;
                    }
                    if let Ok(mut v) = self.activity_visible.lock() {
                        *v = true;
                    }
                    let st = DiscordStatus::Connected;
                    if stripped_note.is_empty() {
                        self.note(st.clone(), "已連接 Discord，正在顯示目前歌曲");
                    } else {
                        self.note(
                            st.clone(),
                            &format!(
                                "已連接 Discord，正在顯示目前歌曲（{}，已改為簡化卡片內容）",
                                stripped_note
                            ),
                        );
                    }
                    st
                }
                Err(msg) => {
                    // 唔更新 last_activity_key：定時更新會再試，
                    // 唔會因為記低咗就永遠唔再送。
                    let st = DiscordStatus::Error(msg.clone());
                    drop(guard);
                    self.note(st.clone(), &msg);
                    st
                }
            }
        } else {
            DiscordStatus::DiscordNotRunning
        }
    }

    pub fn clear_activity(&self) -> DiscordStatus {
        self.clear_activity_seq(None)
    }

    pub fn clear_activity_seq(&self, seq: Option<u64>) -> DiscordStatus {
        let _op = self.operation_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !self.accept_seq(seq) {
            return self.status_detail().0;
        }
        self.clear_activity_locked()
    }

    fn clear_activity_locked(&self) -> DiscordStatus {
        if let Ok(mut k) = self.last_activity_key.lock() { k.clear(); }
        // 未連接但之前送過卡：先重連再清除，唔好直接當冇事。
        if !self.is_connected()
            && self.activity_visible.lock().map(|v| *v).unwrap_or(false)
        {
            let st = self.connect_locked();
            if st != DiscordStatus::Connected {
                return st;
            }
        }
        let mut guard = match self.stream.lock() {
            Ok(g) => g,
            Err(_) => return DiscordStatus::Error("discord lock poisoned".into()),
        };
        if let Some(stream) = guard.as_mut() {
            if !drain_responses(stream.as_mut()) {
                *guard = None;
                drop(guard);
                self.note(DiscordStatus::DiscordNotRunning, "Discord 管道已斷開，活動會隨連接斷開清除");
                if let Ok(mut v) = self.activity_visible.lock() { *v = false; }
                return DiscordStatus::DiscordNotRunning;
            }
            // 同 set 一樣讀回應驗證：舊版淨寫唔讀，Discord 拒絕 /
            // 限速丟棄都扮成功，診斷完全睇唔到。
            match send_and_verify(stream.as_mut(), &serde_json::Value::Null) {
                Ok(None) => {
                    if let Ok(mut t) = self.last_sent_at.lock() { *t = now_secs(); }
                    if let Ok(mut v) = self.activity_visible.lock() { *v = false; }
                    let st = DiscordStatus::Connected;
                    drop(guard);
                    self.note(st.clone(), "已連接 Discord（暫停，活動已清除）");
                    st
                }
                Ok(Some(msg)) => {
                    let st = DiscordStatus::Error(msg.clone());
                    drop(guard);
                    self.note(st.clone(), &format!("清除活動被 Discord 拒絕：{}", msg));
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
            if let Ok(mut v) = self.activity_visible.lock() { *v = false; }
            DiscordStatus::DiscordNotRunning
        }
    }
}

/// 封面上載臨時圖床，俾 Discord 卡片用外部圖片連結顯示每首歌
/// 封面。v1.0.28 修「都係冇圖」三個根因：
/// 1) 前端 canvas 讀 asset.localhost 封面冇 crossOrigin，畫布
///    被污染、toBlob 靜默失敗——而家優先由 Rust 直接讀封面檔，
///    中心裁正方形、縮 512px、轉 JPEG，唔經 canvas。
/// 2) Litterbox 連接錯誤（逾時 / 重置）舊版直接 return，寫明
///    嘅 tmpfiles 後備根本行唔到——而家逐個圖床試，任何錯誤
///    都去下一個。
/// 3) tmpfiles 回傳嘅係檢視頁，舊版自己砌 /dl/ 連結其實會
///    302 返檢視頁 HTML，Discord 讀唔到圖——而家去檢視頁攞
///    真正直圖連結，兼且每個候選連結都要驗證回傳真係圖片
///    （content-type image/*）先至交俾 Discord。
/// 淨係上載封面圖，唔上載歌曲或任何其他資料；全部圖床失敗
/// 就回 Err（寫明每個原因入診斷），前端照送冇圖卡片。
pub fn upload_cover_from_path(path: &str) -> Result<CoverUpload, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("封面檔讀不到：{}", e))?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > 32 * 1024 * 1024 {
        return Err("封面檔大小不合規格".into());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("封面檔讀不到：{}", e))?;
    let jpeg = cover_to_square_jpeg(&bytes)?;
    upload_cover_bytes(&jpeg)
}

pub fn upload_cover_jpeg(base64: &str) -> Result<CoverUpload, String> {
    let bytes = decode_base64(base64).ok_or("封面資料格式錯誤")?;
    if bytes.is_empty() || bytes.len() > 8 * 1024 * 1024 {
        return Err("封面圖大小不合規格".into());
    }
    let jpeg = cover_to_square_jpeg(&bytes)?;
    upload_cover_bytes(&jpeg)
}

/// 中心裁正方形 + 縮至 512×512 + JPEG：Discord 外部圖片要求
/// 尺寸合規，非正方形封面有機會俾佢丟棄，統一正方形最穩。
fn cover_to_square_jpeg(bytes: &[u8]) -> Result<Vec<u8>, String> {
    // CMYK/YCCK JPEG 經 image crate 解碼會變綠塊，寧願唔上載
    // 封面（Discord 用預設圖），都唔好送一張綠塊圖出去。
    if crate::library::jpeg_component_count(bytes) == Some(4) {
        return Err("封面係 CMYK 色彩空間，跳過上載以免顏色錯誤".into());
    }
    let img = image::load_from_memory(bytes).map_err(|e| format!("封面圖解碼失敗：{}", e))?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Err("封面圖尺寸不合規格".into());
    }
    let side = w.min(h);
    let cropped = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let resized = cropped.resize_exact(512, 512, image::imageops::FilterType::Triangle);
    let mut out = std::io::Cursor::new(Vec::new());
    resized
        .to_rgb8()
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .map_err(|e| format!("封面圖轉 JPEG 失敗：{}", e))?;
    Ok(out.into_inner())
}

fn upload_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(10))
        .build()
}

const COVER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) MusicPlayer/1.0";

fn multipart_body(fields: &[(&str, &str)], file_field: &str, bytes: &[u8]) -> (String, Vec<u8>) {
    let boundary = format!("----MusicPlayerCover{}", nonce());
    let mut body: Vec<u8> = Vec::with_capacity(bytes.len() + 512);
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n",
                boundary, name, value
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"cover.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n",
            boundary, file_field
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{}--\r\n", boundary).as_bytes());
    (boundary, body)
}

fn post_multipart(
    url: &str,
    fields: &[(&str, &str)],
    file_field: &str,
    bytes: &[u8],
) -> Result<String, String> {
    let (boundary, body) = multipart_body(fields, file_field, bytes);
    let resp = upload_agent()
        .post(url)
        .set(
            "Content-Type",
            &format!("multipart/form-data; boundary={}", boundary),
        )
        .set("User-Agent", COVER_UA)
        .send_bytes(&body)
        .map_err(|e| e.to_string())?;
    resp.into_string().map_err(|e| e.to_string())
}

/// 驗證候選連結真係回傳圖片，唔係檢視頁 HTML / 錯誤頁。
/// Discord 讀唔到圖嗰陣只會顯示「?」，唔會報錯，所以送出
/// 之前自己驗一次，唔合格就試下一個圖床。
fn verify_image_url(url: &str) -> Result<(), String> {
    let resp = upload_agent()
        .get(url)
        .set("User-Agent", COVER_UA)
        .set("Range", "bytes=0-2047")
        .call()
        .map_err(|e| e.to_string())?;
    let ct = resp
        .header("content-type")
        .unwrap_or("")
        .to_ascii_lowercase();
    if ct.starts_with("image/") {
        Ok(())
    } else {
        Err(format!("連結回傳的不是圖片（content-type: {}）", ct))
    }
}

fn upload_cover_bytes(bytes: &[u8]) -> Result<CoverUpload, String> {
    let mut errors: Vec<String> = Vec::new();

    // 1) Litterbox：1 小時失效，直圖連結。
    match post_multipart(
        "https://litterbox.catbox.moe/resources/internals/api.php",
        &[("reqtype", "fileupload"), ("time", "1h")],
        "fileToUpload",
        bytes,
    ) {
        Ok(text) => {
            let url = text.trim().to_string();
            if url.starts_with("https://litter.catbox.moe/") && url.len() <= 256 {
                match verify_image_url(&url) {
                    Ok(()) => {
                        return Ok(CoverUpload {
                            url,
                            host: "Litterbox".into(),
                            ttl_secs: 50 * 60,
                            detail: "已上載到 Litterbox 並驗證為圖片連結".into(),
                        })
                    }
                    Err(e) => errors.push(format!("Litterbox 連結驗證失敗：{}", e)),
                }
            } else {
                errors.push(format!(
                    "Litterbox 沒有回傳有效連結（{}）",
                    text.trim().chars().take(80).collect::<String>()
                ));
            }
        }
        Err(e) => errors.push(format!("Litterbox 上載失敗：{}", e)),
    }

    // 2) Uguu：約 3 小時失效，直圖連結。
    match post_multipart(
        "https://uguu.se/upload?output=text",
        &[],
        "files[]",
        bytes,
    ) {
        Ok(text) => {
            let url = text
                .lines()
                .map(|l| l.trim())
                .find(|l| l.starts_with("https://"))
                .unwrap_or("")
                .to_string();
            if (url.starts_with("https://uguu.se/") || url.starts_with("https://a.uguu.se/"))
                && url.len() <= 512
            {
                match verify_image_url(&url) {
                    Ok(()) => {
                        return Ok(CoverUpload {
                            url,
                            host: "Uguu".into(),
                            ttl_secs: 50 * 60,
                            detail: "已上載到 Uguu 並驗證為圖片連結".into(),
                        })
                    }
                    Err(e) => errors.push(format!("Uguu 連結驗證失敗：{}", e)),
                }
            } else {
                errors.push(format!(
                    "Uguu 沒有回傳有效連結（{}）",
                    text.trim().chars().take(80).collect::<String>()
                ));
            }
        }
        Err(e) => errors.push(format!("Uguu 上載失敗：{}", e)),
    }

    // 3) tmpfiles：回傳檢視頁，要入頁攞帶簽名嘅直圖連結
    //    （簽名約 5 分鐘有效，Discord 即時抓圖做代理；
    //    前端快取只留 4 分鐘，仲播緊會重新上載換連結）。
    match upload_cover_tmpfiles(bytes) {
        Ok(url) => match verify_image_url(&url) {
            Ok(()) => {
                return Ok(CoverUpload {
                    url,
                    host: "tmpfiles".into(),
                    ttl_secs: 4 * 60,
                    detail: "已上載到 tmpfiles 並驗證為圖片連結".into(),
                })
            }
            Err(e) => errors.push(format!("tmpfiles 連結驗證失敗：{}", e)),
        },
        Err(e) => errors.push(format!("tmpfiles 上載失敗：{}", e)),
    }

    Err(errors.join("；"))
}

fn upload_cover_tmpfiles(bytes: &[u8]) -> Result<String, String> {
    let text = post_multipart(
        "https://tmpfiles.org/api/v1/upload",
        &[],
        "file",
        bytes,
    )?;
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| "圖床沒有回傳有效連結".to_string())?;
    let view_url = v
        .get("data")
        .and_then(|d| d.get("url"))
        .and_then(|u| u.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !view_url.starts_with("https://tmpfiles.org/") || view_url.len() > 256 {
        return Err("圖床沒有回傳有效連結".into());
    }
    // 檢視頁入面有帶簽名嘅 /dl/<expiry>.<hash>/... 直圖連結；
    // 自己砌 /dl/<id>/<file> 只會 302 返檢視頁，唔係圖。
    let html = upload_agent()
        .get(&view_url)
        .set("User-Agent", COVER_UA)
        .call()
        .map_err(|e| e.to_string())?
        .into_string()
        .map_err(|e| e.to_string())?;
    let marker = "https://tmpfiles.org/dl/";
    let mut search_from = 0usize;
    while let Some(pos) = html[search_from..].find(marker) {
        let start = search_from + pos;
        let rest = &html[start..];
        let end = rest
            .find(|c: char| c == '"' || c == '\'' || c == '<' || c.is_whitespace())
            .unwrap_or(rest.len());
        let candidate = rest[..end].replace("&amp;", "&");
        // 直圖連結格式 /dl/<expiry>.<hash>/<id>/<file>，至少三段。
        if candidate.matches('/').count() >= 6 && candidate.len() <= 512 {
            return Ok(candidate);
        }
        search_from = start + marker.len();
    }
    Err("檢視頁找不到直圖連結".into())
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.is_empty() || bytes.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let pad = chunk.iter().filter(|&&c| c == b'=').count();
        if pad > 2 {
            return None;
        }
        let mut n: u32 = 0;
        for (i, &c) in chunk.iter().enumerate() {
            let v = if c == b'=' { 0 } else { val(c)? };
            n |= v << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}
