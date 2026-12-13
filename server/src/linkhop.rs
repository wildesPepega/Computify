//! Music links from other services (Spotify, Deezer, Tidal, Apple Music, SoundCloud, ...) via
//! linkhop (https://linkhop.paul.wtf/api/v1/docs): tracks and playlists become YouTube Music
//! tracks, albums a YouTube Music album that yt-dlp lists.

use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use std::time::Duration;

use crate::cctext::cc_text;
use crate::ytdlp::{valid_id, Track};

pub enum Converted {
    Tracks(Vec<Track>),
    /// YouTube Music album / playlist URL for yt-dlp
    YouTube(String),
}

pub struct Linkhop {
    base: Option<String>,
    key: Option<String>,
    http: reqwest::Client,
}

const HOSTS: &[&str] = &[
    "spotify.com", "spotify.link", "deezer.com", "deezer.page.link", "tidal.com", "music.apple.com",
    "itunes.apple.com", "soundcloud.com", "bandcamp.com",
];

/// "spotify:track:ID" -> https://open.spotify.com/track/ID, scheme-less links get https://
pub fn normalize(q: &str) -> String {
    let q = q.trim();
    if let Some(rest) = q.strip_prefix("spotify:") {
        return format!("https://open.spotify.com/{}", rest.replace(':', "/"));
    }
    if q.contains("://") {
        q.to_string()
    } else {
        format!("https://{q}")
    }
}

fn host(url: &str) -> String {
    let s = url.split_once("://").map_or(url, |x| x.1);
    let h = s.split(['/', '?', '#']).next().unwrap_or("");
    h.split(':').next().unwrap_or("").to_ascii_lowercase()
}

pub fn is_music_link(q: &str) -> bool {
    let q = q.trim();
    if q.starts_with("spotify:") {
        return true;
    }
    if q.contains(char::is_whitespace) {
        return false;
    }
    let h = host(&normalize(q));
    HOSTS.iter().any(|d| h == *d || h.ends_with(&format!(".{d}")))
}

fn service_name(id: &str) -> String {
    match id {
        "spotify" => "Spotify".into(),
        "deezer" => "Deezer".into(),
        "tidal" => "Tidal".into(),
        "apple_music" => "Apple Music".into(),
        "soundcloud" => "SoundCloud".into(),
        "bandcamp" => "Bandcamp".into(),
        "youtube_music" => "YouTube Music".into(),
        other => other.to_string(),
    }
}

fn artists(v: &Value) -> String {
    v.get("artists")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
        .unwrap_or_default()
}

/// YouTube Music match of a ConvertResponse: (status ok/ok_low) -> URL
fn yt_target(v: &Value) -> Option<&str> {
    let t = v.get("targets")?.get("youtube_music")?;
    let status = t.get("status")?.as_str()?;
    if status != "ok" && status != "ok_low" {
        return None;
    }
    t.get("url")?.as_str()
}

fn video_id(url: &str) -> Option<String> {
    crate::link::parse(url)?.video.filter(|v| valid_id(v))
}

fn track(id: String, meta: &Value) -> Track {
    let title = meta.get("title").and_then(Value::as_str).unwrap_or("?");
    Track {
        id,
        title: cc_text(title),
        author: cc_text(&artists(meta)),
        duration: meta.get("duration_ms").and_then(Value::as_f64).map(|ms| ms / 1000.0),
        start: None,
    }
}

