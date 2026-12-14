//! Disk cache for audio/video source files (the original YouTube container, not the PCM).
//!
//! A cached track starts without yt-dlp (no 2-5 s lookup) and seeks instantly. Files are
//! downloaded in the background while the first play streams from the URL, or ahead of
//! time via /api/prefetch. Least recently used files are deleted above the size limit.
//!
//! Layout: `<dir>/a_<id>.media` (+ `.json` with the duration), `<dir>/v_<id>.media`.

use anyhow::{anyhow, bail, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::io::AsyncWriteExt;

use crate::ytdlp::StreamInfo;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Audio,
    Video,
}

impl Kind {
    fn prefix(self) -> &'static str {
        match self {
            Kind::Audio => "a",
            Kind::Video => "v",
        }
    }
    fn name(self) -> &'static str {
        match self {
            Kind::Audio => "audio",
            Kind::Video => "video",
        }
    }
    fn max_bytes(self) -> u64 {
        match self {
            Kind::Audio => 300 << 20,
            Kind::Video => 800 << 20,
        }
    }
}

pub struct MediaCache {
    dir: PathBuf,
    max_bytes: u64,
    inflight: Mutex<HashSet<(Kind, String)>>,
    /// audio of downloaded (offline) playlists: never removed to make room
    keep: Mutex<HashSet<String>>,
    http: reqwest::Client,
}

/// YouTube throttles single large requests; ranged requests of this size are served at full speed.
const RANGE_CHUNK: u64 = 10 << 20;

impl MediaCache {
    pub fn new(dir: PathBuf, max_mb: u64) -> Option<Arc<Self>> {
        if max_mb == 0 {
            return None;
        }
        if let Err(e) = std::fs::create_dir_all(&dir) {
            warn!("cache", "disabled, cannot create {}: {e}", dir.display());
            return None;
        }
        // leftovers of interrupted downloads
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                if e.path().extension().is_some_and(|x| x == "part") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .build()
            .ok()?;
        Some(Arc::new(Self { dir, max_bytes: max_mb << 20, inflight: Mutex::new(HashSet::new()), keep: Mutex::new(HashSet::new()), http }))
    }

    fn media_path(&self, kind: Kind, id: &str) -> PathBuf {
        self.dir.join(format!("{}_{id}.media", kind.prefix()))
    }

