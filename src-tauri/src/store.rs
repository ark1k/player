//! 持久化儲存：%APPDATA%/Music Player/library.db（SQLite）。
//! 只存路徑 + 標籤索引 + 播放清單 + 設定，絕不存音訊檔案本身。
//! 歌庫幾千首歌亦只有數 MB；播放清單 / 設定只有數 KB。
//! 與網頁版不同：Windows 版重開後音樂庫、播放清單、設定全部保留。

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredTrack {
    pub path: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub folder: String,
    pub sample_rate_hz: Option<u32>,
    pub bit_depth: Option<u8>,
    pub bitrate_kbps: Option<u32>,
    pub cover_path: Option<String>,
    /// 釘選封面（單獨加入的圖片）的圖片路徑；無則為 None，由資料夾規則決定。
    pub pinned_cover: Option<String>,
    /// 歌詞快取（LRC 全文）：淨係編輯 / 新加 / 匯出嗰陣先寫入。
    /// 上網搵返嚟嘅歌詞唔會寫入呢度。重掃唔會覆蓋佢（upsert 唔掂呢欄）。
    pub lyrics_text: Option<String>,
    /// 加入音樂庫嘅時間（Unix 毫秒），「最近新增」排序用。
    /// 淨係首次入庫嗰陣寫入；重掃 / upsert 絕對唔覆蓋，否則
    /// 背景重掃一次，全部歌都會變成「啱啱新增」。
    #[serde(default)]
    pub added_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredPlaylist {
    pub id: String,
    pub name: String,
    pub custom_cover: Option<String>,
    pub track_paths: Vec<String>,
}

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open() -> Result<Self, String> {
        Self::open_in(&app_data_dir())
    }

    /// 在指定目錄開庫（測試用，避免多個測試共用 APPDATA 環境變數互相干擾）。
    pub fn open_in(dir: &std::path::Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let db_path = dir.join("library.db");
        let conn = Connection::open(&db_path).map_err(|e| e.to_string())?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS tracks (
               path TEXT PRIMARY KEY, title TEXT, artist TEXT, album TEXT,
               duration_secs REAL, folder TEXT, pinned_cover TEXT,
               updated_at INTEGER DEFAULT (strftime('%s','now')),
               added_at INTEGER
             );
             CREATE TABLE IF NOT EXISTS playlists (
               id TEXT PRIMARY KEY, name TEXT NOT NULL, custom_cover TEXT
             );
             CREATE TABLE IF NOT EXISTS playlist_tracks (
               playlist_id TEXT NOT NULL, position INTEGER NOT NULL,
               track_path TEXT NOT NULL,
               PRIMARY KEY (playlist_id, position)
             );
             CREATE TABLE IF NOT EXISTS settings (
               key TEXT PRIMARY KEY, value TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS folders (
               path TEXT PRIMARY KEY, added_at INTEGER DEFAULT (strftime('%s','now'))
             );",
        )
        .map_err(|e| e.to_string())?;
        // 舊版資料庫沒有以下欄位：逐一嘗試加入，已存在時忽略錯誤。
        for col in [
            "ALTER TABLE tracks ADD COLUMN sample_rate_hz INTEGER",
            "ALTER TABLE tracks ADD COLUMN bit_depth INTEGER",
            "ALTER TABLE tracks ADD COLUMN bitrate_kbps INTEGER",
            "ALTER TABLE tracks ADD COLUMN cover_path TEXT",
            "ALTER TABLE tracks ADD COLUMN lyrics_text TEXT",
            "ALTER TABLE tracks ADD COLUMN added_at INTEGER",
        ] {
            let _ = conn.execute(col, []);
        }
        // 舊歌補返加入時間：updated_at 淨係首次入庫嗰陣由 DEFAULT
        // 寫入、之後 upsert 唔掂佢，所以佢其實就係首次加入時間
        // （秒）。轉做毫秒補入 added_at；同一秒入庫嘅歌（例如一次
        // 掃成個資料夾）時間相同，前端排序會以原本次序穩定排。
        let _ = conn.execute(
            "UPDATE tracks SET added_at = COALESCE(updated_at, CAST(strftime('%s','now') AS INTEGER)) * 1000
             WHERE added_at IS NULL",
            [],
        );
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn app_data_dir() -> PathBuf {
        app_data_dir()
    }

    /// 以「路徑為主鍵」整批寫入掃描結果：已存在的歌只更新標籤，
    /// 不會因為重掃而令播放清單或釘選封面消失。
    /// 注意：lyrics_text 刻意唔喺度——重掃絕對唔可以覆蓋用戶編輯過的
    /// 歌詞快取；快取只由 set_lyrics_cache（編輯 / 新加 / 匯出）寫入。
    /// added_at 同理：淨係 INSERT 嗰陣寫（冇俾值就用而家時間，毫秒），
    /// ON CONFLICT 更新清單唔含佢，重掃唔會令舊歌變成最近新增。
    pub fn upsert_tracks(&self, tracks: &[StoredTrack]) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "INSERT INTO tracks (path,title,artist,album,duration_secs,folder,sample_rate_hz,bit_depth,bitrate_kbps,cover_path,pinned_cover,added_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,
                         COALESCE(?12, CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)))
                 ON CONFLICT(path) DO UPDATE SET
                   title=excluded.title, artist=excluded.artist,
                   album=excluded.album, duration_secs=excluded.duration_secs,
                   folder=excluded.folder, sample_rate_hz=excluded.sample_rate_hz,
                   bit_depth=excluded.bit_depth, bitrate_kbps=excluded.bitrate_kbps,
                   cover_path=excluded.cover_path",
            )
            .map_err(|e| e.to_string())?;
        for t in tracks {
            stmt.execute(params![
                t.path, t.title, t.artist, t.album, t.duration_secs, t.folder,
                t.sample_rate_hz, t.bit_depth, t.bitrate_kbps, t.cover_path, t.pinned_cover,
                t.added_at
            ])
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn load_tracks(&self) -> Result<Vec<StoredTrack>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT path,title,artist,album,duration_secs,folder,sample_rate_hz,bit_depth,bitrate_kbps,cover_path,pinned_cover,lyrics_text,added_at FROM tracks ORDER BY path")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(StoredTrack {
                    path: r.get(0)?,
                    title: r.get(1)?,
                    artist: r.get(2)?,
                    album: r.get(3)?,
                    duration_secs: r.get(4)?,
                    folder: r.get(5)?,
                    sample_rate_hz: r.get(6)?,
                    bit_depth: r.get(7)?,
                    bitrate_kbps: r.get(8)?,
                    cover_path: r.get(9)?,
                    pinned_cover: r.get(10)?,
                    lyrics_text: r.get(11)?,
                    added_at: r.get(12)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    /// 寫入歌詞快取（LRC 全文）：只喺編輯 / 新加 / 匯出嗰陣呼叫。
    /// 上網搵返嚟嘅歌詞唔會行呢度。就算中央 .lrc 檔之後唔見咗，
    /// 呢個快取都令首歌仲讀到編輯過嘅版本。歌未入庫都寫得入（先建一列）。
    pub fn set_lyrics_cache(&self, song_path: &str, text: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO tracks (path, folder, lyrics_text, added_at)
             VALUES (?1, '', ?2, CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER))
             ON CONFLICT(path) DO UPDATE SET lyrics_text=excluded.lyrics_text",
            params![song_path, text],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 刪除已不在磁碟上的歌（只刪索引，不刪檔案本身）。
    pub fn prune_missing(&self, existing: &[String]) -> Result<usize, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let placeholders = existing
            .iter()
            .map(|_| "?")
            .collect::<Vec<_>>()
            .join(",");
        let sql = if existing.is_empty() {
            "DELETE FROM tracks".to_string()
        } else {
            format!("DELETE FROM tracks WHERE path NOT IN ({placeholders})")
        };
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let params: Vec<&dyn rusqlite::types::ToSql> = existing
            .iter()
            .map(|s| s as &dyn rusqlite::types::ToSql)
            .collect();
        stmt.execute(rusqlite::params_from_iter(params))
            .map_err(|e| e.to_string())
    }

    pub fn save_playlists(&self, playlists: &[StoredPlaylist]) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM playlists", [])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM playlist_tracks", [])
            .map_err(|e| e.to_string())?;
        for p in playlists {
            tx.execute(
                "INSERT INTO playlists (id,name,custom_cover) VALUES (?1,?2,?3)",
                params![p.id, p.name, p.custom_cover],
            )
            .map_err(|e| e.to_string())?;
            for (i, tp) in p.track_paths.iter().enumerate() {
                tx.execute(
                    "INSERT INTO playlist_tracks (playlist_id,position,track_path) VALUES (?1,?2,?3)",
                    params![p.id, i as i64, tp],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    pub fn load_playlists(&self) -> Result<Vec<StoredPlaylist>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT id,name,custom_cover FROM playlists ORDER BY rowid")
            .map_err(|e| e.to_string())?;
        let mut playlists: Vec<StoredPlaylist> = stmt
            .query_map([], |r| {
                Ok(StoredPlaylist {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    custom_cover: r.get(2)?,
                    track_paths: Vec::new(),
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for p in playlists.iter_mut() {
            let mut s2 = conn
                .prepare("SELECT track_path FROM playlist_tracks WHERE playlist_id=?1 ORDER BY position")
                .map_err(|e| e.to_string())?;
            let paths = s2
                .query_map([&p.id], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            p.track_paths = paths;
        }
        Ok(playlists)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO settings (key,value) VALUES (?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT value FROM settings WHERE key=?1")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([key]).map_err(|e| e.to_string())?;
        if let Some(row) = rows.next().map_err(|e| e.to_string())? {
            Ok(Some(row.get::<_, String>(0).map_err(|e| e.to_string())?))
        } else {
            Ok(None)
        }
    }

    pub fn get_all_settings(&self) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT key,value FROM settings")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut map = serde_json::Map::new();
        for row in rows {
            let (k, v) = row.map_err(|e| e.to_string())?;
            map.insert(
                k,
                serde_json::from_str(&v).unwrap_or(serde_json::Value::String(v)),
            );
        }
        Ok(map)
    }

    /// 釘選封面：單獨加入 / 拖放的圖片指定給一首歌，重掃不會洗掉
    /// （upsert_tracks 的 ON CONFLICT 更新清單不含 pinned_cover）。
    pub fn set_pinned_cover(&self, song_path: &str, cover_path: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE tracks SET pinned_cover=?2 WHERE path=?1",
            params![song_path, cover_path],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 刪除一首歌的索引（不刪檔案），並同步清出所有播放清單。
    pub fn delete_track(&self, path: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM tracks WHERE path=?1", params![path])
            .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM playlist_tracks WHERE track_path=?1",
            params![path],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 清空音樂庫索引與播放清單內的歌（不刪檔案、不刪播放清單定義）。
    /// 已加入的資料夾記錄一併清除——舊版唔刪 folders，啟動嗰陣背景
    /// 重掃已知資料夾會將啱啱清空嘅歌全部加返，重開後歌庫原封不動
    /// 咁返嚟，呢個就係「清空完重開又出現」嘅根因。
    pub fn clear_library(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM tracks", [])
            .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM playlist_tracks", [])
            .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM folders", [])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn add_folder(&self, path: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT OR IGNORE INTO folders (path) VALUES (?1)",
            params![path],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_folders(&self) -> Result<Vec<String>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT path FROM folders ORDER BY path")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    /// 封面縮圖快取大小（bytes），上限檢查用。縮圖本身存在 %APPDATA%/Music Player/thumbs/。
    pub fn cache_dir() -> PathBuf {
        app_data_dir().join("thumbs")
    }
}

pub fn app_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("APPDATA") {
        PathBuf::from(dir).join("Music Player")
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".music-player")
    } else {
        PathBuf::from(".music-player")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_and_load_round_trip_with_new_columns() {
        let dir = std::env::temp_dir().join("mp-test-store");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in(&dir).unwrap();
        store
            .upsert_tracks(&[StoredTrack {
                path: "D:\\Music\\a.flac".into(),
                title: Some("Song A".into()),
                artist: Some("Artist".into()),
                album: Some("Album".into()),
                duration_secs: Some(123.5),
                folder: "D:\\Music".into(),
                sample_rate_hz: Some(48000),
                bit_depth: Some(24),
                bitrate_kbps: Some(900),
                cover_path: Some("D:\\Music\\thumbs\\x.jpg".into()),
                pinned_cover: None,
                lyrics_text: None,
                added_at: None,
            }])
            .unwrap();
        let loaded = store.load_tracks().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].sample_rate_hz, Some(48000));
        assert_eq!(loaded[0].bit_depth, Some(24));
        assert_eq!(loaded[0].cover_path.as_deref(), Some("D:\\Music\\thumbs\\x.jpg"));
        // 舊版資料庫遷移：再開一次（欄位已存在）不應出錯。
        drop(store);
        let store2 = Store::open_in(&dir).unwrap();
        assert_eq!(store2.load_tracks().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_library_also_clears_folders_so_songs_do_not_come_back() {
        let dir = std::env::temp_dir().join("mp-test-store-clear");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in(&dir).unwrap();
        store.add_folder("D:\\Music").unwrap();
        store
            .upsert_tracks(&[StoredTrack {
                path: "D:\\Music\\a.flac".into(),
                title: Some("Song A".into()),
                artist: None,
                album: None,
                duration_secs: None,
                folder: "D:\\Music".into(),
                sample_rate_hz: None,
                bit_depth: None,
                bitrate_kbps: None,
                cover_path: None,
                pinned_cover: None,
                lyrics_text: None,
                added_at: None,
            }])
            .unwrap();
        assert_eq!(store.load_tracks().unwrap().len(), 1);
        assert_eq!(store.list_folders().unwrap().len(), 1);
        store.clear_library().unwrap();
        assert_eq!(store.load_tracks().unwrap().len(), 0);
        // 關鍵：資料夾記錄都要清走，否則啟動重掃會將歌加返。
        assert_eq!(store.list_folders().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn added_at_set_on_first_insert_and_never_overwritten_by_rescan() {
        let dir = std::env::temp_dir().join("mp-test-store-added-at");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in(&dir).unwrap();
        let mk = |added_at: Option<i64>| StoredTrack {
            path: "D:\\Music\\a.flac".into(),
            title: Some("Song A".into()),
            artist: None,
            album: None,
            duration_secs: None,
            folder: "D:\\Music".into(),
            sample_rate_hz: None,
            bit_depth: None,
            bitrate_kbps: None,
            cover_path: None,
            pinned_cover: None,
            lyrics_text: None,
            added_at,
        };
        // 冇俾加入時間：首次入庫自動寫入而家時間（毫秒，> 0）。
        store.upsert_tracks(&[mk(None)]).unwrap();
        let first = store.load_tracks().unwrap()[0].added_at;
        assert!(first.is_some() && first.unwrap() > 0);
        // 重掃（upsert 冇俾值）：加入時間唔可以被覆寫，
        // 否則背景重掃一次全部歌都會變成最近新增。
        store.upsert_tracks(&[mk(None)]).unwrap();
        assert_eq!(store.load_tracks().unwrap()[0].added_at, first);
        // 重掃就算俾咗新時間都唔可以覆寫首次加入時間。
        store.upsert_tracks(&[mk(Some(9_999_999_999_999))]).unwrap();
        assert_eq!(store.load_tracks().unwrap()[0].added_at, first);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lyrics_cache_written_only_by_set_and_survives_rescan() {
        let dir = std::env::temp_dir().join("mp-test-store-lyrics");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in(&dir).unwrap();
        let path = "D:\\Music\\a.flac";
        store
            .upsert_tracks(&[StoredTrack {
                path: path.into(),
                title: Some("Song A".into()),
                artist: Some("Artist".into()),
                album: None,
                duration_secs: None,
                folder: "D:\\Music".into(),
                sample_rate_hz: None,
                bit_depth: None,
                bitrate_kbps: None,
                cover_path: None,
                pinned_cover: None,
                lyrics_text: None,
                added_at: None,
            }])
            .unwrap();
        // 未編輯過：快取係空。
        assert!(store.load_tracks().unwrap()[0].lyrics_text.is_none());
        // 編輯後寫入快取。
        store.set_lyrics_cache(path, "[00:01.00]hello\n").unwrap();
        assert_eq!(
            store.load_tracks().unwrap()[0].lyrics_text.as_deref(),
            Some("[00:01.00]hello\n")
        );
        // 再重掃一次（upsert）：快取唔可以被洗走。
        store
            .upsert_tracks(&[StoredTrack {
                path: path.into(),
                title: Some("Song A".into()),
                artist: Some("Artist".into()),
                album: None,
                duration_secs: None,
                folder: "D:\\Music".into(),
                sample_rate_hz: None,
                bit_depth: None,
                bitrate_kbps: None,
                cover_path: None,
                pinned_cover: None,
                lyrics_text: None,
                added_at: None,
            }])
            .unwrap();
        assert_eq!(
            store.load_tracks().unwrap()[0].lyrics_text.as_deref(),
            Some("[00:01.00]hello\n")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
