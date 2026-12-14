//! 中央歌詞資料夾（Windows 版）：`<exe 目錄>/lyrics/`，寫唔入就退回
//! `%APPDATA%/Music Player/lyrics/`。
//!
//! 儲存規則（用戶已定）：
//! - 上網搵返嚟嘅歌詞（LRCLIB / lyrics.ovh）**唔寫檔**，只留喺記憶體顯示。
//! - 淨係**編輯過 / 新加 / 匯出**嗰陣，先寫入中央資料夾嘅 `.lrc` 檔，同時寫入
//!   SQLite `tracks.lyrics_text` 做快取。
//! - 讀取優先次序：中央 `.lrc` → 首歌隔離同名 `.lrc`/`.txt` → DB 快取 → 上網搵。
//!   中央 `.lrc` 永遠優先，因為嗰度係用戶改過 / 加過時間軸嘅版本。
//!
//! 檔名防撞：同一首歌永遠對應同一個檔名，兩首唔同嘅歌永遠唔會共用一個檔。
//! 一般情況用 `歌手 - 歌名.lrc`（冇歌手就用 `歌名.lrc`），乾淨易搵；
//! 如果嗰個名已經俾另一首同名唔同資料夾嘅歌佔咗，就改用 `歌名__<短 hash>.lrc`，
//! 短 hash 由歌曲完整路徑計出嚟，同一條路徑永遠係同一個 hash。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// exe 所在目錄（開發模式下係 target/debug，安裝後係程式安裝目錄）。
pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(|p| p.to_path_buf())
}

fn app_data_lyrics_dir() -> PathBuf {
    crate::store::app_data_dir().join("lyrics")
}

/// 試寫測試：建立目錄 + 寫一個臨時檔再刪，證明寫得入。
/// （淨係 create_dir_all 成功唔足夠：Program Files 目錄可能建到資料夾
/// 但寫唔入檔案，所以要真係寫一次。）
fn dir_writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    // 探測檔名帶程序 id，唔會覆寫 / 刪走用戶同名檔案。
    let probe = dir.join(format!(".write-test-{}", std::process::id()));
    match std::fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// （歌詞資料夾，是否後備路徑）。結果快取一次，成個程式生命週期不變。
static LYRICS_DIR: OnceLock<(PathBuf, bool)> = OnceLock::new();

/// 決定中央歌詞資料夾：exe 目錄 / lyrics 優先；寫唔入（例如裝咗去
/// Program Files）就退回 %APPDATA%/Music Player/lyrics/。
pub fn lyrics_dir() -> (PathBuf, bool) {
    LYRICS_DIR
        .get_or_init(|| {
        if let Some(exe) = exe_dir() {
            let dir = exe.join("lyrics");
            if dir_writable(&dir) {
                return (dir, false);
            }
        }
        let fallback = app_data_lyrics_dir();
        let _ = std::fs::create_dir_all(&fallback);
        (fallback, true)
        })
        .clone()
}

/// 啟動時建立中央歌詞資料夾（就算未編輯過歌詞都預先起好，等用戶一眼搵到）。
pub fn ensure_lyrics_dir() -> (PathBuf, bool) {
    lyrics_dir()
}

/// 去掉 Windows 檔名唔准用嘅字元，尾部唔留 `.` / 空格。
fn sanitize(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c => c,
        })
        .collect();
    while out.ends_with('.') || out.ends_with(' ') {
        out.pop();
    }
    // 空值保持空（呼叫方判斷有冇歌手），唔好變「未知歌曲」
    // 令冇歌手嘅歌去讀「未知歌曲 - 歌名.lrc」讀錯檔。
    // Windows 保留名加底線，長名截斷（保留 hash 防撞由候選名負責）。
    let upper = out.trim().to_ascii_uppercase();
    if matches!(upper.as_str(), "CON"|"PRN"|"AUX"|"NUL")
        || (upper.len() == 4 && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit() && upper.as_bytes()[3] != b'0')
    {
        out.push('_');
    }
    if out.chars().count() > 80 {
        out = out.chars().take(80).collect();
        while out.ends_with('.') || out.ends_with(' ') { out.pop(); }
    }
    out
}

