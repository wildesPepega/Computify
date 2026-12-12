//! yt-dlp integration: search, URL/playlist resolving and stream info (cached).

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::process::Command;

use crate::Config;

#[derive(Serialize, Clone, Debug)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub author: String,
    pub duration: Option<f64>,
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
    Some(Track { id, title, author, duration })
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
            bail!("yt-dlp: {}", line.trim());
        }
        serde_json::from_slice(&out.stdout).context("invalid yt-dlp JSON")
    }

    pub async fn search(&self, q: &str, limit: usize) -> Result<Vec<Track>> {
        let query = format!("ytsearch{}:{}", limit.clamp(1, 50), q);
        let v = self.run_json(&["--flat-playlist", "--", &query]).await?;
        Ok(entries(&v))
    }

    /// Resolve a URL (video or playlist), otherwise treat the input as a search query.
    pub async fn resolve(&self, q: &str, limit: usize) -> Result<Vec<Track>> {
        let q = q.trim();
        if q.starts_with("http://") || q.starts_with("https://") {
            let v = self
                .run_json(&["--flat-playlist", "--playlist-end", "300", "--", q])
                .await?;
            if v.get("entries").is_some() {
                return Ok(entries(&v));
            }
            return Ok(track_from(&v).into_iter().collect());
        }
        if valid_id(q) && q.bytes().any(|b| b.is_ascii_digit() || b == b'-' || b == b'_') {
            let url = format!("https://www.youtube.com/watch?v={q}");
            let v = self.run_json(&["--no-playlist", "--", &url]).await?;
            return Ok(track_from(&v).into_iter().collect());
        }
        self.search(q, limit).await
    }

    /// Direct audio URL (bestaudio) + headers. Cached (YouTube URLs expire after ~6 h).
    pub async fn stream_info(&self, id: &str, fresh: bool) -> Result<StreamInfo> {
        let ttl = Duration::from_secs(30 * 60);
        if !fresh {
            if let Some((t, si)) = self.stream_cache.lock().unwrap().get(id) {
                if t.elapsed() < ttl {
                    return Ok(si.clone());
                }
            }
        }
        let url = format!("https://www.youtube.com/watch?v={id}");
        let v = self
            .run_json(&["-f", "bestaudio/best", "--no-playlist", "--", &url])
            .await?;
        let stream_url = v
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("no audio stream found"))?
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
        cache.insert(id.to_string(), (Instant::now(), si.clone()));
        Ok(si)
    }

    pub fn forget(&self, id: &str) {
        self.stream_cache.lock().unwrap().remove(id);
    }
}

fn entries(v: &Value) -> Vec<Track> {
    v.get("entries")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(track_from).collect())
        .unwrap_or_default()
}
