//! yt-dlp integration: search, URL/playlist resolving and stream info (cached).

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::process::Command;

use crate::link::{self, YtLink};
use crate::linkhop::{Converted, Linkhop};
use crate::Config;

#[derive(Serialize, Clone, Debug)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub author: String,
    pub duration: Option<f64>,
    /// start position from a link timestamp (?t=..), only for the linked video
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<f64>,
}

/// Result of /api/resolve
#[derive(Serialize, Clone, Debug)]
pub struct Resolved {
    /// "link" = recognised video/playlist link, "search" = search results
    pub kind: &'static str,
    pub results: Vec<Track>,
    /// for playlist links with &v=..: index (0-based) of the track to start with
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_index: Option<usize>,
    /// long music-service lists: the first tracks come at once, the rest with ?more=<token>
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more: Option<String>,
}

#[derive(Clone, Debug)]
pub struct StreamInfo {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub duration: Option<f64>,
    pub title: Option<String>,
}

pub struct YtDlp {
    cfg: Config,
    linkhop: Linkhop,
    innertube: crate::innertube::InnerTube,
    /// video id -> title, for readable log lines
    titles: Mutex<HashMap<String, String>>,
    /// "a:<id>" / "v:<id>" -> (valid until, info)
    stream_cache: Mutex<HashMap<String, (Instant, StreamInfo)>>,
    /// one yt-dlp stream lookup per video at a time (audio + video + prefetch share it)
    inflight: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// search / link results (query|limit -> (time, result))
    resolve_cache: Mutex<HashMap<String, (Instant, Resolved)>>,
}

/// One yt-dlp call yields both streams: video-only <=360p (H.264 preferred, decodes fastest)
/// + best audio. Livestreams / old videos without separate streams: a small muxed format.
const FORMAT: &str = "bv[height<=360][vcodec^=avc1]+ba/bv[height<=360]+ba/b[height<=480]/b";

/// How long a stream URL can be used: YouTube URLs carry their expiry (`expire=<unix>`).
fn url_ttl(url: &str) -> Duration {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    url.split(['?', '&'])
        .find_map(|p| p.strip_prefix("expire="))
        .and_then(|v| v.parse::<u64>().ok())
        .map(|exp| Duration::from_secs(exp.saturating_sub(now + 300).clamp(60, 5 * 3600)))
        .unwrap_or(Duration::from_secs(30 * 60))
}

fn stream_from(f: &Value, duration: Option<f64>, title: Option<String>) -> Option<StreamInfo> {
    let url = f.get("url")?.as_str()?.to_string();
    let headers = f
        .get("http_headers")
        .and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
        .unwrap_or_default();
    Some(StreamInfo { url, headers, duration, title })
}

/// (audio, video) streams of a yt-dlp result for FORMAT.
fn split_streams(v: &Value) -> Option<(StreamInfo, StreamInfo)> {
    let duration = v.get("duration").and_then(Value::as_f64);
    let title = v.get("title").and_then(Value::as_str).map(crate::cctext::cc_text);
    let none = |f: &Value, k: &str| f.get(k).and_then(Value::as_str) == Some("none");
    if let Some(fs) = v.get("requested_formats").and_then(Value::as_array) {
        let audio = fs.iter().find(|f| none(f, "vcodec")).and_then(|f| stream_from(f, duration, title.clone()));
        let video = fs.iter().find(|f| none(f, "acodec")).and_then(|f| stream_from(f, duration, title.clone()));
        if let (Some(a), Some(v)) = (audio, video) {
            return Some((a, v));
        }
    }
    let muxed = stream_from(v, duration, title)?;
    Some((muxed.clone(), muxed))
}