/// 由歌曲完整路徑計出 8 位短 hash（小寫路徑，Windows 路徑唔分大小寫）。
/// DefaultHasher::new() 係確定性（固定 key），同一條路徑永遠同一個 hash。
fn path_hash8(song_path: &str) -> String {
    let mut h = DefaultHasher::new();
    song_path.to_lowercase().hash(&mut h);
    format!("{:08x}", h.finish() & 0xffff_ffff)
}

/// 取歌曲檔名去掉副檔名。唔可以直接用 `Path::file_stem()`：Windows 路徑
/// 用 `\` 做分隔，喺 Linux 上 `\` 係普通字元，會將成條路徑當成檔名。
/// 呢度手動按 `/` 同 `\\` 切，兩邊系統都啱。
fn song_stem(song_path: &Path) -> String {
    let full = song_path.to_string_lossy();
    let base = full.rsplit(['/', '\\']).next().unwrap_or(&full);
    match base.rfind('.') {
        Some(i) if i > 0 => base[..i].to_string(),
        _ => base.to_string(),
    }
}

/// 檔名候選（按讀取優先次序）：
/// 0. `歌名__hash.lrc` —— 撞名時嘅防撞版（hash 只由路徑計，唔受歌手名影響）
/// 1. `歌手 - 歌名__hash.lrc` —— 撞名時嘅防撞版（有歌手名）
/// 2. `歌手 - 歌名.lrc` —— 一般情況（有歌手名）
/// 3. `歌名.lrc` —— 一般情況（冇歌手名）
fn candidate_names(song_path: &Path, artist: &str) -> Vec<String> {
    let stem_raw = sanitize(&song_stem(song_path));
    let stem = if stem_raw.is_empty() { "未知歌曲".to_string() } else { stem_raw };
    let hash = path_hash8(&song_path.to_string_lossy());
    let mut names = vec![format!("{stem}__{hash}.lrc")];
    let artist = sanitize(artist.trim());
    if !artist.is_empty() {
        names.push(format!("{artist} - {stem}__{hash}.lrc"));
        names.push(format!("{artist} - {stem}.lrc"));
    }
    names.push(format!("{stem}.lrc"));
    names
}

/// 擁有權標記：由程式寫出嘅中央 `.lrc`，第一行會寫
/// `[x-song-path:<歌曲完整路徑>]`。標準 LRC tag 格式，其他播放器一般
/// 會忽略未知 tag；讀取嗰陣會由 `strip_marker` 濾走，前端永遠見唔到。
/// 冇標記的檔（用戶自己放嘅）當作「唔知係邊首歌」：寫入嗰陣唔會覆蓋佢。
const MARKER_PREFIX: &str = "[x-song-path:";

/// 讀出一個中央 `.lrc` 嘅擁有者（歌曲完整路徑），冇標記就返 None。
/// 只讀頭 2KB，唔使成個檔讀入。
fn lyric_file_owner(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut buf = vec![0u8; 2048];
    let n = std::fs::File::open(path).ok()?.read(&mut buf).ok()?;
    buf.truncate(n);
    let head = String::from_utf8_lossy(&buf);
    for line in head.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix(MARKER_PREFIX) {
            if let Some(owner) = rest.strip_suffix(']') {
                return Some(owner.to_string());
            }
        }
    }
    None
}