    /// Cached file + duration + title. Marks the file as recently used.
    pub fn get(&self, kind: Kind, id: &str) -> Option<(PathBuf, Option<f64>, Option<String>)> {
        let p = self.media_path(kind, id);
        let f = std::fs::File::options().append(true).open(&p).ok()?;
        let _ = f.set_modified(SystemTime::now());
        let meta = std::fs::read_to_string(p.with_extension("json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .unwrap_or_default();
        let duration = meta.get("duration").and_then(|d| d.as_f64());
        let title = meta.get("title").and_then(|d| d.as_str()).map(String::from);
        Some((p, duration, title))
    }

    /// Removes a broken cache entry.
    pub fn remove(&self, kind: Kind, id: &str) {
        let p = self.media_path(kind, id);
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(p.with_extension("json"));
    }

    pub fn has(&self, kind: Kind, id: &str) -> bool {
        self.media_path(kind, id).exists()
    }

    /// Sets the audio ids that are never removed (the tracks of downloaded playlists).
    pub fn set_keep(&self, ids: HashSet<String>) {
        *self.keep.lock().unwrap() = ids;
    }

    /// Bytes used by the kept files.
    pub fn kept_bytes(&self) -> u64 {
        let keep = self.keep.lock().unwrap().clone();
        keep.iter().filter_map(|id| std::fs::metadata(self.media_path(Kind::Audio, id)).ok()).map(|m| m.len()).sum()
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Downloads the stream into the cache in the background (once per id).
    pub fn spawn_download(self: &Arc<Self>, kind: Kind, id: &str, si: StreamInfo) {
        let me = self.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            let _ = me.fetch(kind, &id, si).await;
        });
    }

    /// Downloads the stream into the cache and waits for it. Ok(false): not cacheable (live,
    /// longer than 3 hours) or already cached / being downloaded.
    pub async fn fetch(self: &Arc<Self>, kind: Kind, id: &str, si: StreamInfo) -> Result<bool> {
        // livestreams (HLS manifests) and very long videos are not cached
        let live = si.url.contains(".m3u8") || si.url.contains("/manifest/");
        if live || si.duration.is_none_or(|d| d > 3.0 * 3600.0) || self.has(kind, id) {
            return Ok(false);
        }
        if !self.inflight.lock().unwrap().insert((kind, id.to_string())) {
            return Ok(false);
        }
        let me = self;
        let id = id.to_string();
        {
            let res = me.download(kind, &id, &si).await;
            me.inflight.lock().unwrap().remove(&(kind, id.clone()));
            match res {
                Ok(size) => {
                    let (used, removed) = me.evict();
                    good!(
                        "cache",
                        "saved {} of {} ({:.1} MB) - cache {:.0} of {} MB used{}",
                        kind.name(),
                        si.title.as_deref().map_or(id.clone(), |t| format!("\"{}\"", crate::log::short(t, 60))),
                        size as f64 / 1048576.0,
                        used as f64 / 1048576.0,
                        me.max_bytes >> 20,
                        if removed > 0 { format!(", {removed} old file(s) removed") } else { String::new() }
                    );
                }
                Err(e) => {
                    warn!("cache", "could not save {} of {id}: {e:#}", kind.name());
                    return Err(e);
                }
            }
        }
        Ok(true)
    }

    async fn download(&self, kind: Kind, id: &str, si: &StreamInfo) -> Result<u64> {
        let dst = self.media_path(kind, id);
        let part = dst.with_extension("part");
        let mut file = tokio::fs::File::create(&part).await?;
        let res: Result<u64> = async {
            let mut pos = 0u64;
            let mut total: Option<u64> = None;
            loop {
                let end = pos + RANGE_CHUNK - 1;
                let mut req = self.http.get(&si.url).header("range", format!("bytes={pos}-{end}"));
                for (k, v) in &si.headers {
                    req = req.header(k.as_str(), v.as_str());
                }
                let mut resp = req.send().await?.error_for_status()?;
                if total.is_none() {
                    total = resp
                        .headers()
                        .get("content-range")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.rsplit('/').next())
                        .and_then(|v| v.parse().ok());
                }
                let ranged = resp.status() == reqwest::StatusCode::PARTIAL_CONTENT;
                let before = pos;
                while let Some(chunk) = resp.chunk().await? {
                    file.write_all(&chunk).await?;
                    pos += chunk.len() as u64;
                    if pos > kind.max_bytes() {
                        bail!("file too large");
                    }
                }
                if pos == before {
                    bail!("empty response");
                }
                match total {
                    Some(t) if ranged && pos < t => continue,
                    _ => break,
                }
            }
            if let Some(t) = total {
                if pos != t {
                    return Err(anyhow!("incomplete download ({pos}/{t} bytes)"));
                }
            }
            file.flush().await?;
            Ok(pos)
        }
        .await;
        drop(file);
        match res {
            Ok(size) => {
                let meta = serde_json::json!({ "duration": si.duration, "title": si.title });
                tokio::fs::write(dst.with_extension("json"), meta.to_string()).await?;
                tokio::fs::rename(&part, &dst).await?;
                Ok(size)
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&part).await;
                Err(e)
            }
        }
    }

    /// Deletes least recently used files until the cache is below its limit.
    /// Returns (bytes used afterwards, files removed).
    fn evict(&self) -> (u64, usize) {
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return (0, 0) };
        let mut files: Vec<(SystemTime, u64, PathBuf)> = rd
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.extension()? != "media" {
                    return None;
                }
                let m = e.metadata().ok()?;
                Some((m.modified().ok()?, m.len(), p))
            })
            .collect();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        let mut removed = 0;
        files.sort_by_key(|f| f.0);
        let keep = self.keep.lock().unwrap().clone();
        for (_, size, p) in files {
            if total <= self.max_bytes {
                break;
            }
            let name = p.file_stem().and_then(|n| n.to_str()).unwrap_or("");
            if name.strip_prefix("a_").is_some_and(|id| keep.contains(id)) {
                continue;
            }
            let _ = std::fs::remove_file(&p);
            let _ = std::fs::remove_file(p.with_extension("json"));
            total -= size;
            removed += 1;
        }
        (total, removed)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}