impl Linkhop {
    pub fn new(base: Option<String>, key: Option<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(150))
            .user_agent(concat!("ccyt-server/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("http client");
        Self { base: base.map(|b| b.trim_end_matches('/').to_string()), key, http }
    }

    pub fn enabled(&self) -> bool {
        self.base.is_some()
    }

    async fn get(&self, path: &str, params: &[(&str, &str)]) -> Result<Value> {
        let base = self.base.as_deref().ok_or_else(|| anyhow!("linkhop is disabled (CCYT_LINKHOP=0)"))?;
        let mut req = self.http.get(format!("{base}{path}")).query(params);
        if let Some(k) = &self.key {
            req = req.header("X-API-Key", k);
        }
        let resp = req.send().await.map_err(|e| anyhow!("linkhop is not reachable: {e}"))?;
        let status = resp.status();
        let body = resp.bytes().await.unwrap_or_default();
        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if !status.is_success() {
            let msg = v
                .pointer("/error/message")
                .or_else(|| v.pointer("/detail/message"))
                .or_else(|| v.get("detail").filter(|d| d.is_string()))
                .or_else(|| v.pointer("/detail/0/msg"))
                .and_then(Value::as_str)
                .unwrap_or("link not supported");
            bail!("linkhop: {msg} (HTTP {})", status.as_u16());
        }
        Ok(v)
    }

    /// Converts a music link. Returns the result and a description for the log.
    pub async fn convert(&self, q: &str) -> Result<(Converted, String)> {
        let url = normalize(q);
        let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
        if path.contains("/playlist") || path.contains("/sets/") {
            return self.playlist(&url).await;
        }
        let v = self.get("/api/v1/convert", &[("url", &url), ("targets", "youtube_music")]).await?;
        let src = v.get("source").cloned().unwrap_or(Value::Null);
        let kind = src.get("type").and_then(Value::as_str).unwrap_or("track");
        let service = service_name(src.get("service").and_then(Value::as_str).unwrap_or("?"));
        let title = src.get("title").and_then(Value::as_str).unwrap_or("?");
        let desc = format!("{service} {kind} \"{title}\" ({})", artists(&src));
        let Some(target) = yt_target(&v) else {
            bail!("\"{title}\" was not found on YouTube Music");
        };
        match kind {
            "track" => {
                let id = video_id(target).ok_or_else(|| anyhow!("linkhop returned no YouTube video"))?;
                Ok((Converted::Tracks(vec![track(id, &src)]), desc))
            }
            "album" => Ok((Converted::YouTube(target.to_string()), desc)),
            _ => bail!("{kind} links are not supported, use a track, album or playlist link"),
        }
    }

    async fn playlist(&self, url: &str) -> Result<(Converted, String)> {
        let v = self.get("/api/v1/playlist", &[("url", url), ("limit", "100"), ("targets", "youtube_music")]).await?;
        let meta = v.get("playlist").cloned().unwrap_or(Value::Null);
        let service = service_name(meta.get("service").and_then(Value::as_str).unwrap_or("?"));
        let title = meta.get("title").and_then(Value::as_str).unwrap_or("?");
        let all = v.get("tracks").and_then(Value::as_array).cloned().unwrap_or_default();
        let tracks: Vec<Track> = all
            .iter()
            .filter_map(|t| {
                let res = t.get("result")?;
                let id = video_id(yt_target(res)?)?;
                Some(track(id, t))
            })
            .collect();
        if tracks.is_empty() {
            bail!("linkhop returned no tracks for the {service} playlist \"{title}\"");
        }
        let missing = all.len() - tracks.len();
        let desc = format!(
            "{service} playlist \"{title}\"{}",
            if missing > 0 { format!(", {missing} track(s) not found on YouTube Music") } else { String::new() }
        );
        Ok((Converted::Tracks(tracks), desc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        assert!(is_music_link("https://open.spotify.com/intl-de/track/4cOdK2wGLETKBW3PvgPWqT?si=x"));
        assert!(is_music_link("spotify:album:5Z9iiGl2FcIfa3BMiv6OIw"));
        assert!(is_music_link("open.spotify.com/playlist/abc"));
        assert!(is_music_link("https://artist.bandcamp.com/album/x"));
        assert!(!is_music_link("https://youtu.be/dQw4w9WgXcQ"));
        assert!(!is_music_link("never gonna give you up spotify.com"));
        assert_eq!(normalize("spotify:track:abc"), "https://open.spotify.com/track/abc");
        assert_eq!(video_id("https://music.youtube.com/watch?v=lYBUbBu4W08").as_deref(), Some("lYBUbBu4W08"));
    }
}