/// 濾走擁有權標記行（讀取嗰陣用，前端同其他讀取路徑唔應該見到佢）。
/// 舊編碼 .lrc 解碼：UTF-8 / UTF-16 BOM 直接處理，其餘試
/// GBK / Big5 / Shift-JIS / EUC-JP，揀取代字元最少、漢字/假名
/// 合理嘅一個，唔好成份變亂碼。
pub fn decode_text_bytes(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        let (text, _, _) = encoding_rs::UTF_16LE.decode(bytes);
        // UTF-16BE BOM 時 encoding_rs 會按 BOM 判斷；上面傳 LE 亦可。
        return text.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) { return s.to_string(); }
    let mut best: Option<(i64, String)> = None;
    for enc in [encoding_rs::GBK, encoding_rs::BIG5, encoding_rs::SHIFT_JIS, encoding_rs::EUC_JP] {
        let (text, _, had_errors) = enc.decode(bytes);
        let replacements = text.matches('\u{FFFD}').count() as i64;
        let cjk = text.chars().filter(|c| ('\u{4E00}'..='\u{9FFF}').contains(c) || ('\u{3040}'..='\u{30FF}').contains(c)).count() as i64;
        let kana = text.chars().filter(|c| ('\u{3040}'..='\u{30FF}').contains(c)).count() as i64;
        let score = cjk * 2 + kana * 3 - replacements * 20 - if had_errors { 5 } else { 0 };
        if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
            best = Some((score, text.into_owned()));
        }
    }
    best.map(|(_, t)| t).unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned())
}
pub fn read_text_file(path: &Path) -> Result<String, String> {
    // 限流讀取：歌詞檔唔應該大過 1MB，唔好成個大檔讀入記憶體。
    use std::io::Read;
    let mut buf = Vec::new();
    std::fs::File::open(path).map_err(|e| e.to_string())?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() > 1024 * 1024 {
        return Err("歌詞檔案太大（上限 1 MB）".to_string());
    }
    Ok(decode_text_bytes(&buf))
}

pub fn strip_marker(text: &str) -> String {
    text.lines()
        .filter(|l| !l.trim().starts_with(MARKER_PREFIX))
        .collect::<Vec<_>>()
        .join("\n")
}

fn find_in(dir: &Path, song_path: &Path, artist: &str) -> Option<PathBuf> {
    let mine = song_path.to_string_lossy().to_lowercase();
    for name in candidate_names(song_path, artist) {
        let cand = dir.join(name);
        if cand.is_file() {
            // 有 owner 標記但係另一首歌嘅，唔好讀錯人哋份歌詞。
            match lyric_file_owner(&cand) {
                Some(owner) if owner.to_lowercase() != mine => continue,
                _ => return Some(cand),
            }
        }
    }
    None
}

/// 搵中央資料夾入面對應呢首歌嘅 `.lrc`（有就返路徑，冇就 None）。
pub fn find_central_lyric(song_path: &Path, artist: &str) -> Option<PathBuf> {
    let (dir, _) = lyrics_dir();
    find_in(&dir, song_path, artist)
}

fn path_for_in(dir: &Path, song_path: &Path, artist: &str) -> PathBuf {
    let names = candidate_names(song_path, artist);
    let hashed = dir.join(&names[0]);
    if hashed.is_file() {
        return hashed;
    }
    // 歌手版 / 純檔名版已存在：
    // - 擁有者就係呢首歌（有標記且路徑相同）→ 用返原本嗰個檔；
    // - 擁有者係另一首歌，或者冇標記（唔知係邊首歌，用戶自己放嘅）→
    //   絕對唔覆蓋，改用 hash 版防撞。
    let mine = song_path.to_string_lossy().to_lowercase();
    for name in names.iter().skip(1) {
        let cand = dir.join(name);
        if cand.is_file() {
            match lyric_file_owner(&cand) {
                Some(owner) if owner.to_lowercase() == mine => return cand,
                _ => return hashed,
            }
        }
    }
    // 未有人佔用：用歌手版（有歌手名）否則純檔名版。
    let plain = if artist.trim().is_empty() {
        names.last().unwrap()
    } else {
        &names[2]
    };
    dir.join(plain)
}