/// YouTube video IDs: 11 characters from [A-Za-z0-9_-]
pub fn valid_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn track_from(v: &Value) -> Option<Track> {
    let id = v.get("id")?.as_str()?.to_string();
    if !valid_id(&id) {
        return None;
    }
    let title = v.get("title").and_then(Value::as_str).unwrap_or("?").to_string();
    if title == "[Private video]" || title == "[Deleted video]" {
        return None;
    }
    let author = ["channel", "uploader", "artist"]
        .iter()
        .find_map(|k| v.get(*k).and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let duration = v.get("duration").and_then(Value::as_f64);
    let (title, author) = (crate::cctext::cc_text(&title), crate::cctext::cc_text(&author));
    Some(Track { id, title, author, duration, start: None })
}

impl YtDlp {
    pub fn new(cfg: Config) -> Self {
        Self {
            linkhop: Linkhop::new(cfg.linkhop.clone(), cfg.linkhop_key.clone()),
            innertube: crate::innertube::InnerTube::new(),
            titles: Mutex::new(HashMap::new()),
            cfg,
            stream_cache: Mutex::new(HashMap::new()),
            inflight: Mutex::new(HashMap::new()),
            resolve_cache: Mutex::new(HashMap::new()),
        }
    }

    /// Title of a video for log lines ("dQw4w9WgXcQ" if unknown).
    pub fn title(&self, id: &str) -> String {
        match self.titles.lock().unwrap().get(id) {
            Some(t) => format!("\"{}\"", crate::log::short(t, 60)),
            None => id.to_string(),
        }
    }

    /// The rest of a long music-service list (see Resolved::more).
    pub async fn resolve_more(&self, token: &str) -> Result<Resolved> {
        let (tracks, desc) = self.linkhop.more(token).await?;
        self.remember(&tracks);
        good!("link", "{desc}: {} more YouTube track(s)", tracks.len());
        Ok(Resolved { kind: "link", results: tracks, start_index: None, more: None })
    }

    pub fn remember_title(&self, id: &str, title: &str) {
        let mut t = self.titles.lock().unwrap();
        if t.len() > 5000 {
            t.clear();
        }
        t.insert(id.to_string(), title.to_string());
    }

    fn remember(&self, tracks: &[Track]) {
        for t in tracks {
            self.remember_title(&t.id, &t.title);
        }
    }

    async fn run_json(&self, args: &[&str]) -> Result<Value> {
        let mut cmd = Command::new(&self.cfg.ytdlp);
        cmd.args(["-J", "--no-warnings", "--ignore-config", "--no-progress"]);
        if let Some(c) = &self.cfg.cookies {
            cmd.arg("--cookies").arg(c);
        }
        cmd.args(self.cfg.ytdlp_args.iter());
        cmd.args(args);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(90), cmd.output())
            .await
            .map_err(|_| anyhow!("yt-dlp timed out"))?
            .context("failed to start yt-dlp (check CCYT_YTDLP)")?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let line = err.lines().rev().find(|l| l.contains("ERROR")).or(err.lines().last()).unwrap_or("");
            if err.contains("[PYI-") {
                bail!("yt-dlp could not unpack itself into /tmp (single-file build); reinstall the server");
            }
            bail!("yt-dlp: {}", line.trim());
        }
        serde_json::from_slice(&out.stdout).context("invalid yt-dlp JSON")
    }

    pub async fn search(&self, q: &str, limit: usize) -> Result<Vec<Track>> {
        if self.cfg.fast_search {
            match self.innertube.search(q, limit.clamp(1, 50)).await {
                Ok(t) if !t.is_empty() => return Ok(t),
                Ok(_) => {}
                Err(e) => warn!("search", "fast search failed ({e}), using yt-dlp"),
            }
        }
        let query = format!("ytsearch{}:{}", limit.clamp(1, 50), q);
        let v = self.run_json(&["--flat-playlist", "--", &query]).await?;
        Ok(entries(&v))
    }

    /// Search suggestions while typing (cached for 10 minutes).
    pub async fn suggest(&self, q: &str) -> Result<Vec<String>> {
        let key = format!("suggest|{}", q.to_lowercase());
        if let Some((t, r)) = self.resolve_cache.lock().unwrap().get(&key) {
            if t.elapsed() < Duration::from_secs(600) {
                return Ok(r.results.iter().map(|x| x.title.clone()).collect());
            }
        }
        let list = self.innertube.suggest(q).await?;
        let r = Resolved {
            kind: "suggest",
            results: list.iter().map(|s| Track { id: String::new(), title: s.clone(), author: String::new(), duration: None, start: None }).collect(),
            start_index: None,
            more: None,
        };
        let mut c = self.resolve_cache.lock().unwrap();
        if c.len() > 2000 {
            c.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(600));
        }
        c.insert(key, (Instant::now(), r));
        Ok(list)
    }

    /// Metadata of a single video.
    pub async fn video(&self, id: &str) -> Result<Track> {
        let url = format!("https://www.youtube.com/watch?v={id}");
        let v = self.run_json(&["--no-playlist", "--", &url]).await?;
        track_from(&v).ok_or_else(|| anyhow!("video is unavailable"))
    }

    /// Entries of a playlist. Mixes (RD...) only work together with a video id.
    async fn playlist(&self, link: &YtLink) -> Result<Vec<Track>> {
        let list = link.list.as_deref().unwrap_or_default();
        let url = match &link.video {
            Some(v) if list.starts_with("RD") => format!("https://www.youtube.com/watch?v={v}&list={list}"),
            _ => format!("https://www.youtube.com/playlist?list={list}"),
        };
        let v = self.run_json(&["--flat-playlist", "--playlist-end", "500", "--", &url]).await?;
        Ok(entries(&v))
    }

    /// Tracks related to a video (YouTube mix "RD<id>"), for autoplay. Excludes the video itself.
    pub async fn related(&self, id: &str, limit: usize) -> Result<Vec<Track>> {
        let url = format!("https://www.youtube.com/watch?v={id}&list=RD{id}");
        let end = (limit.clamp(1, 50) + 1).to_string();
        let v = self.run_json(&["--flat-playlist", "--playlist-end", &end, "--", &url]).await?;
        let res: Vec<Track> = entries(&v).into_iter().filter(|t| t.id != id).take(limit).collect();
        self.remember(&res);
        Ok(res)
    }

    /// Resolve a YouTube link (video, playlist, timestamp, ...) or a bare video id,
    /// otherwise treat the input as a search query.
    pub async fn resolve(&self, q: &str, limit: usize) -> Result<Resolved> {
        let q = q.trim();
        let key = format!("{limit}|{q}");
        let ttl = Duration::from_secs(600);
        if let Some((t, r)) = self.resolve_cache.lock().unwrap().get(&key) {
            if t.elapsed() < ttl {
                return Ok(r.clone());
            }
        }
        let r = self.resolve_uncached(q, limit).await?;
        self.remember(&r.results);
        if r.more.is_some() {
            return Ok(r);
        }
        let mut c = self.resolve_cache.lock().unwrap();
        c.retain(|_, (t, _)| t.elapsed() < ttl);
        if c.len() < 500 {
            c.insert(key, (Instant::now(), r.clone()));
        }
        Ok(r)
    }

    async fn resolve_uncached(&self, q: &str, limit: usize) -> Result<Resolved> {
        if let Some(link) = link::parse(q) {
            if link.list.is_some() {
                match self.playlist(&link).await {
                    Ok(mut tracks) if !tracks.is_empty() => {
                        let mut start_index =
                            link.video.as_ref().and_then(|v| tracks.iter().position(|t| &t.id == v));
                        if start_index.is_none() {
                            // linked video is not part of the (truncated) list -> play it first
                            if let Some(v) = &link.video {
                                if let Ok(t) = self.video(v).await {
                                    tracks.insert(0, t);
                                    start_index = Some(0);
                                }
                            }
                        }
                        if let (Some(i), Some(s)) = (start_index, link.start) {
                            tracks[i].start = Some(s);
                        }
                        return Ok(Resolved { kind: "link", results: tracks, start_index, more: None });
                    }
                    Err(e) if link.video.is_none() => return Err(e),
                    Ok(_) if link.video.is_none() => bail!("playlist is empty or private"),
                    _ => {} // playlist failed -> fall back to the single video
                }
            }
            if let Some(v) = &link.video {
                let mut t = self.video(v).await?;
                t.start = link.start.filter(|s| t.duration.is_none_or(|d| *s < d - 1.0));
                return Ok(Resolved { kind: "link", results: vec![t], start_index: None, more: None });
            }
        }
        if self.linkhop.enabled() && crate::linkhop::is_music_link(q) {
            let (conv, desc) = match self.linkhop.convert(q).await {
                Ok(x) => x,
                Err(e) => {
                    warn!("link", "{}: {e:#}", crate::log::short(q, 80));
                    return Err(e);
                }
            };
            let mut more = None;
            let tracks = match conv {
                Converted::Tracks(t) => t,
                Converted::Partial(t, token) => {
                    more = Some(token);
                    t
                }
                Converted::YouTube(url) => {
                    let v = self.run_json(&["--flat-playlist", "--playlist-end", "500", "--", &url]).await?;
                    entries(&v)
                }
            };
            if tracks.is_empty() {
                bail!("no playable tracks found");
            }
            good!("link", "{desc} -> {} YouTube track(s){}", tracks.len(), if more.is_some() { ", more follow" } else { "" });
            return Ok(Resolved { kind: "link", results: tracks, start_index: None, more });
        }
        if q.contains("://") {
            bail!("unsupported link (YouTube, Spotify, Deezer, Tidal, Apple Music, SoundCloud, Bandcamp)");
        }
        if valid_id(q) && q.bytes().any(|b| b.is_ascii_digit() || b == b'-' || b == b'_') {
            let t = self.video(q).await?;
            return Ok(Resolved { kind: "link", results: vec![t], start_index: None, more: None });
        }
        Ok(Resolved { kind: "search", results: self.search(q, limit).await?, start_index: None, more: None })
    }

    fn cached(&self, key: &str) -> Option<StreamInfo> {
        let c = self.stream_cache.lock().unwrap();
        c.get(key).filter(|(until, _)| Instant::now() < *until).map(|(_, si)| si.clone())
    }

    /// Direct stream URL + headers: best audio, or (`video`) the <=360p video-only stream for
    /// monitor playback. One yt-dlp call caches both, until the URL expires.
    pub async fn stream_info(&self, id: &str, fresh: bool, video: bool) -> Result<StreamInfo> {
        let key = format!("{}:{id}", if video { "v" } else { "a" });
        if !fresh {
            if let Some(si) = self.cached(&key) {
                return Ok(si);
            }
        }
        let lock = self.inflight.lock().unwrap().entry(id.to_string()).or_default().clone();
        let started = Instant::now();
        let _guard = lock.lock().await;
        // someone else looked it up while we waited
        if !fresh || started.elapsed() > Duration::from_millis(50) {
            if let Some(si) = self.cached(&key) {
                return Ok(si);
            }
        }
        let url = format!("https://www.youtube.com/watch?v={id}");
        let res = self.run_json(&["-f", FORMAT, "--no-playlist", "--", &url]).await;
        self.inflight.lock().unwrap().remove(id);
        let (a, v) = split_streams(&res?).ok_or_else(|| anyhow!("no playable stream found"))?;
        if let Some(t) = &a.title {
            self.remember_title(id, t);
        }
        let mut cache = self.stream_cache.lock().unwrap();
        let now = Instant::now();
        cache.retain(|_, (until, _)| now < *until);
        cache.insert(format!("a:{id}"), (now + url_ttl(&a.url), a.clone()));
        cache.insert(format!("v:{id}"), (now + url_ttl(&v.url), v.clone()));
        Ok(if video { v } else { a })
    }

    pub fn forget(&self, id: &str) {
        let mut cache = self.stream_cache.lock().unwrap();
        cache.remove(&format!("a:{id}"));
        cache.remove(&format!("v:{id}"));
    }
}

