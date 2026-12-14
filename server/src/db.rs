//! SQLite database (`ccyt.db` next to web.json, or CCYT_DB_FILE) for data that must survive
//! restarts and is not in web.json / playlists.json: still video results, history, the last
//! player state of each computer, passwords and passkeys.
//!
//! The server never fails because of the database: if it cannot be opened, a warning is
//! logged and every method does nothing (reads return nothing).

use rusqlite::Connection;
use std::path::Path;
use std::sync::Mutex;

pub struct Db {
    conn: Option<Mutex<Connection>>,
}

impl Db {
    pub fn open(path: &Path) -> Db {
        let res = Connection::open(path).and_then(|c| {
            c.execute_batch(
                "PRAGMA journal_mode = WAL;
                 PRAGMA synchronous = NORMAL;
                 CREATE TABLE IF NOT EXISTS video (id TEXT PRIMARY KEY, still INTEGER NOT NULL, checked INTEGER NOT NULL);",
            )?;
            Ok(c)
        });
        match res {
            Ok(c) => Db { conn: Some(Mutex::new(c)) },
            Err(e) => {
                warn!("db", "cannot open {}: {e} - history, player state, still videos and passwords are not saved", path.display());
                Db { conn: None }
            }
        }
    }

    /// Runs `f` with the connection; logs SQL errors. None without a database.
    fn with<T>(&self, what: &str, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Option<T> {
        let c = self.conn.as_ref()?.lock().unwrap_or_else(|e| e.into_inner());
        match f(&c) {
            Ok(v) => Some(v),
            Err(e) => {
                warn!("db", "{what}: {e}");
                None
            }
        }
    }

    /// Some(true): the video is one still picture; Some(false): it moves; None: not checked yet.
    pub fn video_static(&self, id: &str) -> Option<bool> {
        use rusqlite::OptionalExtension;
        self.with("read video", |c| {
            c.query_row("SELECT still FROM video WHERE id = ?1", [id], |r| r.get::<_, i64>(0)).optional()
        })
        .flatten()
        .map(|v| v != 0)
    }

    pub fn set_video_static(&self, id: &str, still: bool) {
        self.with("save video", |c| {
            c.execute(
                "INSERT INTO video (id, still, checked) VALUES (?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET still = excluded.still, checked = excluded.checked",
                rusqlite::params![id, still as i64, crate::playlists::now_unix() as i64],
            )
        });
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A fresh database file in the temp directory (removed when dropped).
    pub struct TempDb(pub std::path::PathBuf);
    impl TempDb {
        pub fn new(tag: &str) -> TempDb {
            let p = std::env::temp_dir().join(format!("ccyt-test-{tag}-{}-{}.db", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
            let _ = std::fs::remove_file(&p);
            TempDb(p)
        }
    }
    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn video_static_roundtrip() {
        let t = TempDb::new("video");
        {
            let db = Db::open(&t.0);
            db.set_video_static("abcdefghijk", true);
            db.set_video_static("moving00000", false);
        }
        let db = Db::open(&t.0);
        assert_eq!(db.video_static("abcdefghijk"), Some(true));
        assert_eq!(db.video_static("moving00000"), Some(false));
        assert_eq!(db.video_static("unknown0000"), None);
    }

    #[test]
    fn missing_directory_is_a_no_op() {
        let db = Db::open(Path::new("/nonexistent-dir-ccyt/x/ccyt.db"));
        db.set_video_static("abcdefghijk", true);
        assert_eq!(db.video_static("abcdefghijk"), None);
    }
}