/// 決定呢首歌嘅中央 `.lrc` 應該寫去邊個檔名（見 `path_for_in` 的防撞規則）。
pub fn central_lyric_path_for(song_path: &Path, artist: &str) -> PathBuf {
    let (dir, _) = lyrics_dir();
    path_for_in(&dir, song_path, artist)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn central_filename_avoids_collision_between_same_name_songs() {
        let dir = tmp_dir("mp-test-lyrics-collision");
        let a = Path::new("D:\\Music\\AlbumA\\Song.flac");
        let b = Path::new("E:\\Other\\AlbumB\\Song.flac");
        // A 先存：用乾淨名「歌手 - 歌名.lrc」。
        let pa = path_for_in(&dir, a, "Artist");
        assert_eq!(pa.file_name().unwrap(), "Artist - Song.lrc");
        std::fs::write(&pa, "[x-song-path:D:\\Music\\AlbumA\\Song.flac]\n[00:01.00]a\n").unwrap();
        // B 同名唔同資料夾：唔可以共用 A 個檔，要用 hash 版。
        let pb = path_for_in(&dir, b, "Artist");
        assert_ne!(pb, pa);
        assert!(pb.file_name().unwrap().to_string_lossy().contains("__"));
        std::fs::write(&pb, "[x-song-path:E:\\Other\\AlbumB\\Song.flac]\n[00:01.00]b\n").unwrap();
        // 各自讀返自己嗰個，唔會讀錯。
        assert_eq!(find_in(&dir, a, "Artist").unwrap(), pa);
        assert_eq!(find_in(&dir, b, "Artist").unwrap(), pb);
        // 再存 A：用返原本個檔，唔會另開一個。
        assert_eq!(path_for_in(&dir, a, "Artist"), pa);
    }

    #[test]
    fn central_filename_without_artist_and_sanitized() {
        let dir = tmp_dir("mp-test-lyrics-sanitize");
        let p = Path::new("D:\\Music\\My: Song?.flac");
        let out = path_for_in(&dir, p, "");
        assert_eq!(out.file_name().unwrap(), "My_ Song_.lrc");
        let q = Path::new("D:\\Music\\Song.flac");
        let out2 = path_for_in(&dir, q, "AC/DC");
        assert_eq!(out2.file_name().unwrap(), "AC_DC - Song.lrc");
    }

    #[test]
    fn marker_is_stripped_on_read_and_owner_is_detected() {
        let dir = tmp_dir("mp-test-lyrics-marker");
        let p = dir.join("Artist - Song.lrc");
        std::fs::write(
            &p,
            "[x-song-path:D:\\Music\\Song.flac]\n[ti:Song]\n[00:01.00]hi\n",
        )
        .unwrap();
        assert_eq!(
            lyric_file_owner(&p).as_deref(),
            Some("D:\\Music\\Song.flac")
        );
        assert_eq!(
            strip_marker("[x-song-path:D:\\Music\\Song.flac]\n[00:01.00]hi\n"),
            "[00:01.00]hi"
        );
        // 冇標記的檔：擁有者係 None。
        let q = dir.join("plain.lrc");
        std::fs::write(&q, "[00:01.00]hi\n").unwrap();
        assert!(lyric_file_owner(&q).is_none());
    }

    #[test]
    fn decode_old_encodings() {
        // GBK「歌詞」+ Shift-JIS「歌詞」+ UTF-16LE BOM
        assert!(decode_text_bytes(&[0xB8, 0xE8, 0xB4, 0xCA]).contains('歌'));
        assert!(decode_text_bytes(&[0x89, 0xCC, 0x8E, 0x8C, 0x82, 0xCC, 0x83, 0x65, 0x83, 0x58, 0x83, 0x67]).contains('歌'));
        assert_eq!(decode_text_bytes(&[0xFF, 0xFE, 0x61, 0x00]), "a");
        assert_eq!(decode_text_bytes("hi".as_bytes()), "hi");
    }
    #[test]
    fn find_returns_none_when_no_central_lyric() {
        let dir = tmp_dir("mp-test-lyrics-missing");
        let p = Path::new("D:\\Music\\NoLyric.flac");
        assert!(find_in(&dir, p, "Artist").is_none());
    }
}
