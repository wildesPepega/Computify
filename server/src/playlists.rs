//! Saved playlists (and each player's Favorites), stored in playlists.json next to web.json.
//!
//! Visibility: the owner, server admins, everyone ("public") or the members of one group
//! ("g:<id>"). Members of that group may also add, remove and move tracks; only the owner
//! (and admins) rename, share or delete. Ids are 16 random hex digits: a computer that was
//! given an id (an alarm) may load that playlist.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

pub const MAX_TRACKS: usize = 1000;
pub const MAX_OWN: usize = 200;
pub const MAX_ALL: usize = 5000;

#[derive(Clone, Debug, PartialEq)]
pub struct PTrack {
    pub id: String,
    pub title: String,
    pub author: String,
    pub duration: Option<f64>,
}

impl PTrack {
    pub fn from_value(t: &Value) -> Option<PTrack> {
        let id = t.get("id")?.as_str().filter(|x| crate::ytdlp::valid_id(x))?;
        let text = |k: &str| crate::cctext::cc_text(t.get(k).and_then(Value::as_str).unwrap_or("")).chars().take(200).collect();
        Some(PTrack { id: id.into(), title: text("title"), author: text("author"), duration: t.get("duration").and_then(Value::as_f64) })
    }
    pub fn json(&self) -> Value {
        json!({"id": self.id, "title": self.title, "author": self.author, "duration": self.duration})
    }
}

#[derive(Clone, Debug)]
pub struct Playlist {
    pub name: String,
    pub owner: String,
    /// "private" | "public" | "g:<group id>"
    pub share: String,
    /// the owner's Favorites
    pub fav: bool,
    pub tracks: Vec<PTrack>,
    pub updated: u64,
    /// downloaded: every track is kept in the server cache
    pub offline: bool,
}

impl Playlist {
    pub fn is_owner(&self, p: &str) -> bool {
        self.owner.eq_ignore_ascii_case(p)
    }
    pub fn duration(&self) -> f64 {
        self.tracks.iter().filter_map(|t| t.duration).sum()
    }
    pub fn summary(&self, id: &str) -> Value {
        json!({"id": id, "name": self.name, "owner": self.owner, "share": self.share, "fav": self.fav,
               "count": self.tracks.len(), "duration": self.duration(), "updated": self.updated, "offline": self.offline,
               "cover": self.tracks.first().map(|t| t.id.as_str())})
    }
}

pub struct Playlists {
    file: PathBuf,
    pub map: Mutex<HashMap<String, Playlist>>,
    save_lock: Mutex<()>,
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Playlists {
    pub fn new(file: PathBuf) -> Self {
        let mut map = HashMap::new();
        if let Some(m) = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.get("playlists").and_then(Value::as_object).cloned())
        {
            for (id, p) in m {
                let text = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                let tracks = p
                    .get("tracks")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(PTrack::from_value).take(MAX_TRACKS).collect())
                    .unwrap_or_default();
                let share = Some(text("share")).filter(|s| !s.is_empty()).unwrap_or_else(|| "private".into());
                map.insert(
                    id,
                    Playlist {
                        name: text("name"),
                        owner: text("owner"),
                        share,
                        fav: p.get("fav").and_then(Value::as_bool) == Some(true),
                        tracks,
                        updated: p.get("updated").and_then(Value::as_u64).unwrap_or(0),
                        offline: p.get("offline").and_then(Value::as_bool) == Some(true),
                    },
                );
            }
        }
        Self { file, map: Mutex::new(map), save_lock: Mutex::new(()) }
    }

    pub fn save(&self) {
        let _g = self.save_lock.lock().unwrap();
        let all: serde_json::Map<String, Value> = self
            .map
            .lock()
            .unwrap()
            .iter()
            .map(|(id, p)| {
                let tracks: Vec<Value> = p.tracks.iter().map(PTrack::json).collect();
                (id.clone(), json!({"name": p.name, "owner": p.owner, "share": p.share, "fav": p.fav,
                                    "tracks": tracks, "updated": p.updated, "offline": p.offline}))
            })
            .collect();
        let tmp = self.file.with_extension("tmp");
        if let Err(e) = std::fs::write(&tmp, json!({ "playlists": all }).to_string()).and_then(|_| std::fs::rename(&tmp, &self.file)) {
            fail!("web", "cannot save {}: {e}", self.file.display());
        }
    }
}

/// Moves element `from` to position `to`.
pub fn move_item<T>(v: &mut Vec<T>, from: usize, to: usize) -> bool {
    if from >= v.len() || to >= v.len() {
        return false;
    }
    let x = v.remove(from);
    v.insert(to, x);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_and_moves() {
        let t = PTrack::from_value(&json!({"id": "dQw4w9WgXcQ", "title": "Кино", "duration": 3.5})).unwrap();
        assert_eq!(t.title, "Kino");
        assert!(PTrack::from_value(&json!({"id": "nope"})).is_none());
        let mut v = vec![1, 2, 3, 4];
        assert!(move_item(&mut v, 0, 3));
        assert_eq!(v, vec![2, 3, 4, 1]);
        assert!(move_item(&mut v, 3, 1));
        assert_eq!(v, vec![2, 1, 3, 4]);
        assert!(!move_item(&mut v, 4, 0));
    }
}
