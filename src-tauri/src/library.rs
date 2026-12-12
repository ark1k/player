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
    /// 同資料夾、同檔名的 .lrc/.txt 歌詞檔內容（有則填入）。
    pub lyrics_text: Option<String>,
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
        lyrics_text: None,
    };
    if let Ok(tagged) = Probe::open(path).and_then(|p| p.read()) {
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
        if let Some(tag) = tagged.primary_tag() {
            if let Some(pic) = tag.pictures().iter().find(|pic| !pic.data().is_empty()) {
                meta.has_embedded_cover = true;
                meta.cover_path = write_embedded_cover(path, pic.data(), &pic.mime_type().map(|m| m.to_string()).unwrap_or_default());
            }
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

fn write_embedded_cover(song_path: &Path, data: &[u8], mime: &str) -> Option<String> {
    let ext = if mime.contains("png") {
        "png"
    } else if mime.contains("webp") {
        "webp"
    } else {
        "jpg"
    };
    let mut h = DefaultHasher::new();
    song_path.to_string_lossy().hash(&mut h);
    let name = format!("{:016x}.{}", h.finish(), ext);
    let dir = thumb_cache_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let out = dir.join(name);
    // 已存在且大小相同就不用重寫。
    if let Ok(m) = std::fs::metadata(&out) {
        if m.len() as usize == data.len() {
            return Some(out.to_string_lossy().to_string());
        }
    }
    std::fs::write(&out, data).ok()?;
    Some(out.to_string_lossy().to_string())
}

/// 讀取與歌曲同資料夾、同檔名的歌詞檔內容（.lrc 優先，其次 .txt）。
pub fn lyric_text_for(song_path: &Path) -> Option<String> {
    let stem = song_path.file_stem()?.to_string_lossy().to_string();
    let dir = song_path.parent()?;
    for ext in ["lrc", "txt"] {
        let cand = dir.join(format!("{stem}.{ext}"));
        if let Ok(txt) = std::fs::read_to_string(&cand) {
            if !txt.trim().is_empty() && txt.len() <= 200_000 {
                return Some(crate::lyrics::strip_marker(&txt));
            }
        }
    }
    None
}

/// 遞迴掃描一個資料夾。只讀取標籤，不複製任何檔案。
/// `max_depth` 預設 8，避免誤掃整個磁碟機；掃描在背景執行緒進行。
pub fn scan_folder(root: &Path, max_depth: usize) -> ScanResult {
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
            tracks.push(read_track_meta(path));
        } else if IMAGE_EXTS.contains(&ext.as_str()) {
            images.push(folder_image(path));
        } else if LYRIC_EXTS.contains(&ext.as_str()) {
            lyrics.push(path.to_string_lossy().to_string());
        }
    }
    tracks.sort_by(|a, b| a.path.cmp(&b.path));
    for tr in tracks.iter_mut() {
        if tr.lyrics_text.is_none() {
            tr.lyrics_text = lyric_text_for(Path::new(&tr.path));
        }
    }
    ScanResult {
        tracks,
        images,
        lyrics,
        folders_scanned: folders,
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
    fn embedded_cover_path_is_deterministic_for_a_song() {
        // 注意：store 的測試會在同一進程改 APPDATA，所以這裡只比較檔名
        // （雜湊部分），不比較完整目錄，避免測試互相干擾。
        let p = Path::new("D:\\Music\\AlbumA\\song.flac");
        let a = write_embedded_cover(p, b"fake-bytes", "image/jpeg");
        let b = write_embedded_cover(p, b"fake-bytes", "image/jpeg");
        let name = |s: &Option<String>| {
            s.as_ref().map(|v| Path::new(v).file_name().unwrap().to_string_lossy().to_string())
        };
        assert_eq!(name(&a), name(&b));
        assert!(name(&a).unwrap().ends_with(".jpg"));
        if let Some(f) = a { let _ = std::fs::remove_file(f); }
    }
}
