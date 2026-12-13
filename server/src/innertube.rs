//! Fast YouTube search through YouTube's own web API (the one youtube.com uses), about 10x
//! faster than starting yt-dlp. Unofficial: when it fails, the caller falls back to yt-dlp.

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::time::Duration;

use crate::ytdlp::Track;

const URL: &str = "https://www.youtube.com/youtubei/v1/search?prettyPrint=false";
const CLIENT_VERSION: &str = "2.20250101.00.00";
/// search filter "type: video"
const VIDEOS_ONLY: &str = "EgIQAQ==";

#[derive(Clone)]
pub struct InnerTube {
    http: reqwest::Client,
}

fn text(v: &Value) -> Option<String> {
    if let Some(s) = v.get("simpleText").and_then(Value::as_str) {
        return Some(s.to_string());
    }
    let runs = v.get("runs")?.as_array()?;
    Some(runs.iter().filter_map(|r| r.get("text").and_then(Value::as_str)).collect())
}

/// "1:02:03" -> 3723
fn parse_len(s: &str) -> Option<f64> {
    s.split(':').try_fold(0.0, |acc, p| p.trim().parse::<f64>().ok().map(|n| acc * 60.0 + n))
}

/// All videoRenderer objects of a search response, in order.
fn videos(v: &Value, out: &mut Vec<Track>) {
    match v {
        Value::Object(m) => {
            if let Some(r) = m.get("videoRenderer") {
                let id = r.get("videoId").and_then(Value::as_str).filter(|i| crate::ytdlp::valid_id(i));
                let title = r.get("title").and_then(text);
                if let (Some(id), Some(title)) = (id, title) {
                    // live streams have no length
                    let duration = r.get("lengthText").and_then(text).and_then(|l| parse_len(&l));
                    let author = r.get("ownerText").or_else(|| r.get("longBylineText")).and_then(text).unwrap_or_default();
                    out.push(Track {
                        id: id.to_string(),
                        title: crate::cctext::cc_text(&title),
                        author: crate::cctext::cc_text(&author),
                        duration,
                        start: None,
                    });
                }
                return;
            }
            for x in m.values() {
                videos(x, out);
            }
        }
        Value::Array(a) => {
            for x in a {
                videos(x, out);
            }
        }
        _ => {}
    }
}

impl InnerTube {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .user_agent("Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0")
            .build()
            .expect("http client");
        Self { http }
    }

    pub async fn search(&self, q: &str, limit: usize) -> Result<Vec<Track>> {
        let body = json!({
            "context": {"client": {"clientName": "WEB", "clientVersion": CLIENT_VERSION, "hl": "en", "gl": "US"}},
            "query": q,
            "params": VIDEOS_ONLY,
        });
        let r = self.http.post(URL).header("content-type", "application/json").body(body.to_string()).send().await?;
        if !r.status().is_success() {
            return Err(anyhow!("YouTube search: HTTP {}", r.status()));
        }
        let v: Value = serde_json::from_slice(&r.bytes().await?)?;
        let mut out = Vec::new();
        videos(&v, &mut out);
        if out.is_empty() && v.get("contents").is_none() {
            return Err(anyhow!("YouTube search: unexpected answer"));
        }
        out.truncate(limit);
        Ok(out)
    }

    /// Search suggestions while typing.
    pub async fn suggest(&self, q: &str) -> Result<Vec<String>> {
        let r = self
            .http
            .get("https://suggestqueries.google.com/complete/search")
            .query(&[("client", "firefox"), ("ds", "yt"), ("q", q)])
            .send()
            .await?;
        let v: Value = serde_json::from_slice(&r.bytes().await?)?;
        Ok(v.get(1)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).take(8).map(crate::cctext::cc_text).collect())
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        assert_eq!(parse_len("3:34"), Some(214.0));
        assert_eq!(parse_len("1:02:03"), Some(3723.0));
        assert_eq!(parse_len("LIVE"), None);
        let v = json!({"contents": {"a": [{"itemSectionRenderer": {"contents": [
            {"videoRenderer": {"videoId": "dQw4w9WgXcQ", "title": {"runs": [{"text": "Never "}, {"text": "Gonna"}]},
             "ownerText": {"runs": [{"text": "Rick"}]}, "lengthText": {"simpleText": "3:34"}}},
            {"shelfRenderer": {"x": {"videoRenderer": {"videoId": "bad", "title": {"simpleText": "x"}}}}},
            {"videoRenderer": {"videoId": "aaaaaaaaaaa", "title": {"simpleText": "Live"}}}
        ]}}]}});
        let mut out = Vec::new();
        videos(&v, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].title, "Never Gonna");
        assert_eq!(out[0].duration, Some(214.0));
        assert_eq!(out[1].duration, None);
    }
}
