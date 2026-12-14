//! Synced song lyrics from lrclib.net (free, no key). Only title, artist and duration of the
//! playing track are sent. YouTube titles are cleaned first ("Artist - Title (Official Video)").

use anyhow::Result;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct Lyrics {
    http: reqwest::Client,
    cache: Mutex<HashMap<String, (Instant, Value)>>,
}

const NOISE: [&str; 16] = [
    "official", "video", "audio", "lyric", "lyrics", "visualizer", "remaster", "hd", "4k", "mv", "m/v", "music video",
    "explicit", "clean", "live", "performance",
];

/// Removes "(Official Video)", "[HD]", "| Topic", "ft. X" ... and returns (artist, title).
pub fn clean(title: &str, author: &str) -> (String, String) {
    let mut t = title.to_string();
    // drop bracketed parts that are noise
    for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
        let mut out = String::new();
        let mut rest = t.as_str();
        while let Some(a) = rest.find(open) {
            let Some(b) = rest[a..].find(close) else { break };
            let inner = rest[a + 1..a + b].to_lowercase();
            out.push_str(&rest[..a]);
            if !NOISE.iter().any(|n| inner.contains(n)) && !inner.starts_with("feat") && !inner.starts_with("ft") {
                out.push_str(&rest[a..=a + b]);
            }
            rest = &rest[a + b + 1..];
        }
        out.push_str(rest);
        t = out;
    }
    let t = t.split(" | ").next().unwrap_or("").to_string();
    let cut_feat = |s: &str| -> String {
        let l = s.to_lowercase();
        let i = [" feat. ", " ft. ", " feat ", " ft "].iter().filter_map(|k| l.find(k)).min();
        i.map_or(s.to_string(), |i| s[..i].to_string()).trim().to_string()
    };
    let author = author.trim_end_matches(" - Topic").trim_end_matches("VEVO").trim().to_string();
    match t.split_once(" - ").or_else(|| t.split_once(" – ")) {
        Some((a, b)) => (cut_feat(a.trim()), cut_feat(b.trim().trim_matches('"'))),
        None => (author, cut_feat(t.trim().trim_matches('"'))),
    }
}

/// "[01:02.50] text" lines -> [[62.5, "text"], ...]
pub fn parse_lrc(lrc: &str) -> Vec<(f64, String)> {
    let mut out = Vec::new();
    for line in lrc.lines() {
        let mut rest = line.trim();
        let mut times = Vec::new();
        while let Some(r) = rest.strip_prefix('[') {
            let Some(end) = r.find(']') else { break };
            let tag = &r[..end];
            if let Some((m, s)) = tag.split_once(':') {
                if let (Ok(m), Ok(s)) = (m.parse::<f64>(), s.parse::<f64>()) {
                    times.push(m * 60.0 + s);
                }
            }
            rest = &r[end + 1..];
        }
        for t in times {
            out.push((t, crate::cctext::cc_text(rest.trim())));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

impl Lyrics {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent(concat!("ccyt-server/", env!("CARGO_PKG_VERSION"), " (https://github.com/wildesPepega/Computify)"))
            .build()
            .expect("http client");
        Self { http, cache: Mutex::new(HashMap::new()) }
    }

    async fn search(&self, params: &[(&str, &str)]) -> Result<Vec<Value>> {
        let r = self.http.get("https://lrclib.net/api/search").query(params).send().await?;
        let v: Value = serde_json::from_slice(&r.bytes().await?)?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    /// {"synced": [[t, line]...] | null, "plain": "..." | null}
    pub async fn get(&self, id: &str, title: &str, author: &str, duration: Option<f64>) -> Value {
        if let Some((t, v)) = self.cache.lock().unwrap().get(id) {
            if t.elapsed() < Duration::from_secs(3600) {
                return v.clone();
            }
        }
        let (artist, track) = clean(title, author);
        let mut found = self.search(&[("track_name", &track), ("artist_name", &artist)]).await.unwrap_or_default();
        if found.is_empty() {
            found = self.search(&[("q", &format!("{artist} {track}"))]).await.unwrap_or_default();
        }
        // best match: closest duration, synced lyrics preferred
        let score = |v: &Value| {
            let d = v.get("duration").and_then(Value::as_f64).unwrap_or(0.0);
            let off = duration.map_or(0.0, |x| (x - d).abs());
            let synced = v.get("syncedLyrics").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
            off + if synced { 0.0 } else { 4.0 }
        };
        let best = found
            .iter()
            .filter(|v| duration.is_none_or(|x| (x - v.get("duration").and_then(Value::as_f64).unwrap_or(0.0)).abs() < 8.0))
            .min_by(|a, b| score(a).total_cmp(&score(b)));
        let res = match best {
            Some(b) => {
                let synced = b.get("syncedLyrics").and_then(Value::as_str).filter(|s| !s.is_empty()).map(parse_lrc);
                let plain = b.get("plainLyrics").and_then(Value::as_str).map(|t| t.lines().map(crate::cctext::cc_text).collect::<Vec<_>>().join("\n"));
                json!({"synced": synced, "plain": plain,
                       "track": b.get("trackName"), "artist": b.get("artistName")})
            }
            None => json!({"synced": null, "plain": null}),
        };
        let mut c = self.cache.lock().unwrap();
        if c.len() > 1000 {
            c.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(3600));
        }
        c.insert(id.to_string(), (Instant::now(), res.clone()));
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaning() {
        assert_eq!(
            clean("Rick Astley - Never Gonna Give You Up (Official Music Video)", "Rick Astley"),
            ("Rick Astley".into(), "Never Gonna Give You Up".into())
        );
        assert_eq!(clean("Blinding Lights", "The Weeknd - Topic"), ("The Weeknd".into(), "Blinding Lights".into()));
        assert_eq!(clean("Daft Punk - Get Lucky ft. Pharrell [HD]", "x"), ("Daft Punk".into(), "Get Lucky".into()));
        assert_eq!(clean("Song (Acoustic)", "A"), ("A".into(), "Song (Acoustic)".into()));
        let l = parse_lrc("[00:01.50] Hello\n[01:02.00][01:10.00]Again\nnope");
        assert_eq!(l, vec![(1.5, "Hello".into()), (62.0, "Again".into()), (70.0, "Again".into())]);
    }
}
