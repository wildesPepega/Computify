//! SQLite database (`ccyt.db` next to web.json, or CCYT_DB_FILE) for data that must survive
//! restarts and is not in web.json / playlists.json: still video results, history, the last
//! player state of each computer, passwords and passkeys.
//!
//! The server never fails because of the database: if it cannot be opened, a warning is
//! logged and every method does nothing (reads return nothing).

use rusqlite::Connection;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::Mutex;

use crate::passkey::StoredPasskey;

pub struct Db {
    conn: Option<Mutex<Connection>>,
}

impl Db {
    pub fn open(path: &Path) -> Db {
        let res = Connection::open(path).and_then(|c| {
            c.execute_batch(
                "PRAGMA journal_mode = WAL;
                 PRAGMA synchronous = NORMAL;
                 CREATE TABLE IF NOT EXISTS video (id TEXT PRIMARY KEY, still INTEGER NOT NULL, checked INTEGER NOT NULL);
                 CREATE TABLE IF NOT EXISTS history (n INTEGER PRIMARY KEY AUTOINCREMENT, cid TEXT NOT NULL, entry TEXT NOT NULL);
                 CREATE INDEX IF NOT EXISTS history_cid ON history (cid, n);
                 CREATE TABLE IF NOT EXISTS player (cid TEXT PRIMARY KEY, state TEXT NOT NULL, saved INTEGER NOT NULL);
                 CREATE TABLE IF NOT EXISTS password (player TEXT PRIMARY KEY, name TEXT NOT NULL, hash TEXT NOT NULL, changed INTEGER NOT NULL);
                 CREATE TABLE IF NOT EXISTS passkey (cred BLOB PRIMARY KEY, player TEXT NOT NULL, name TEXT NOT NULL, alg INTEGER NOT NULL,
                   key BLOB NOT NULL, counter INTEGER NOT NULL, created INTEGER NOT NULL, used INTEGER NOT NULL);",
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

    /// History of every computer: the newest 100 entries per computer, oldest first.
    pub fn history_load(&self) -> HashMap<String, VecDeque<Value>> {
        let rows = self
            .with("read history", |c| {
                let mut st = c.prepare("SELECT cid, entry FROM history ORDER BY n")?;
                let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap_or_default();
        let mut out: HashMap<String, VecDeque<Value>> = HashMap::new();
        for (cid, entry) in rows {
            if let Ok(v) = serde_json::from_str(&entry) {
                out.entry(cid).or_default().push_back(v);
            }
        }
        out
    }

    /// Adds a history entry and keeps the newest 100 of that computer.
    pub fn history_add(&self, cid: &str, entry: &Value) {
        self.with("save history", |c| {
            c.execute("INSERT INTO history (cid, entry) VALUES (?1, ?2)", rusqlite::params![cid, entry.to_string()])?;
            c.execute(
                "DELETE FROM history WHERE cid = ?1 AND n NOT IN (SELECT n FROM history WHERE cid = ?1 ORDER BY n DESC LIMIT 100)",
                [cid],
            )
        });
    }

    /// Saves the last player state of a computer (queue, idx, pos, playing, shuffle, ...).
    pub fn state_save(&self, cid: &str, state: &Value) {
        self.with("save player state", |c| {
            c.execute(
                "INSERT INTO player (cid, state, saved) VALUES (?1, ?2, ?3)
                 ON CONFLICT(cid) DO UPDATE SET state = excluded.state, saved = excluded.saved",
                rusqlite::params![cid, state.to_string(), crate::playlists::now_unix() as i64],
            )
        });
    }

    pub fn state_get(&self, cid: &str) -> Option<Value> {
        use rusqlite::OptionalExtension;
        self.with("read player state", |c| {
            c.query_row("SELECT state FROM player WHERE cid = ?1", [cid], |r| r.get::<_, String>(0)).optional()
        })
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok())
    }

    /// The player's name as written when the password was set, and the password hash
    /// (Argon2id, PHC string). The name is matched in any case.
    pub fn pw_hash(&self, player: &str) -> Option<(String, String)> {
        use rusqlite::OptionalExtension;
        self.with("read password", |c| {
            c.query_row("SELECT name, hash FROM password WHERE player = ?1", [player.to_ascii_lowercase()], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .optional()
        })
        .flatten()
    }

    /// Sets (Some) or removes (None) the password of a player.
    pub fn set_pw_hash(&self, player: &str, hash: Option<&str>) {
        let p = player.to_ascii_lowercase();
        self.with("save password", |c| match hash {
            Some(h) => c.execute(
                "INSERT INTO password (player, name, hash, changed) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(player) DO UPDATE SET name = excluded.name, hash = excluded.hash, changed = excluded.changed",
                rusqlite::params![p, player, h, crate::playlists::now_unix() as i64],
            ),
            None => c.execute("DELETE FROM password WHERE player = ?1", [p]),
        });
    }

    pub fn pk_add(&self, pk: &StoredPasskey) {
        self.with("save passkey", |c| {
            c.execute(
                "INSERT OR REPLACE INTO passkey (cred, player, name, alg, key, counter, created, used) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![pk.cred_id, pk.player, pk.name, pk.alg, pk.key, pk.counter, pk.created as i64, pk.used as i64],
            )
        });
    }

    fn pk_row(r: &rusqlite::Row) -> rusqlite::Result<StoredPasskey> {
        Ok(StoredPasskey {
            cred_id: r.get(0)?,
            player: r.get(1)?,
            name: r.get(2)?,
            alg: r.get(3)?,
            key: r.get(4)?,
            counter: r.get(5)?,
            created: r.get::<_, i64>(6)? as u64,
            used: r.get::<_, i64>(7)? as u64,
        })
    }

    pub fn pk_list(&self, player: &str) -> Vec<StoredPasskey> {
        self.with("read passkeys", |c| {
            let mut st = c.prepare(
                "SELECT cred, player, name, alg, key, counter, created, used FROM passkey WHERE lower(player) = ?1 ORDER BY created",
            )?;
            let rows = st.query_map([player.to_ascii_lowercase()], Self::pk_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap_or_default()
    }

    pub fn pk_get(&self, cred_id: &[u8]) -> Option<StoredPasskey> {
        use rusqlite::OptionalExtension;
        self.with("read passkey", |c| {
            c.query_row(
                "SELECT cred, player, name, alg, key, counter, created, used FROM passkey WHERE cred = ?1",
                [cred_id],
                Self::pk_row,
            )
            .optional()
        })
        .flatten()
    }

    /// After a sign-in: new counter and "last used" time.
    pub fn pk_touch(&self, cred_id: &[u8], counter: u32) {
        self.with("update passkey", |c| {
            c.execute(
                "UPDATE passkey SET counter = ?2, used = ?3 WHERE cred = ?1",
                rusqlite::params![cred_id, counter, crate::playlists::now_unix() as i64],
            )
        });
    }

    /// Removes a passkey of this player; false if there was none.
    pub fn pk_remove(&self, player: &str, cred_id: &[u8]) -> bool {
        self.with("remove passkey", |c| {
            c.execute("DELETE FROM passkey WHERE cred = ?1 AND lower(player) = ?2", rusqlite::params![cred_id, player.to_ascii_lowercase()])
        })
        .unwrap_or(0)
            > 0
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
    fn history_trim_and_order() {
        let t = TempDb::new("history");
        {
            let db = Db::open(&t.0);
            for i in 0..105 {
                db.history_add("a", &serde_json::json!({"id": format!("a{i}"), "t": i}));
            }
            for i in 0..3 {
                db.history_add("b", &serde_json::json!({"id": format!("b{i}"), "t": i}));
            }
        }
        let h = Db::open(&t.0).history_load();
        let a = &h["a"];
        assert_eq!(a.len(), 100);
        assert_eq!(a.front().unwrap()["id"], "a5");
        assert_eq!(a.back().unwrap()["id"], "a104");
        assert_eq!(h["b"].len(), 3);
        assert_eq!(h["b"].back().unwrap()["id"], "b2");
    }

    #[test]
    fn state_roundtrip() {
        let t = TempDb::new("state");
        let s1 = serde_json::json!({"queue": [{"id": "abcdefghijk", "title": "T"}], "idx": 1, "pos": 42.5, "playing": true, "shuffle": true});
        let s2 = serde_json::json!({"queue": [], "idx": 1, "pos": 0.0, "playing": false});
        {
            let db = Db::open(&t.0);
            db.state_save("pc1", &s1);
        }
        let db = Db::open(&t.0);
        assert_eq!(db.state_get("pc1"), Some(s1));
        assert_eq!(db.state_get("pc2"), None);
        db.state_save("pc1", &s2);
        assert_eq!(db.state_get("pc1"), Some(s2));
    }

    #[test]
    fn passwords_by_name_any_case() {
        let t = TempDb::new("pw");
        let db = Db::open(&t.0);
        assert_eq!(db.pw_hash("Steve"), None);
        db.set_pw_hash("Steve", Some("$argon2id$hash1"));
        assert_eq!(db.pw_hash("steve"), Some(("Steve".to_string(), "$argon2id$hash1".to_string())));
        db.set_pw_hash("Steve", Some("$argon2id$hash2"));
        assert_eq!(db.pw_hash("STEVE").map(|x| x.1), Some("$argon2id$hash2".to_string()));
        db.set_pw_hash("Steve", None);
        assert_eq!(db.pw_hash("Steve"), None);
    }

    #[test]
    fn passkeys_add_list_touch_remove() {
        let t = TempDb::new("pk");
        let db = Db::open(&t.0);
        let pk = |id: &[u8], player: &str| StoredPasskey {
            cred_id: id.to_vec(), player: player.into(), name: "Phone".into(), alg: -7, key: vec![1, 2, 3], counter: 0, created: 100, used: 0,
        };
        db.pk_add(&pk(b"one", "Steve"));
        db.pk_add(&pk(b"two", "Steve"));
        db.pk_add(&pk(b"alex", "Alex"));
        assert_eq!(db.pk_list("steve").len(), 2);
        assert_eq!(db.pk_get(b"one"), Some(pk(b"one", "Steve")));
        db.pk_touch(b"one", 5);
        let one = db.pk_get(b"one").unwrap();
        assert_eq!(one.counter, 5);
        assert!(one.used > 0);
        assert!(!db.pk_remove("Steve", b"alex"), "only own passkeys can be removed");
        assert!(db.pk_remove("steve", b"two"));
        assert_eq!(db.pk_list("Steve").len(), 1);
        assert_eq!(db.pk_get(b"two"), None);
    }

    #[test]
    fn missing_directory_is_a_no_op() {
        let db = Db::open(Path::new("/nonexistent-dir-ccyt/x/ccyt.db"));
        db.set_video_static("abcdefghijk", true);
        assert_eq!(db.video_static("abcdefghijk"), None);
    }
}
