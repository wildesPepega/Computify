//! yt-dlp integration: search, URL/playlist resolving and stream info (cached).

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::process::Command;

use crate::link::{self, YtLink};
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
#[derive(Serialize, Debug)]
pub struct Resolved {
    /// "link" = recognised video/playlist link, "search" = search results
    pub kind: &'static str,
    pub results: Vec<Track>,
    /// for playlist links with &v=..: index (0-based) of the track to start with
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_index: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct StreamInfo {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub duration: Option<f64>,
}

pub struct YtDlp {
    cfg: Config,
    stream_cache: Mutex<HashMap<String, (Instant, StreamInfo)>>,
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
        Self { cfg, stream_cache: Mutex::new(HashMap::new()) }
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
        let query = format!("ytsearch{}:{}", limit.clamp(1, 50), q);
        let v = self.run_json(&["--flat-playlist", "--", &query]).await?;
        Ok(entries(&v))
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
        Ok(entries(&v).into_iter().filter(|t| t.id != id).take(limit).collect())
    }

    /// Resolve a YouTube link (video, playlist, timestamp, ...) or a bare video id,
    /// otherwise treat the input as a search query.
    pub async fn resolve(&self, q: &str, limit: usize) -> Result<Resolved> {
        let q = q.trim();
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
                        return Ok(Resolved { kind: "link", results: tracks, start_index });
                    }
                    Err(e) if link.video.is_none() => return Err(e),
                    Ok(_) if link.video.is_none() => bail!("playlist is empty or private"),
                    _ => {} // playlist failed -> fall back to the single video
                }
            }
            if let Some(v) = &link.video {
                let mut t = self.video(v).await?;
                t.start = link.start.filter(|s| t.duration.map_or(true, |d| *s < d - 1.0));
                return Ok(Resolved { kind: "link", results: vec![t], start_index: None });
            }
        }
        if q.contains("://") {
            bail!("unsupported link (only YouTube videos and playlists)");
        }
        if valid_id(q) && q.bytes().any(|b| b.is_ascii_digit() || b == b'-' || b == b'_') {
            let t = self.video(q).await?;
            return Ok(Resolved { kind: "link", results: vec![t], start_index: None });
        }
        Ok(Resolved { kind: "search", results: self.search(q, limit).await?, start_index: None })
    }

    /// Direct audio URL (bestaudio) + headers. Cached (YouTube URLs expire after ~6 h).
    /// `video`: low-resolution video-only stream (for monitor playback) instead of audio.
    pub async fn stream_info(&self, id: &str, fresh: bool, video: bool) -> Result<StreamInfo> {
        let ttl = Duration::from_secs(30 * 60);
        let key = if video { format!("v:{id}") } else { id.to_string() };
        if !fresh {
            if let Some((t, si)) = self.stream_cache.lock().unwrap().get(&key) {
                if t.elapsed() < ttl {
                    return Ok(si.clone());
                }
            }
        }
        let url = format!("https://www.youtube.com/watch?v={id}");
        // monitors show at most ~330x240 sub-pixels: 360p is plenty, H.264 decodes fastest
        let format = if video {
            "bestvideo[height<=360][vcodec^=avc1]/bestvideo[height<=360]/best[height<=360]/worstvideo/worst"
        } else {
            // livestreams have no audio-only formats: take a small muxed one instead of 1080p
            "bestaudio/best[height<=480]/best"
        };
        let v = self.run_json(&["-f", format, "--no-playlist", "--", &url]).await?;
        let stream_url = v
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!(if video { "no video stream found" } else { "no audio stream found" }))?
            .to_string();
        let headers = v
            .get("http_headers")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let si = StreamInfo { url: stream_url, headers, duration: v.get("duration").and_then(Value::as_f64) };
        let mut cache = self.stream_cache.lock().unwrap();
        cache.retain(|_, (t, _)| t.elapsed() < ttl);
        cache.insert(key, (Instant::now(), si.clone()));
        Ok(si)
    }

    pub fn forget(&self, id: &str) {
        let mut cache = self.stream_cache.lock().unwrap();
        cache.remove(id);
        cache.remove(&format!("v:{id}"));
    }
}

fn entries(v: &Value) -> Vec<Track> {
    v.get("entries")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(track_from).collect())
        .unwrap_or_default()
}
