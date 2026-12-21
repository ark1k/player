//! 持久化儲存：%APPDATA%/Music Player/library.db（SQLite）。
//! 只存路徑 + 標籤索引 + 播放清單 + 設定，絕不存音訊檔案本身。
//! 歌庫幾千首歌亦只有數 MB；播放清單 / 設定只有數 KB。
//! 與網頁版不同：Windows 版重開後音樂庫、播放清單、設定全部保留。

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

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
    /// 釘選封面 512 縮圖（v1.0.47，唔入 DB，載入時即場砌/查快取）；
    /// 清單/底部用縮圖，全屏可見分頁先用 pinned_cover 原圖。
    #[serde(default)]
    pub pinned_cover_thumb: Option<String>,
    /// 歌詞快取（LRC 全文）：淨係編輯 / 新加 / 匯出嗰陣先寫入。
    /// 上網搵返嚟嘅歌詞只有開咗快取開關先寫入（lyrics_online=1）。重掃唔會覆蓋佢（upsert 唔掂呢欄）。
    pub lyrics_text: Option<String>,
    /// 歌詞快取係咪上網搵返嚟（開咗「快取在線歌詞」先寫入）；
    /// 編輯 / 新加 / 匯出嘅快取係 false，清除在線快取唔會刪佢哋。
    #[serde(default)]
    pub lyrics_online: Option<bool>,
    /// 逐首歌詞同步偏移（秒，±10）；None / 0 = 冇偏移。
    #[serde(default)]
    pub lyrics_offset: Option<f64>,
    /// 加入音樂庫嘅時間（Unix 毫秒），「最近新增」排序用。
    /// 淨係首次入庫嗰陣寫入；重掃 / upsert 絕對唔覆蓋，否則
    /// 背景重掃一次，全部歌都會變成「啱啱新增」。
    #[serde(default)]
    pub added_at: Option<i64>,
    /// .cue 分曲開始／結束秒數（v1.0.36）；非分曲為 None。
    #[serde(default)]
    pub cue_start_secs: Option<f64>,
    #[serde(default)]
    pub cue_end_secs: Option<f64>,
    #[serde(default)]
    pub cue_track_no: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredPlaylist {
    pub id: String,
    pub name: String,
    pub custom_cover: Option<String>,
    pub track_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricsCacheStats {
    pub count: u64,
    pub bytes: u64,
}

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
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
             PRAGMA busy_timeout=5000;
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
             );
             CREATE TABLE IF NOT EXISTS excluded_paths (
               path TEXT PRIMARY KEY,
               excluded_at INTEGER DEFAULT (strftime('%s','now'))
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
            "ALTER TABLE tracks ADD COLUMN lyrics_online INTEGER DEFAULT 0",
            "ALTER TABLE tracks ADD COLUMN lyrics_offset REAL",
            "ALTER TABLE tracks ADD COLUMN added_at INTEGER",
            // v1.0.12：全部歌曲自訂次序（拖單曲 / ui_V2 拖專輯成組搬位）。
            "ALTER TABLE tracks ADD COLUMN sort_order INTEGER",
            "ALTER TABLE tracks ADD COLUMN cue_start_secs REAL",
            "ALTER TABLE tracks ADD COLUMN cue_end_secs REAL",
            "ALTER TABLE tracks ADD COLUMN cue_track_no INTEGER",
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
            conn: Arc::new(Mutex::new(conn)),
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
    /// `explicit` = 用戶主動加入（加入歌曲 / 加入整個資料夾按鈕、拖放）：
    /// 呢啲路徑之前就算俾用戶移除過（excluded_paths），主動再加就
    /// 清走排除記錄、照常入庫——用戶想攞返首歌係要得嘅。
    /// `explicit = false` = 背景重掃已知資料夾：排除咗嘅路徑一律
    /// 跳過，唔可以因為資料夾仲登記住、重掃見到個檔就將用戶
    /// 清除咗嘅歌加返入嚟（「清除咗 refresh / 重開又出現」根因）。
    /// 排除清單一次過載入 HashSet，1010 首重掃都唔會逐首查 DB。
    pub fn upsert_tracks(&self, tracks: &[StoredTrack], explicit: bool) -> Result<(), String> {
        // 成批一個 transaction：中途失敗唔留半批，寫入亦快好多。
        let mut conn_guard = self.conn.lock().map_err(|e| e.to_string())?;
        let conn = conn_guard.transaction().map_err(|e| e.to_string())?;
        if explicit {
            let mut del = conn
                .prepare("DELETE FROM excluded_paths WHERE path=?1")
                .map_err(|e| e.to_string())?;
            for t in tracks {
                del.execute(params![t.path]).map_err(|e| e.to_string())?;
            }
        }
        let excluded: std::collections::HashSet<String> = if explicit {
            std::collections::HashSet::new()
        } else {
            let mut stmt = conn
                .prepare("SELECT path FROM excluded_paths")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<_, _>>().map_err(|e| e.to_string())?
        };
        let mut stmt = conn
            .prepare(
                "INSERT INTO tracks (path,title,artist,album,duration_secs,folder,sample_rate_hz,bit_depth,bitrate_kbps,cover_path,pinned_cover,added_at,cue_start_secs,cue_end_secs,cue_track_no)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,
                         COALESCE(?12, CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)),?13,?14,?15)
                 ON CONFLICT(path) DO UPDATE SET
                   title=COALESCE(excluded.title, tracks.title),
                   artist=COALESCE(excluded.artist, tracks.artist),
                   album=COALESCE(excluded.album, tracks.album),
                   duration_secs=COALESCE(excluded.duration_secs, tracks.duration_secs),
                   folder=COALESCE(NULLIF(excluded.folder,''), tracks.folder),
                   sample_rate_hz=COALESCE(excluded.sample_rate_hz, tracks.sample_rate_hz),
                   bit_depth=COALESCE(excluded.bit_depth, tracks.bit_depth),
                   bitrate_kbps=COALESCE(excluded.bitrate_kbps, tracks.bitrate_kbps),
                   cover_path=COALESCE(excluded.cover_path, tracks.cover_path), cue_start_secs=excluded.cue_start_secs, cue_end_secs=excluded.cue_end_secs, cue_track_no=excluded.cue_track_no",
            )
            .map_err(|e| e.to_string())?;
        // Windows 路徑不分大小寫：同一檔案唔同大小寫唔可以變兩首。
        // 寫入前刪走大小寫唔同嘅舊行（保留新路徑寫法），excluded 同理。
        let excluded_lower: std::collections::HashSet<String> =
            excluded.iter().map(|p| p.to_lowercase()).collect();
        for t in tracks {
            if excluded_lower.contains(&t.path.to_lowercase()) {
                continue;
            }
            // CUE 分曲入庫：刪走舊版成個檔一首嗰行，避免整檔同
            // 分曲並存重複（播放清單入面舊整檔參照會失效，分曲
            // 本身照常加入）。
            if t.cue_track_no.is_some() {
                let real = crate::library::real_path_of(&t.path);
                let _ = conn.execute(
                    "DELETE FROM tracks WHERE path COLLATE NOCASE=?1 AND cue_track_no IS NULL",
                    params![real],
                );
            }
            // 路徑只改大小寫：改名保留歌詞快取 / 偏移 / 排序 /
            // 釘選封面 / added_at，唔好 delete+insert 冇晒。
            let _ = conn.execute(
                "UPDATE playlist_tracks SET track_path=?1 WHERE track_path COLLATE NOCASE=?1 AND track_path<>?1",
                params![t.path],
            );
            if conn.execute(
                "UPDATE tracks SET path=?1 WHERE path COLLATE NOCASE=?1 AND path<>?1",
                params![t.path],
            ).is_err() {
                // 新舊大小寫兩行同時存在：刪走舊嗰行先入到新行。
                conn.execute(
                    "DELETE FROM tracks WHERE path COLLATE NOCASE=?1 AND path<>?1",
                    params![t.path],
                ).map_err(|e| e.to_string())?;
            }
            stmt.execute(params![
                t.path, t.title, t.artist, t.album, t.duration_secs, t.folder,
                t.sample_rate_hz, t.bit_depth, t.bitrate_kbps, t.cover_path, t.pinned_cover,
                t.added_at, t.cue_start_secs, t.cue_end_secs, t.cue_track_no
            ])
            .map_err(|e| e.to_string())?;
        }
        drop(stmt);
        conn.commit().map_err(|e| e.to_string())
    }

    /// CUE 遷移：播放清單入面舊整檔參照展開做全部分曲（原位插入，
    /// 之後嘅歌順延）；已經喺清單入面嘅分曲唔重複加。
    pub fn expand_playlist_track(&self, whole: &str, splits: &[String]) -> Result<(), String> {
        if splits.is_empty() { return Ok(()); }
        let mut conn_guard = self.conn.lock().map_err(|e| e.to_string())?;
        let conn = conn_guard.transaction().map_err(|e| e.to_string())?;
        let rows: Vec<(String, i64)> = {
            let mut stmt = conn.prepare(
                "SELECT playlist_id, position FROM playlist_tracks WHERE track_path COLLATE NOCASE=?1 ORDER BY playlist_id, position DESC",
            ).map_err(|e| e.to_string())?;
            let r = stmt.query_map(params![whole], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
                .map_err(|e| e.to_string())?;
            r.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?
        };
        for (pid, pos) in rows {
            let existing: std::collections::HashSet<String> = {
                let mut stmt = conn.prepare("SELECT track_path FROM playlist_tracks WHERE playlist_id=?1")
                    .map_err(|e| e.to_string())?;
                let r = stmt.query_map(params![pid], |row| row.get::<_, String>(0)).map_err(|e| e.to_string())?;
                r.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?
                    .into_iter().map(|x| x.to_lowercase()).collect()
            };
            let add: Vec<&String> = splits.iter().filter(|x| !existing.contains(&x.to_lowercase())).collect();
            if add.is_empty() {
                conn.execute("DELETE FROM playlist_tracks WHERE playlist_id=?1 AND position=?2", params![pid, pos])
                    .map_err(|e| e.to_string())?;
                conn.execute("UPDATE playlist_tracks SET position=position-1 WHERE playlist_id=?1 AND position>?2", params![pid, pos])
                    .map_err(|e| e.to_string())?;
                continue;
            }
            let delta = (add.len() as i64) - 1;
            if delta > 0 {
                // 由尾開始順延，避免主鍵撞位
                let tail: Vec<i64> = {
                    let mut stmt = conn.prepare("SELECT position FROM playlist_tracks WHERE playlist_id=?1 AND position>?2 ORDER BY position DESC")
                        .map_err(|e| e.to_string())?;
                    let r = stmt.query_map(params![pid, pos], |row| row.get::<_, i64>(0)).map_err(|e| e.to_string())?;
                    r.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?
                };
                for tp in tail {
                    conn.execute("UPDATE playlist_tracks SET position=?1 WHERE playlist_id=?2 AND position=?3",
                        params![tp + delta, pid, tp]).map_err(|e| e.to_string())?;
                }
            }
            conn.execute("UPDATE playlist_tracks SET track_path=?1 WHERE playlist_id=?2 AND position=?3",
                params![add[0], pid, pos]).map_err(|e| e.to_string())?;
            for (i, sp) in add.iter().enumerate().skip(1) {
                conn.execute("INSERT INTO playlist_tracks (playlist_id,position,track_path) VALUES (?1,?2,?3)",
                    params![pid, pos + i as i64, sp]).map_err(|e| e.to_string())?;
            }
        }
        conn.commit().map_err(|e| e.to_string())
    }

    /// CUE 內容改咗（v1.0.40）：cue 入面消失咗嘅分曲由音樂庫同
    /// 播放清單移除。唔寫 excluded_paths——唔係用戶移除，cue 之後
    /// 加返呢首分曲要識得返嚟。檔案唔刪。
    pub fn delete_cue_tracks(&self, paths: &[String]) -> Result<(), String> {
        if paths.is_empty() { return Ok(()); }
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let conn = conn.transaction().map_err(|e| e.to_string())?;
        for path in paths {
            conn.execute("DELETE FROM tracks WHERE path COLLATE NOCASE=?1", params![path])
                .map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM playlist_tracks WHERE track_path COLLATE NOCASE=?1", params![path])
                .map_err(|e| e.to_string())?;
        }
        conn.commit().map_err(|e| e.to_string())
    }

    /// CUE 新增分曲（v1.0.40）：播放清單入面有上一首分曲嗰啲，
    /// 新分曲插喺上一首後面（成張專輯喺清單入面唔會漏新歌）；
    /// 清單冇上一首 / 已經有新分曲就唔郁。prev 係 None（新分曲
    /// 係第一首）嗰陣插喺下一首前面。
    pub fn insert_playlist_cue_track(&self, prev: Option<&str>, next: Option<&str>, new_path: &str) -> Result<(), String> {
        let anchor = prev.or(next);
        let Some(anchor) = anchor else { return Ok(()) };
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let conn = conn.transaction().map_err(|e| e.to_string())?;
        let rows: Vec<(String, i64)> = {
            let mut stmt = conn.prepare(
                "SELECT playlist_id, position FROM playlist_tracks WHERE track_path COLLATE NOCASE=?1",
            ).map_err(|e| e.to_string())?;
            let r = stmt.query_map(params![anchor], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
                .map_err(|e| e.to_string())?;
            r.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?
        };
        for (pid, pos) in rows {
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM playlist_tracks WHERE playlist_id=?1 AND track_path COLLATE NOCASE=?2)",
                params![pid, new_path], |r| r.get(0)).unwrap_or(false);
            if exists { continue; }
            let insert_pos = if prev.is_some() { pos + 1 } else { pos };
            // 由尾順延避免主鍵撞位
            let tail: Vec<i64> = {
                let mut stmt = conn.prepare("SELECT position FROM playlist_tracks WHERE playlist_id=?1 AND position>=?2 ORDER BY position DESC")
                    .map_err(|e| e.to_string())?;
                let r = stmt.query_map(params![pid, insert_pos], |row| row.get::<_, i64>(0)).map_err(|e| e.to_string())?;
                r.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?
            };
            for tp in tail {
                conn.execute("UPDATE playlist_tracks SET position=?1 WHERE playlist_id=?2 AND position=?3",
                    params![tp + 1, pid, tp]).map_err(|e| e.to_string())?;
            }
            conn.execute("INSERT INTO playlist_tracks (playlist_id,position,track_path) VALUES (?1,?2,?3)",
                params![pid, insert_pos, new_path]).map_err(|e| e.to_string())?;
        }
        conn.commit().map_err(|e| e.to_string())
    }

    /// CUE 消失（v1.0.40）：分曲合併返整檔一首，播放清單入面嘅
    /// 分曲參照對返整檔路徑，同一清單重複嘅整檔只留第一個。
    pub fn collapse_playlist_cue_tracks(&self, splits: &[String], whole: &str) -> Result<(), String> {
        if splits.is_empty() { return Ok(()); }
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let conn = conn.transaction().map_err(|e| e.to_string())?;
        for sp in splits {
            conn.execute("UPDATE playlist_tracks SET track_path=?1 WHERE track_path COLLATE NOCASE=?2",
                params![whole, sp]).map_err(|e| e.to_string())?;
        }
        // 去重：同一清單整檔出現多次只留最前嗰個
        let rows: Vec<(String, i64)> = {
            let mut stmt = conn.prepare(
                "SELECT playlist_id, position FROM playlist_tracks WHERE track_path COLLATE NOCASE=?1 ORDER BY playlist_id, position",
            ).map_err(|e| e.to_string())?;
            let r = stmt.query_map(params![whole], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
                .map_err(|e| e.to_string())?;
            r.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?
        };
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (pid, pos) in rows {
            if !seen.insert(pid.clone()) {
                conn.execute("DELETE FROM playlist_tracks WHERE playlist_id=?1 AND position=?2",
                    params![pid, pos]).map_err(|e| e.to_string())?;
            }
        }
        conn.commit().map_err(|e| e.to_string())
    }

    pub fn load_tracks(&self) -> Result<Vec<StoredTrack>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT path,title,artist,album,duration_secs,folder,sample_rate_hz,bit_depth,bitrate_kbps,cover_path,pinned_cover,lyrics_text,added_at,lyrics_online,lyrics_offset,cue_start_secs,cue_end_secs,cue_track_no FROM tracks WHERE NOT (folder='' AND title IS NULL) ORDER BY sort_order IS NULL, sort_order, path")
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
            pinned_cover_thumb: None,
                    lyrics_text: r.get(11)?,
                    added_at: r.get(12)?,
                    lyrics_online: r.get::<_, Option<i64>>(13)?.map(|v| v != 0),
                    lyrics_offset: r.get(14)?,
                    cue_start_secs: r.get(15)?,
                    cue_end_secs: r.get(16)?,
                    cue_track_no: r.get(17)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    /// 儲存全部歌曲自訂次序（v1.0.12）：前端拖單曲 / ui_V2 拖
    /// 專輯標題成組搬位後，將成個次序（路徑陣列）寫入
    /// sort_order；load_tracks 按 sort_order 排返，未排過嘅歌
    /// （NULL）排喺後面跟路徑。重掃 upsert 唔掂呢欄，次序唔會
    /// 俾背景重掃洗走。
    pub fn set_library_order(&self, paths: &[String]) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        {
            let mut stmt = tx
                .prepare("UPDATE tracks SET sort_order=?1 WHERE path=?2")
                .map_err(|e| e.to_string())?;
            for (i, path) in paths.iter().enumerate() {
                stmt.execute(params![i as i64, path])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    /// 用戶移除出音樂庫嘅路徑集合（背景重掃要跳過呢啲）。
    /// 前端合併掃描結果之前，Rust 側先用呢個集合濾走，唔好等
    /// 前端將已清除嘅歌加返入畫面。
    pub fn excluded_paths(&self) -> Result<std::collections::HashSet<String>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT path FROM excluded_paths")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    /// 寫入歌詞快取（LRC 全文）：只喺編輯 / 新加 / 匯出嗰陣呼叫。
    /// 上網搵返嚟嘅歌詞唔會行呢度。就算中央 .lrc 檔之後唔見咗，
    /// 呢個快取都令首歌仲讀到編輯過嘅版本。歌未入庫都寫得入（先建一列）。
    pub fn set_lyrics_cache(&self, song_path: &str, text: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        // 已俾用戶移除出音樂庫嘅歌：唔可以因為寫歌詞快取就建返
        // 一列出嚟令首歌復活。庫入面仲有嘅歌照常更新快取。
        let excluded: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM excluded_paths WHERE path=?1)",
                params![song_path],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if excluded {
            return Ok(());
        }
        conn.execute(
            "UPDATE tracks SET lyrics_text=?2, lyrics_online=0 WHERE path=?1",
            params![song_path, text],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }


    /// 寫入在線歌詞快取：只喺用戶開咗「快取在線歌詞」嗰陣呼叫。
    /// 絕對唔覆蓋編輯 / 新加 / 匯出嘅快取（lyrics_online=0）——
    /// 本地歌詞永遠優先；只可以填空位或者更新舊嘅在線快取。
    pub fn set_online_lyrics_cache(&self, song_path: &str, text: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let excluded: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM excluded_paths WHERE path=?1)",
                params![song_path],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if excluded {
            return Ok(());
        }
        conn.execute(
            "UPDATE tracks SET lyrics_text=?2, lyrics_online=1 WHERE path=?1
             AND (lyrics_text IS NULL OR lyrics_online=1)",
            params![song_path, text],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 在線歌詞快取統計（首數 + 位元組）：設定頁顯示用。
    /// 歌詞文字每首幾 KB，成個庫都只係幾 MB。
    pub fn online_lyrics_cache_stats(&self) -> Result<LyricsCacheStats, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(LENGTH(CAST(lyrics_text AS BLOB))),0)
             FROM tracks WHERE lyrics_online=1 AND lyrics_text IS NOT NULL",
            [],
            |r| {
                Ok(LyricsCacheStats {
                    count: r.get::<_, i64>(0)? as u64,
                    bytes: r.get::<_, i64>(1)? as u64,
                })
            },
        )
        .map_err(|e| e.to_string())
    }

    /// 清除在線歌詞快取（唔掂編輯過嘅快取同中央 .lrc 檔）。
    /// 回傳清走咗幾多首。
    pub fn clear_online_lyrics_cache(&self) -> Result<u64, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let n = conn
            .execute(
                "UPDATE tracks SET lyrics_text=NULL, lyrics_online=0
                 WHERE lyrics_online=1 AND lyrics_text IS NOT NULL",
                [],
            )
            .map_err(|e| e.to_string())?;
        Ok(n as u64)
    }

    /// 清除單一首歌嘅在線歌詞快取（手動重新搜尋前硬清，v1.0.18）：
    /// 只清 lyrics_online=1 嗰份，編輯 / 新加 / 匯出嘅快取
    /// （lyrics_online=0）、中央 .lrc 檔同逐首偏移（lyrics_offset）
    /// 全部唔掂。回傳清走咗幾多列（0 或 1）。
    pub fn clear_online_lyrics_cache_for_song(&self, song_path: &str) -> Result<u64, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let n = conn
            .execute(
                "UPDATE tracks SET lyrics_text=NULL, lyrics_online=0
                 WHERE path=?1 AND lyrics_online=1 AND lyrics_text IS NOT NULL",
                params![song_path],
            )
            .map_err(|e| e.to_string())?;
        Ok(n as u64)
    }

    /// 逐首歌詞同步偏移（秒）：夾喺 ±120，0 就存 NULL（冇偏移）。
    /// 已移除出音樂庫嘅歌唔寫，免得建返一列令首歌復活。
    pub fn set_lyrics_offset(&self, song_path: &str, offset: f64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let excluded: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM excluded_paths WHERE path=?1)",
                params![song_path],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if excluded {
            return Ok(());
        }
        let clamped = offset.clamp(-120.0, 120.0);
        let value: Option<f64> = if clamped.abs() < 0.001 { None } else { Some(clamped) };
        conn.execute(
            "UPDATE tracks SET lyrics_offset=?2 WHERE path=?1",
            params![song_path, value],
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

    /// 清理某資料夾底下檔案已不存在嘅幽靈歌（只刪索引）。
    /// 只刪真係唔存在嘅檔案，離線磁碟成個 root 唔存在嗰陣
    /// scan_folder_cmd 已經報錯唔會行到呢度。
    pub fn prune_ghosts_under(&self, root: &std::path::Path) -> Result<usize, String> {
        let paths: Vec<String> = {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            let mut stmt = conn.prepare("SELECT path FROM tracks").map_err(|e| e.to_string())?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<_, _>>().map_err(|e| e.to_string())?;
            rows
        };
        // 放鎖先做檔案系統檢查：慢碟唔好塞住所有 DB 操作。
        let root_l = root.to_string_lossy().to_lowercase();
        let root_prefix = format!("{}\\", root_l.trim_end_matches('\\'));
        let ghosts: Vec<String> = paths.into_iter().filter(|path| {
            let real = crate::library::real_path_of(path);
            let p = std::path::Path::new(real);
            path.to_lowercase().starts_with(&root_prefix)
                && !p.is_file()
                && p.parent().map(|d| d.is_dir()).unwrap_or(false)
        }).collect();
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut removed = 0usize;
        for path in &ghosts {
            removed += tx.execute("DELETE FROM tracks WHERE path COLLATE NOCASE = ?1", params![path])
                .map_err(|e| e.to_string())?;
            // Keep playlist_tracks: if the file returns, membership returns with it.
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(removed)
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
            map.insert(k, serde_json::Value::String(v));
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

    /// 強制寫入/清除內嵌封面路徑（封面修復用）。upsert 嗰邊用
    /// COALESCE 保留舊值，爛封面路徑清唔走；修復驗證失敗嗰陣
    /// 要真係清走/換新，唔可以再俾舊值佔住。
    pub fn set_cover_path(&self, song_path: &str, cover_path: Option<&str>) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE tracks SET cover_path=?2 WHERE path=?1",
            params![song_path, cover_path],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 刪除一首歌的索引（不刪檔案），並同步清出所有播放清單。
    /// 同時記入 excluded_paths：首歌所屬資料夾通常仲登記喺 folders，
    /// 啟動 / refresh 嗰陣背景重掃會再見到個檔；冇呢個記錄，
    /// 重掃 upsert 就會將用戶清除咗嘅歌原封不動加返（單曲同
    /// 資料夾入面嘅歌都一樣）。用戶主動再加入嗰陣先清走記錄。
    pub fn delete_track(&self, path: &str) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let conn = conn.transaction().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT OR IGNORE INTO excluded_paths (path) VALUES (?1)",
            params![path],
        )
        .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM tracks WHERE path COLLATE NOCASE=?1", params![path])
            .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM playlist_tracks WHERE track_path COLLATE NOCASE = ?1",
            params![path],
        )
        .map_err(|e| e.to_string())?;
        conn.commit().map_err(|e| e.to_string())
    }

    /// 清空音樂庫索引與播放清單內的歌（不刪檔案、不刪播放清單定義）。
    /// 已加入的資料夾記錄一併清除——舊版唔刪 folders，啟動嗰陣背景
    /// 重掃已知資料夾會將啱啱清空嘅歌全部加返，重開後歌庫原封不動
    /// 咁返嚟，呢個就係「清空完重開又出現」嘅根因。
    pub fn clear_library(&self) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let conn = conn.transaction().map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM tracks", [])
            .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM playlist_tracks", [])
            .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM folders", [])
            .map_err(|e| e.to_string())?;
        // 排除記錄一併清走：清空係重新開始，之後用戶主動加入
        // 任何歌（包括之前逐首移除過嘅）都唔應該俾舊記錄擋住。
        conn.execute("DELETE FROM excluded_paths", [])
            .map_err(|e| e.to_string())?;
        conn.commit().map_err(|e| e.to_string())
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
            pinned_cover_thumb: None,
                lyrics_text: None,
                lyrics_online: None,
                lyrics_offset: None,
                added_at: None, cue_start_secs: None, cue_end_secs: None, cue_track_no: None,
            }], true).unwrap();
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
    fn cue_sync_playlist_insert_delete_collapse() {
        let dir = std::env::temp_dir().join("mp-test-store-cue-sync");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in(&dir).unwrap();
        let mk = |path: &str, no: Option<u32>| StoredTrack {
            path: path.into(), title: Some("T".into()), artist: None, album: None,
            duration_secs: None, folder: "D:\\Music".into(), sample_rate_hz: None,
            bit_depth: None, bitrate_kbps: None, cover_path: None, pinned_cover: None,
            pinned_cover_thumb: None,
            lyrics_text: None, lyrics_online: None, lyrics_offset: None,
            added_at: None, cue_start_secs: no.map(|_| 0.0), cue_end_secs: None, cue_track_no: no,
        };
        store.upsert_tracks(&[
            mk("D:\\Music\\album.flac#cue:1", Some(1)),
            mk("D:\\Music\\album.flac#cue:3", Some(3)),
            mk("D:\\Music\\other.flac", None),
        ], true).unwrap();
        store.save_playlists(&[StoredPlaylist {
            id: "p1".into(), name: "P".into(), custom_cover: None,
            track_paths: vec!["D:\\Music\\album.flac#cue:1".into(), "D:\\Music\\album.flac#cue:3".into(), "D:\\Music\\other.flac".into()],
        }]).unwrap();
        // cue 新增第 2 首：插喺清單第 1 首後面
        store.upsert_tracks(&[mk("D:\\Music\\album.flac#cue:2", Some(2))], false).unwrap();
        store.insert_playlist_cue_track(Some("D:\\Music\\album.flac#cue:1"), Some("D:\\Music\\album.flac#cue:3"), "D:\\Music\\album.flac#cue:2").unwrap();
        let pls = store.load_playlists().unwrap();
        assert_eq!(pls[0].track_paths, vec![
            "D:\\Music\\album.flac#cue:1", "D:\\Music\\album.flac#cue:2",
            "D:\\Music\\album.flac#cue:3", "D:\\Music\\other.flac"]);
        // cue 消失一首：音樂庫同清單都移除，唔寫 excluded
        store.delete_cue_tracks(&["D:\\Music\\album.flac#cue:3".into()]).unwrap();
        assert_eq!(store.load_tracks().unwrap().len(), 3);
        assert!(!store.excluded_paths().unwrap().contains("D:\\Music\\album.flac#cue:3"));
        assert_eq!(store.load_playlists().unwrap()[0].track_paths.len(), 3);
        // 成份 cue 消失：分曲對返整檔，清單去重只留一個整檔
        store.collapse_playlist_cue_tracks(
            &["D:\\Music\\album.flac#cue:1".into(), "D:\\Music\\album.flac#cue:2".into()],
            "D:\\Music\\album.flac").unwrap();
        assert_eq!(store.load_playlists().unwrap()[0].track_paths,
            vec!["D:\\Music\\album.flac", "D:\\Music\\other.flac"]);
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
            pinned_cover_thumb: None,
                lyrics_text: None,
                lyrics_online: None,
                lyrics_offset: None,
                added_at: None, cue_start_secs: None, cue_end_secs: None, cue_track_no: None,
            }], true).unwrap();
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
            pinned_cover_thumb: None,
            lyrics_text: None,
                lyrics_online: None,
                lyrics_offset: None,
            added_at, cue_start_secs: None, cue_end_secs: None, cue_track_no: None,
        };
        // 冇俾加入時間：首次入庫自動寫入而家時間（毫秒，> 0）。
        store.upsert_tracks(&[mk(None)], false).unwrap();
        let first = store.load_tracks().unwrap()[0].added_at;
        assert!(first.is_some() && first.unwrap() > 0);
        // 重掃（upsert 冇俾值）：加入時間唔可以被覆寫，
        // 否則背景重掃一次全部歌都會變成最近新增。
        store.upsert_tracks(&[mk(None)], false).unwrap();
        assert_eq!(store.load_tracks().unwrap()[0].added_at, first);
        // 重掃就算俾咗新時間都唔可以覆寫首次加入時間。
        store.upsert_tracks(&[mk(Some(9_999_999_999_999))], false).unwrap();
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
            pinned_cover_thumb: None,
                lyrics_text: None,
                lyrics_online: None,
                lyrics_offset: None,
                added_at: None, cue_start_secs: None, cue_end_secs: None, cue_track_no: None,
            }], true).unwrap();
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
            pinned_cover_thumb: None,
                lyrics_text: None,
                lyrics_online: None,
                lyrics_offset: None,
                added_at: None, cue_start_secs: None, cue_end_secs: None, cue_track_no: None,
            }], true).unwrap();
        assert_eq!(
            store.load_tracks().unwrap()[0].lyrics_text.as_deref(),
            Some("[00:01.00]hello\n")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removed_track_stays_removed_on_rescan_until_explicitly_readded() {
        let dir = std::env::temp_dir().join("mp-test-store-excluded");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in(&dir).unwrap();
        let mk = |path: &str| StoredTrack {
            path: path.into(),
            title: Some("Song".into()),
            artist: None,
            album: None,
            duration_secs: None,
            folder: "D:\\Music".into(),
            sample_rate_hz: None,
            bit_depth: None,
            bitrate_kbps: None,
            cover_path: None,
            pinned_cover: None,
            pinned_cover_thumb: None,
            lyrics_text: None,
                lyrics_online: None,
                lyrics_offset: None,
            added_at: None, cue_start_secs: None, cue_end_secs: None, cue_track_no: None,
        };
        let a = "D:\\Music\\a.flac";
        let b = "D:\\Music\\b.flac";
        store.add_folder("D:\\Music").unwrap();
        store.upsert_tracks(&[mk(a), mk(b)], true).unwrap();
        store
            .save_playlists(&[StoredPlaylist {
                id: "p1".into(),
                name: "P".into(),
                custom_cover: None,
                track_paths: vec![a.into(), b.into()],
            }])
            .unwrap();
        // 用戶喺全部歌曲移除 a：索引同播放清單都清走。
        store.delete_track(a).unwrap();
        assert_eq!(store.load_tracks().unwrap().len(), 1);
        assert_eq!(store.load_playlists().unwrap()[0].track_paths, vec![b.to_string()]);
        // 背景重掃已知資料夾（explicit=false）：a 唔可以復活。
        store.upsert_tracks(&[mk(a), mk(b)], false).unwrap();
        let paths: Vec<String> = store.load_tracks().unwrap().into_iter().map(|t| t.path).collect();
        assert_eq!(paths, vec![b.to_string()]);
        assert!(store.excluded_paths().unwrap().contains(a));
        // 寫歌詞快取都唔可以令已移除嘅歌復活。
        store.set_lyrics_cache(a, "[00:01.00]x\n").unwrap();
        assert_eq!(store.load_tracks().unwrap().len(), 1);
        // 用戶主動再加入（explicit=true）：a 返嚟，排除記錄清走。
        store.upsert_tracks(&[mk(a)], true).unwrap();
        assert_eq!(store.load_tracks().unwrap().len(), 2);
        assert!(!store.excluded_paths().unwrap().contains(a));
        // 清空音樂庫：排除記錄一併清走，之後主動加入唔受擋。
        store.delete_track(a).unwrap();
        store.clear_library().unwrap();
        assert_eq!(store.load_tracks().unwrap().len(), 0);
        assert_eq!(store.list_folders().unwrap().len(), 0);
        assert!(store.excluded_paths().unwrap().is_empty());
        store.upsert_tracks(&[mk(a), mk(b)], true).unwrap();
        assert_eq!(store.load_tracks().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn online_lyrics_cache_and_offset_per_song() {
        let dir = std::env::temp_dir().join("mp-test-store-online-lyrics");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in(&dir).unwrap();
        let a = "D:\\Music\\a.flac";
        let b = "D:\\Music\\b.flac";
        // 歌要先入庫先寫得入快取（update-only，唔建幽靈列）。
        let mk = |path: &str| StoredTrack {
            path: path.into(), title: Some("Song".into()), artist: None, album: None,
            duration_secs: None, folder: "D:\\Music".into(), sample_rate_hz: None,
            bit_depth: None, bitrate_kbps: None, cover_path: None, pinned_cover: None,
            pinned_cover_thumb: None,
            lyrics_text: None, lyrics_online: None, lyrics_offset: None, added_at: None, cue_start_secs: None, cue_end_secs: None, cue_track_no: None,
        };
        store.upsert_tracks(&[mk(a), mk(b)], true).unwrap();
        store.set_online_lyrics_cache(a, "[00:01.00]online\n").unwrap();
        let stats = store.online_lyrics_cache_stats().unwrap();
        assert_eq!(stats.count, 1);
        assert!(stats.bytes > 0);
        // 編輯過嘅快取唔可以俾在線快取覆蓋。
        store.set_lyrics_cache(b, "[00:01.00]edited\n").unwrap();
        store.set_online_lyrics_cache(b, "[00:02.00]online\n").unwrap();
        let tracks = store.load_tracks().unwrap();
        let tb = tracks.iter().find(|t| t.path == b).unwrap();
        assert_eq!(tb.lyrics_text.as_deref(), Some("[00:01.00]edited\n"));
        assert_eq!(tb.lyrics_online, Some(false));
        // 清除在線快取：只清 a，b 嘅編輯快取保留。
        assert_eq!(store.clear_online_lyrics_cache().unwrap(), 1);
        let tracks = store.load_tracks().unwrap();
        assert!(tracks.iter().find(|t| t.path == a).unwrap().lyrics_text.is_none());
        assert_eq!(
            tracks.iter().find(|t| t.path == b).unwrap().lyrics_text.as_deref(),
            Some("[00:01.00]edited\n")
        );
        // 逐首硬清在線快取（v1.0.18 手動重新搜尋）：只清嗰首嘅
        // 在線快取，編輯快取同偏移保留。
        store.set_online_lyrics_cache(a, "[00:03.00]online2\n").unwrap();
        store.set_lyrics_offset(a, 2.5).unwrap();
        assert_eq!(store.clear_online_lyrics_cache_for_song(a).unwrap(), 1);
        assert_eq!(store.clear_online_lyrics_cache_for_song(a).unwrap(), 0);
        assert_eq!(store.clear_online_lyrics_cache_for_song(b).unwrap(), 0);
        let tracks = store.load_tracks().unwrap();
        let ta = tracks.iter().find(|t| t.path == a).unwrap();
        assert!(ta.lyrics_text.is_none());
        assert_eq!(ta.lyrics_offset, Some(2.5));
        assert_eq!(
            tracks.iter().find(|t| t.path == b).unwrap().lyrics_text.as_deref(),
            Some("[00:01.00]edited\n")
        );
        // 逐首偏移：夾 ±120，0 存 NULL；舊有 ±30 內偏移照常保留。
        store.set_lyrics_offset(a, -45.0).unwrap();
        store.set_lyrics_offset(b, 999.0).unwrap();
        let tracks = store.load_tracks().unwrap();
        assert_eq!(tracks.iter().find(|t| t.path == a).unwrap().lyrics_offset, Some(-45.0));
        assert_eq!(tracks.iter().find(|t| t.path == b).unwrap().lyrics_offset, Some(120.0));
        store.set_lyrics_offset(a, 0.0).unwrap();
        let tracks = store.load_tracks().unwrap();
        assert!(tracks.iter().find(|t| t.path == a).unwrap().lyrics_offset.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn library_order_persists() {
        let dir = std::env::temp_dir().join("mp-test-store-library-order");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in(&dir).unwrap();
        let mk = |path: &str| StoredTrack {
            path: path.into(),
            title: None,
            artist: None,
            album: None,
            duration_secs: None,
            folder: "D:\\Music".into(),
            sample_rate_hz: None,
            bit_depth: None,
            bitrate_kbps: None,
            cover_path: None,
            pinned_cover: None,
            pinned_cover_thumb: None,
            lyrics_text: None,
            lyrics_online: None,
            lyrics_offset: None,
            added_at: None, cue_start_secs: None, cue_end_secs: None, cue_track_no: None,
        };
        let (a, b, c) = ("D:\\Music\\a.flac", "D:\\Music\\b.flac", "D:\\Music\\c.flac");
        store.upsert_tracks(&[mk(a), mk(b), mk(c)], true).unwrap();
        // 未排過：跟路徑次序。
        let paths: Vec<String> = store.load_tracks().unwrap().into_iter().map(|t| t.path).collect();
        assert_eq!(paths, vec![a.to_string(), b.to_string(), c.to_string()]);
        // 成組搬位後嘅次序寫入，重開庫都保留；重掃唔洗走。
        store
            .set_library_order(&[c.to_string(), a.to_string(), b.to_string()])
            .unwrap();
        store.upsert_tracks(&[mk(a), mk(b), mk(c)], false).unwrap();
        let paths: Vec<String> = store.load_tracks().unwrap().into_iter().map(|t| t.path).collect();
        assert_eq!(paths, vec![c.to_string(), a.to_string(), b.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
