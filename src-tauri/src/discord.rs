//! Discord Rich Presence：原生 Rust 用戶端，直接連本機 Discord 桌面版
//! 的本地 RPC（127.0.0.1:6463），不需要瀏覽器，也不需要額外橋接程式。
//! 協定：Discord IPC — 先送 handshake（opcode 0），再送 SET_ACTIVITY（opcode 1）。
//! 連接狀態會如實回報（connected / discord_not_running / no_client_id / error），
//! 絕不假裝成功。

use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::{Read, Write};
use std::net::TcpStream;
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

pub struct DiscordClient {
    stream: Mutex<Option<TcpStream>>,
    client_id: Mutex<String>,
    last_sent_at: Mutex<u64>,
    last_activity_key: Mutex<String>,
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

fn write_frame(stream: &mut TcpStream, opcode: u32, payload: &serde_json::Value) -> std::io::Result<()> {
    let data = serde_json::to_vec(payload).unwrap_or_default();
    let mut header = Vec::with_capacity(8);
    header.extend_from_slice(&opcode.to_le_bytes());
    header.extend_from_slice(&(data.len() as u32).to_le_bytes());
    stream.write_all(&header)?;
    stream.write_all(&data)?;
    stream.flush()
}

fn read_frame(stream: &mut TcpStream) -> std::io::Result<serde_json::Value> {
    let mut header = [0u8; 8];
    stream.read_exact(&mut header)?;
    let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    Ok(serde_json::from_slice(&buf).unwrap_or(json!({})))
}

impl DiscordClient {
    pub fn new() -> Self {
        Self {
            stream: Mutex::new(None),
            client_id: Mutex::new(String::new()),
            last_sent_at: Mutex::new(0),
            last_activity_key: Mutex::new(String::new()),
        }
    }

    pub fn set_client_id(&self, id: &str) {
        if let Ok(mut c) = self.client_id.lock() {
            *c = id.trim().to_string();
        }
    }

    /// 嘗試連接本機 Discord。Discord 未開啟時回傳 DiscordNotRunning，
    /// 不會重試死循環，也不會假裝已連接。
    pub fn connect(&self) -> DiscordStatus {
        let client_id = self.client_id.lock().map(|c| c.clone()).unwrap_or_default();
        if client_id.is_empty() {
            return DiscordStatus::NoClientId;
        }
        // Discord 會監聽 6463–6472，逐個埠嘗試。
        for port in 6463..=6472u16 {
            if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let hs = json!({ "v": 1, "client_id": client_id });
                if write_frame(&mut stream, 0, &hs).is_ok() {
                    // 讀取 READY 回應（失敗亦不視為致命，繼續）。
                    let _ = read_frame(&mut stream);
                    if let Ok(mut s) = self.stream.lock() {
                        *s = Some(stream);
                    }
                    return DiscordStatus::Connected;
                }
            }
        }
        DiscordStatus::DiscordNotRunning
    }

    pub fn disconnect(&self) {
        if let Ok(mut s) = self.stream.lock() {
            *s = None;
        }
    }

    pub fn is_connected(&self) -> bool {
        self.stream.lock().map(|s| s.is_some()).unwrap_or(false)
    }

    /// 送出 Rich Presence。背景模式下由呼叫方節流：最多每 15 秒一次，
    /// 且只有曲目 / 播放狀態改變時才送（見 main.rs 的節流邏輯）。
    /// `force` 為 true 時（切歌 / 播放暫停）不受節流限制。
    pub fn set_activity(&self, activity: &Activity, force: bool) -> DiscordStatus {
        let key = format!(
            "{}|{}|{}|{}",
            activity.title, activity.artist, activity.paused, activity.position_secs.map(|p| (p / 15.0) as u64).unwrap_or(0)
        );
        {
            let last = self.last_sent_at.lock().map(|t| *t).unwrap_or(0);
            let last_key = self.last_activity_key.lock().map(|k| k.clone()).unwrap_or_default();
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
        let mut act = json!({
            "details": details,
            "state": state,
            "assets": {
                "large_image": if activity.show_album_cover { "cover" } else { "app-icon" },
                "large_text": activity.album.clone().unwrap_or_default(),
            },
            "type": 2
        });
        if activity.show_time {
            if let (Some(dur), Some(pos)) = (activity.duration_secs, activity.position_secs) {
                if !activity.paused {
                    let now = now_secs();
                    let start = now.saturating_sub(pos as u64);
                    act["timestamps"] = json!({
                        "start": start,
                        "end": start + dur as u64,
                    });
                }
            }
        }
        if activity.paused && !activity.show_when_paused {
            // 設定為暫停時不顯示：清除活動。
            return self.clear_activity();
        }
        let payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": act },
            "nonce": format!("mp-{}", now_secs()),
        });
        let mut guard = match self.stream.lock() {
            Ok(g) => g,
            Err(_) => return DiscordStatus::Error("discord lock poisoned".into()),
        };
        if let Some(stream) = guard.as_mut() {
            match write_frame(stream, 1, &payload) {
                Ok(()) => {
                    if let Ok(mut t) = self.last_sent_at.lock() {
                        *t = now_secs();
                    }
                    if let Ok(mut k) = self.last_activity_key.lock() {
                        *k = key;
                    }
                    DiscordStatus::Connected
                }
                Err(e) => {
                    *guard = None;
                    DiscordStatus::Error(e.to_string())
                }
            }
        } else {
            DiscordStatus::DiscordNotRunning
        }
    }

    pub fn clear_activity(&self) -> DiscordStatus {
        let payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": null },
            "nonce": format!("mp-clear-{}", now_secs()),
        });
        let mut guard = match self.stream.lock() {
            Ok(g) => g,
            Err(_) => return DiscordStatus::Error("discord lock poisoned".into()),
        };
        if let Some(stream) = guard.as_mut() {
            match write_frame(stream, 1, &payload) {
                Ok(()) => DiscordStatus::Connected,
                Err(e) => {
                    *guard = None;
                    DiscordStatus::Error(e.to_string())
                }
            }
        } else {
            DiscordStatus::DiscordNotRunning
        }
    }
}
