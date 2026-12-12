//! SponsorBlock: segments to skip (sponsor, non-music parts of music videos, ...).
//!
//! Uses the privacy-preserving hash-prefix API: only the first 4 hex digits of
//! sha256(video id) are sent, the matching video is picked locally.
//! The audio/video ffmpeg filters drop these segments (gapless, no seek).

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const CATEGORIES: &[&str] =
    &["sponsor", "selfpromo", "interaction", "intro", "outro", "preview", "music_offtopic", "filler"];

/// Parses "sponsor,music_offtopic" into a sorted list of valid categories.
pub fn parse_categories(s: &str) -> Vec<&'static str> {
    let mut v: Vec<&'static str> =
        CATEGORIES.iter().copied().filter(|c| s.split(',').any(|p| p.trim() == *c)).collect();
    v.sort_unstable();
    v
}

pub struct SponsorBlock {
    http: reqwest::Client,
    cache: Mutex<HashMap<String, (Instant, Vec<(f64, f64)>)>>,
}

impl SponsorBlock {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .user_agent("ccyt-server")
            .build()
            .expect("http client");
        Self { http, cache: Mutex::new(HashMap::new()) }
    }

    /// Merged skip segments (start, end) in seconds. Empty on any error: playback never waits
    /// longer than the 3 s timeout and never fails because of SponsorBlock.
    pub async fn segments(&self, id: &str, cats: &[&str], duration: Option<f64>) -> Vec<(f64, f64)> {
        if cats.is_empty() {
            return Vec::new();
        }
        let key = format!("{id}|{}", cats.join(","));
        let ttl = Duration::from_secs(3600);
        if let Some((t, v)) = self.cache.lock().unwrap().get(&key) {
            if t.elapsed() < ttl {
                return v.clone();
            }
        }
        let segs = self.fetch(id, cats).await.unwrap_or_default();
        let segs = clean(segs, duration);
        let mut c = self.cache.lock().unwrap();
        c.retain(|_, (t, _)| t.elapsed() < ttl);
        c.insert(key, (Instant::now(), segs.clone()));
        segs
    }

    async fn fetch(&self, id: &str, cats: &[&str]) -> Option<Vec<(f64, f64)>> {
        let hash = Sha256::digest(id.as_bytes());
        let prefix = format!("{:02x}{:02x}", hash[0], hash[1]);
        let cats_json = serde_json::to_string(cats).ok()?;
        let resp = self
            .http
            .get(format!("https://sponsor.ajay.app/api/skipSegments/{prefix}"))
            .query(&[("categories", cats_json.as_str()), ("actionType", "skip")])
            .send()
            .await
            .ok()?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Some(Vec::new());
        }
        let body = resp.error_for_status().ok()?.bytes().await.ok()?;
        let v: serde_json::Value = serde_json::from_slice(&body).ok()?;
        let video = v.as_array()?.iter().find(|e| e.get("videoID").and_then(|x| x.as_str()) == Some(id))?;
        Some(
            video
                .get("segments")?
                .as_array()?
                .iter()
                .filter_map(|s| {
                    let seg = s.get("segment")?.as_array()?;
                    Some((seg.first()?.as_f64()?, seg.get(1)?.as_f64()?))
                })
                .collect(),
        )
    }
}

/// Sorts, merges overlapping segments, drops tiny ones and implausible results.
fn clean(mut segs: Vec<(f64, f64)>, duration: Option<f64>) -> Vec<(f64, f64)> {
    segs.retain(|(a, b)| a.is_finite() && b.is_finite() && *a >= 0.0 && b - a >= 1.0);
    segs.sort_by(|x, y| x.0.total_cmp(&y.0));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (a, b) in segs {
        match out.last_mut() {
            Some(last) if a <= last.1 + 0.5 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    if let Some(d) = duration {
        // never skip (almost) the whole video
        let skipped: f64 = out.iter().map(|(a, b)| b.min(d) - a).sum();
        if skipped > d * 0.8 {
            return Vec::new();
        }
        out.retain(|(a, _)| *a < d - 1.0);
    }
    out
}

/// ffmpeg expression that is true outside the skip segments, for times relative to `start`
/// (input seeking makes the filter timeline begin at 0). None if nothing is skipped.
pub fn keep_expr(segs: &[(f64, f64)], start: f64) -> Option<String> {
    let parts: Vec<String> = segs
        .iter()
        .filter(|(_, b)| *b > start + 0.05)
        .map(|(a, b)| format!("between(t,{:.3},{:.3})", (a - start).max(0.0), b - start))
        .collect();
    (!parts.is_empty()).then(|| format!("not({})", parts.join("+")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_and_expr() {
        let s = clean(vec![(10.0, 20.0), (15.0, 30.0), (50.0, 50.5), (100.0, 110.0)], Some(200.0));
        assert_eq!(s, vec![(10.0, 30.0), (100.0, 110.0)]);
        assert_eq!(keep_expr(&s, 0.0).unwrap(), "not(between(t,10.000,30.000)+between(t,100.000,110.000))");
        assert_eq!(keep_expr(&s, 20.0).unwrap(), "not(between(t,0.000,10.000)+between(t,80.000,90.000))");
        assert_eq!(keep_expr(&s, 120.0), None);
        assert!(clean(vec![(0.0, 190.0)], Some(200.0)).is_empty());
        assert_eq!(parse_categories("music_offtopic, sponsor,evil"), vec!["music_offtopic", "sponsor"]);
    }
}
