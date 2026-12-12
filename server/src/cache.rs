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
            eprintln!("[cache] disabled, cannot create {}: {e}", dir.display());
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
        Some(Arc::new(Self { dir, max_bytes: max_mb << 20, inflight: Mutex::new(HashSet::new()), http }))
    }

    fn media_path(&self, kind: Kind, id: &str) -> PathBuf {
        self.dir.join(format!("{}_{id}.media", kind.prefix()))
    }

    /// Cached file + duration. Marks the file as recently used.
    pub fn get(&self, kind: Kind, id: &str) -> Option<(PathBuf, Option<f64>)> {
        let p = self.media_path(kind, id);
        let f = std::fs::File::options().append(true).open(&p).ok()?;
        let _ = f.set_modified(SystemTime::now());
        let duration = std::fs::read_to_string(p.with_extension("json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| v.get("duration").and_then(|d| d.as_f64()));
        Some((p, duration))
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

    /// Downloads the stream into the cache in the background (once per id).
    pub fn spawn_download(self: &Arc<Self>, kind: Kind, id: &str, si: StreamInfo) {
        // livestreams (HLS manifests) and very long videos are not cached
        let live = si.url.contains(".m3u8") || si.url.contains("/manifest/");
        if live || si.duration.map_or(true, |d| d > 3.0 * 3600.0) || self.has(kind, id) {
            return;
        }
        if !self.inflight.lock().unwrap().insert((kind, id.to_string())) {
            return;
        }
        let me = self.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            let res = me.download(kind, &id, &si).await;
            me.inflight.lock().unwrap().remove(&(kind, id.clone()));
            match res {
                Ok(size) => {
                    eprintln!("[cache] stored {}_{id} ({:.1} MB)", kind.prefix(), size as f64 / 1048576.0);
                    me.evict();
                }
                Err(e) => eprintln!("[cache] download of {}_{id} failed: {e:#}", kind.prefix()),
            }
        });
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
                let meta = serde_json::json!({ "duration": si.duration });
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
    fn evict(&self) {
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return };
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
        if total <= self.max_bytes {
            return;
        }
        files.sort_by_key(|f| f.0);
        for (_, size, p) in files {
            if total <= self.max_bytes {
                break;
            }
            let _ = std::fs::remove_file(&p);
            let _ = std::fs::remove_file(p.with_extension("json"));
            total -= size;
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}
