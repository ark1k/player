//! 自訂背景圖（Windows 版）：檔案選擇器 / 檔案輸入只會畀一個用完即棄嘅
//! blob URL，重開就失效——呢個就係「設定完熄咗重開唔見咗」嘅根本原因。
//! 呢個模組將圖片複製到 %APPDATA%/Music Player/backgrounds/ 做永久
//! 儲存，設定只存絕對路徑（player.bg_image），重開再經 asset 協定
//! 讀返。前端傳 data URL 入嚟（FileReader 讀出嚟），唔使加新 crate。
//!
//! v1.0.8：每次儲存用唯一檔名 custom-bg-<毫秒時間戳>.<ext>。舊版
//! 永遠寫同一個 custom-bg.<ext>，換圖嗰陣路徑同 asset URL 完全
//! 唔變，WebView2 cache 住舊圖、style 賦值又係同一字串唔觸發
//! 重繪——用戶要先撳「移除圖片」先換到新圖。唯一檔名令每次
//! URL 都唔同，直接揀新圖就即刻換。

use std::path::PathBuf;

/// 背景圖存放目錄：%APPDATA%/Music Player/backgrounds/
pub fn backgrounds_dir() -> PathBuf {
    crate::store::app_data_dir().join("backgrounds")
}

/// 用 magic bytes 認格式：檔案選擇器畀嘅 MIME 可能係空 / 非標準，
/// 亦可能同內容唔符，唔可以淨係信 MIME。
fn ext_for_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("png")
    } else if bytes.starts_with(b"GIF8") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.starts_with(b"BM") {
        Some("bmp")
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" && &bytes[8..12] == b"avif" {
        Some("avif")
    } else {
        None
    }
}

/// 細嘅 base64 解碼（標準 alphabet，容許空白同尾部 = 填充）。
fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut nbits = 0;
    for &b in input.as_bytes() {
        if b == b'=' {
            break;
        }
        if b == b'\n' || b == b'\r' || b == b' ' || b == b'\t' {
            continue;
        }
        let v = val(b).ok_or_else(|| "背景圖 base64 格式不正確".to_string())?;
        acc = (acc << 6) | v as u32;
        nbits += 6;
        if nbits >= 8 {
            nbits -= 8;
            out.push((acc >> nbits) as u8);
        }
    }
    Ok(out)
}

/// data URL（data:image/png;base64,…）→ 寫入
/// backgrounds/custom-bg-<毫秒時間戳>.<ext>（每次唯一檔名），
/// 回傳絕對路徑。新圖寫好之後先刪舊圖，唔留殘檔之餘，寫入
/// 失敗嗰陣舊圖仲喺度。
pub fn save_background_image(data_url: &str) -> Result<String, String> {
    save_app_image(data_url, "backgrounds", "custom-bg")
}

/// 共用圖片持久化（背景圖 / 播放清單封面 / 自訂圖標）：data URL
/// 寫入 %APPDATA%/Music Player/<subdir>/<prefix>-<毫秒>.<ext>，
/// 唯一檔名免 WebView2 cache 舊圖；保留上一張、清更舊殘檔。
pub fn save_app_image(data_url: &str, subdir: &str, prefix: &str) -> Result<String, String> {
    let (meta, b64) = data_url
        .split_once(";base64,")
        .ok_or_else(|| "背景圖格式不正確".to_string())?;
    let mime = meta.strip_prefix("data:").unwrap_or(meta);
    // 先以 base64 長度拒絕超限，唔好完整 decode 先檢查食爆記憶體。
    if b64.len() > 20 * 1024 * 1024 / 3 * 4 + 1024 {
        return Err("背景圖片太大（上限 20 MB）".to_string());
    }
    let bytes = decode_base64(b64)?;
    if bytes.is_empty() {
        return Err("背景圖片係空檔案".to_string());
    }
    if bytes.len() > 20 * 1024 * 1024 {
        return Err("背景圖片太大（上限 20 MB）".to_string());
    }
    // 必須 magic bytes 認到先接受：淨係信 MIME 嘅話，揀咗損壞 /
    // 假圖片檔案會寫入新檔、刪走舊背景圖，前端 probe 失敗唔
    // commit，但 DB 指住嘅舊檔已經冇咗。magic 認唔到就拒絕、
    // 唔郁舊圖（mime 參數保留唔用，格式以內容為準）。
    let _ = mime;
    let ext = ext_for_magic(&bytes).ok_or_else(|| {
        "不支援的圖片格式（只支援 JPG / PNG / GIF / WebP / BMP / AVIF）".to_string()
    })?;
    let dir = crate::store::app_data_dir().join(subdir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("建立圖片目錄失敗：{}", e))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    static IMG_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = IMG_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = dir.join(format!("{}-{}-{}.{}", prefix, stamp, seq, ext));
    std::fs::write(&path, &bytes).map_err(|e| format!("寫入背景圖失敗：{}", e))?;
    // 保留啱啱寫嗰張 + 之前嗰張：前端 probe 新圖失敗嗰陣 DB
    // 指住嘅舊圖要仲喺度，唔可以即刻刪晒。只清更舊嘅殘檔。
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let mut olds: Vec<_> = entries.flatten()
            // prefix 後加 "-" 分隔：唔好 pl-1 清理嗰陣誤刪 pl-12 嘅封面。
            .filter(|e| e.path() != path && e.file_name().to_str().map(|n| n.starts_with(&format!("{prefix}-"))).unwrap_or(false))
            .collect();
        olds.sort_by_key(|e| e.metadata().and_then(|m| m.modified()).ok());
        let keep_from = olds.len().saturating_sub(1);
        for e in olds.iter().take(keep_from) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    Ok(path.to_string_lossy().to_string())
}

/// 刪走已存嘅自訂背景圖（任何副檔名）。檔案唔存在都當成功。
pub fn clear_background_image() -> Result<(), String> {
    let dir = backgrounds_dir();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            if let Some(n) = e.file_name().to_str() {
                if n.starts_with("custom-bg") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
    Ok(())
}

fn safe_id(id: &str) -> String {
    id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect()
}
pub fn save_playlist_cover(playlist_id: &str, data_url: &str) -> Result<String, String> {
    let id = safe_id(playlist_id);
    if id.is_empty() { return Err("播放清單識別碼不正確".into()); }
    save_app_image(data_url, "playlist-covers", &format!("pl-{id}"))
}
pub fn clear_playlist_cover(playlist_id: &str) -> Result<(), String> {
    let id = safe_id(playlist_id);
    if id.is_empty() { return Ok(()); }
    let dir = crate::store::app_data_dir().join("playlist-covers");
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            if e.file_name().to_str().map(|n| n.starts_with(&format!("pl-{id}-"))).unwrap_or(false) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    Ok(())
}
pub fn save_custom_icon(data_url: &str) -> Result<String, String> {
    save_app_image(data_url, "icons", "custom-icon")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip() {
        // "hello" 的 base64。
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVsbG8").unwrap(), b"hello");
        assert!(decode_base64("!!!").is_err());
    }

    #[test]
    fn magic_exts() {
        assert_eq!(ext_for_magic(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(ext_for_magic(&[0x89, b'P', b'N', b'G', 0x0D]), Some("png"));
        assert_eq!(ext_for_magic(b"GIF89a"), Some("gif"));
        assert_eq!(ext_for_magic(b"RIFF\x00\x00\x00\x00WEBP"), Some("webp"));
        assert_eq!(ext_for_magic(b"BMxxxx"), Some("bmp"));
        assert_eq!(ext_for_magic(b"not an image"), None);
    }
}
