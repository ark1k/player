//! 自訂背景圖（Windows 版）：檔案選擇器 / 檔案輸入只會畀一個用完即棄嘅
//! blob URL，重開就失效——呢個就係「設定完熄咗重開唔見咗」嘅根本原因。
//! 呢個模組將圖片複製到 %APPDATA%/Music Player/backgrounds/custom-bg.<ext>
//! 做永久儲存，設定只存絕對路徑（player.bg_image），重開再經 asset
//! 協定讀返。前端傳 data URL 入嚟（FileReader 讀出嚟），唔使加新 crate。

use std::path::PathBuf;

/// 背景圖存放目錄：%APPDATA%/Music Player/backgrounds/
pub fn backgrounds_dir() -> PathBuf {
    crate::store::app_data_dir().join("backgrounds")
}

fn ext_for_mime(mime: &str) -> Option<&'static str> {
    match mime {
        "image/jpeg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/bmp" => Some("bmp"),
        "image/avif" => Some("avif"),
        _ => None,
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

/// data URL（data:image/png;base64,…）→ 寫入 backgrounds/custom-bg.<ext>，
/// 回傳絕對路徑。舊嘅自訂背景圖（任何副檔名）會一併刪走，唔留殘檔。
pub fn save_background_image(data_url: &str) -> Result<String, String> {
    let (meta, b64) = data_url
        .split_once(";base64,")
        .ok_or_else(|| "背景圖格式不正確".to_string())?;
    let mime = meta.strip_prefix("data:").unwrap_or(meta);
    let ext = ext_for_mime(mime).ok_or_else(|| {
        "不支援的圖片格式（只支援 JPG / PNG / GIF / WebP / BMP / AVIF）".to_string()
    })?;
    let bytes = decode_base64(b64)?;
    if bytes.is_empty() {
        return Err("背景圖片係空檔案".to_string());
    }
    if bytes.len() > 20 * 1024 * 1024 {
        return Err("背景圖片太大（上限 20 MB）".to_string());
    }
    let dir = backgrounds_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("建立背景圖目錄失敗：{}", e))?;
    clear_background_image()?;
    let path = dir.join(format!("custom-bg.{}", ext));
    std::fs::write(&path, &bytes).map_err(|e| format!("寫入背景圖失敗：{}", e))?;
    Ok(path.to_string_lossy().to_string())
}

/// 刪走已存嘅自訂背景圖（任何副檔名）。檔案唔存在都當成功。
pub fn clear_background_image() -> Result<(), String> {
    let dir = backgrounds_dir();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            if let Some(n) = e.file_name().to_str() {
                if n.starts_with("custom-bg.") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
    Ok(())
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
    fn mime_exts() {
        assert_eq!(ext_for_mime("image/png"), Some("png"));
        assert_eq!(ext_for_mime("image/jpeg"), Some("jpg"));
        assert_eq!(ext_for_mime("image/svg+xml"), None);
    }
}