fn entries(v: &Value) -> Vec<Track> {
    v.get("entries")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(track_from).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn streams_and_ttl() {
        let v = json!({"duration": 10.0, "requested_formats": [
            {"url": "https://x/v?expire=1", "vcodec": "avc1", "acodec": "none"},
            {"url": "https://x/a", "vcodec": "none", "acodec": "opus", "http_headers": {"User-Agent": "u"}}]});
        let (a, vi) = split_streams(&v).unwrap();
        assert_eq!((a.url.as_str(), vi.url.as_str()), ("https://x/a", "https://x/v?expire=1"));
        assert_eq!(a.headers, vec![("User-Agent".to_string(), "u".to_string())]);
        let (a, vi) = split_streams(&json!({"url": "https://x/m", "duration": 5.0})).unwrap();
        assert_eq!((a.url, vi.url, a.duration), ("https://x/m".to_string(), "https://x/m".to_string(), Some(5.0)));
        assert_eq!(url_ttl("https://x/v?expire=1"), Duration::from_secs(60)); // long expired -> minimum
        let soon = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 6 * 3600;
        assert_eq!(url_ttl(&format!("https://x/?a=b&expire={soon}&c=d")), Duration::from_secs(5 * 3600));
        assert_eq!(url_ttl("https://x/"), Duration::from_secs(1800));
    }
}
