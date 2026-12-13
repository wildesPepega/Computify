//! Music links from other services (Spotify, Deezer, Tidal, Apple Music, SoundCloud, Bandcamp)
//! via linkhop (https://linkhop.paul.wtf/api/v1/docs).
//!
//! - track: /convert -> one YouTube Music track
//! - album: /convert -> YouTube Music album (listed by yt-dlp), else its track list
//! - playlist: Spotify/Deezer track list from the service itself, others via linkhop /playlist
//! - artist: top tracks (Spotify / Deezer)
//!
//! Track lists that linkhop cannot read (Spotify playlists, ...) come from Spotify's embed page or
//! Deezer's public API and are converted with /convert/batch (20 links per call, in parallel).

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::cctext::cc_text;
use crate::ytdlp::{valid_id, Track};

pub enum Converted {
    Tracks(Vec<Track>),
    /// YouTube Music album / playlist URL for yt-dlp
    YouTube(String),
    /// first tracks of a long list + token for the rest (Linkhop::more)
    Partial(Vec<Track>, String),
}

#[derive(Clone)]
pub struct Linkhop {
    base: Option<String>,
    key: Option<String>,
    http: reqwest::Client,
    /// token -> (created, rest of a list, description)
    pending: Arc<Mutex<HashMap<String, Pending>>>,
}

const HOSTS: &[&str] = &[
    "spotify.com", "spotify.link", "deezer.com", "deezer.page.link", "dzr.page.link", "tidal.com",
    "music.apple.com", "itunes.apple.com", "soundcloud.com", "bandcamp.com",
];
/// links that only redirect to the real one
const SHORT: &[&str] = &["spotify.link", "deezer.page.link", "dzr.page.link", "link.deezer.com", "on.soundcloud.com"];
const BATCH: usize = 20;
const MAX_TRACKS: usize = 100;

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Kind {
    Track,
    Album,
    Playlist,
    Artist,
}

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
    h.split(':').next().unwrap_or("").trim_start_matches("www.").to_ascii_lowercase()
}

fn host_in(h: &str, list: &[&str]) -> bool {
    list.iter().any(|d| h == *d || h.ends_with(&format!(".{d}")))
}

pub fn is_music_link(q: &str) -> bool {
    let q = q.trim();
    if q.starts_with("spotify:") {
        return true;
    }
    if q.contains(char::is_whitespace) {
        return false;
    }
    host_in(&host(&normalize(q)), HOSTS)
}

/// Path segments without locale prefixes (intl-de, de, ...) and the query string.
fn segments(url: &str) -> Vec<String> {
    let s = url.split_once("://").map_or(url, |x| x.1);
    let path = s.split(['?', '#']).next().unwrap_or("");
    path.split('/').skip(1).filter(|p| !p.is_empty()).map(|p| p.to_string()).collect()
}

fn query_has(url: &str, key: &str) -> bool {
    url.split_once('?').is_some_and(|(_, q)| q.split('&').any(|kv| kv.split('=').next() == Some(key)))
}

/// What a link points to, and its id where the service has one (Spotify, Deezer).
pub fn classify(url: &str) -> (Kind, Option<String>) {
    let h = host(url);
    let segs = segments(url);
    let find = |names: &[&str]| -> Option<(String, Option<String>)> {
        segs.iter().position(|s| names.contains(&s.as_str())).map(|i| (segs[i].clone(), segs.get(i + 1).cloned()))
    };
    if h.ends_with("soundcloud.com") {
        return (if segs.get(1).map(String::as_str) == Some("sets") { Kind::Playlist } else { Kind::Track }, None);
    }
    if h.ends_with("bandcamp.com") {
        return (if segs.first().map(String::as_str) == Some("album") { Kind::Album } else { Kind::Track }, None);
    }
    match find(&["track", "song", "album", "playlist", "artist"]) {
        // Apple Music: an album link with ?i=<id> is one song of that album
        Some((k, _)) if k == "album" && h.ends_with("apple.com") && query_has(url, "i") => (Kind::Track, None),
        Some((k, id)) => {
            let kind = match k.as_str() {
                "album" => Kind::Album,
                "playlist" => Kind::Playlist,
                "artist" => Kind::Artist,
                _ => Kind::Track,
            };
            (kind, id.filter(|i| i.bytes().all(|b| b.is_ascii_alphanumeric())))
        }
        None => (Kind::Track, None),
    }
}

fn service_name(id: &str) -> String {
    match id {
        "spotify" => "Spotify",
        "deezer" => "Deezer",
        "tidal" => "Tidal",
        "apple_music" => "Apple Music",
        "soundcloud" => "SoundCloud",
        "bandcamp" => "Bandcamp",
        "youtube_music" => "YouTube Music",
        other => other,
    }
    .to_string()
}

fn artists(v: &Value) -> String {
    v.get("artists")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
        .unwrap_or_default()
}

/// YouTube Music match of a ConvertResponse (status ok/ok_low)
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

fn track(id: String, title: &str, author: &str, duration_ms: Option<f64>) -> Track {
    Track { id, title: cc_text(title), author: cc_text(author), duration: duration_ms.map(|ms| ms / 1000.0), start: None }
}

/// rest of a long list: created, items, description
type Pending = (Instant, Vec<Item>, String);

/// A track of a list read from the service itself: link + metadata
#[derive(Clone)]
struct Item {
    url: String,
    title: String,
    author: String,
    duration_ms: Option<f64>,
}

impl Linkhop {
    pub fn new(base: Option<String>, key: Option<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(150))
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) ccyt-server")
            .build()
            .expect("http client");
        Self { base: base.map(|b| b.trim_end_matches('/').to_string()), key, http, pending: Default::default() }
    }

    pub fn enabled(&self) -> bool {
        self.base.is_some()
    }

    async fn call(&self, req: reqwest::RequestBuilder) -> Result<Value> {
        let req = match &self.key {
            Some(k) => req.header("X-API-Key", k),
            None => req,
        };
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

    fn base(&self) -> Result<&str> {
        self.base.as_deref().ok_or_else(|| anyhow!("linkhop is disabled (CCYT_LINKHOP=0)"))
    }

    async fn get(&self, path: &str, params: &[(&str, &str)]) -> Result<Value> {
        let url = format!("{}{path}", self.base()?);
        self.call(self.http.get(url).query(params)).await
    }

    /// Converts up to 20 links at once; result per link (same order): YouTube video id.
    async fn batch(&self, urls: &[String]) -> Result<Vec<Option<String>>> {
        let url = format!("{}/api/v1/convert/batch", self.base()?);
        let v = self
            .call(
                self.http
                    .post(url)
                    .header("content-type", "application/json")
                    .body(json!({"urls": urls, "targets": ["youtube_music"]}).to_string()),
            )
            .await?;
        let items = v.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(urls
            .iter()
            .map(|u| {
                items
                    .iter()
                    .find(|i| i.get("url").and_then(Value::as_str) == Some(u.as_str()))
                    .and_then(|i| i.get("result"))
                    .and_then(yt_target)
                    .and_then(video_id)
            })
            .collect())
    }

    /// Converts a track list in parallel batches. Returns the tracks found and how many were not.
    async fn convert_items(&self, items: Vec<Item>) -> Result<(Vec<Track>, usize)> {
        let items: Vec<Item> = items.into_iter().take(MAX_TRACKS).collect();
        let mut set = tokio::task::JoinSet::new();
        for (n, chunk) in items.chunks(BATCH).enumerate() {
            let me = self.clone();
            let urls: Vec<String> = chunk.iter().map(|i| i.url.clone()).collect();
            set.spawn(async move { (n, me.batch(&urls).await) });
        }
        let mut ids: Vec<Option<String>> = vec![None; items.len()];
        let mut last_err = None;
        while let Some(res) = set.join_next().await {
            let Ok((n, res)) = res else { continue };
            match res {
                Ok(found) => {
                    for (k, id) in found.into_iter().enumerate() {
                        ids[n * BATCH + k] = id;
                    }
                }
                Err(e) => last_err = Some(e),
            }
        }
        let tracks: Vec<Track> = items
            .iter()
            .zip(ids)
            .filter_map(|(it, id)| Some(track(id?, &it.title, &it.author, it.duration_ms)))
            .collect();
        if tracks.is_empty() {
            if let Some(e) = last_err {
                return Err(e);
            }
        }
        Ok((tracks.clone(), items.len() - tracks.len()))
    }

    /// Follows a short link (spotify.link, deezer.page.link, ...) to the real one.
    async fn expand(&self, url: &str) -> Result<String> {
        let resp = self.http.get(url).send().await.map_err(|e| anyhow!("cannot open the short link: {e}"))?;
        let mut real = resp.url().to_string();
        if host_in(&host(&real), SHORT) || segments(&real).is_empty() {
            // app-link pages name the target in their HTML
            let html = resp.text().await.unwrap_or_default();
            if let Some(found) = ["og:url\" content=\"", "rel=\"canonical\" href=\"", "$canonical_url\":\""]
                .iter()
                .find_map(|m| html.split_once(m).and_then(|(_, rest)| rest.split('"').next()).map(String::from))
            {
                real = found.replace("\\/", "/");
            }
        }
        if host_in(&host(&real), SHORT) || segments(&real).is_empty() {
            bail!("this short link could not be resolved, paste the full link instead");
        }
        Ok(real)
    }

    /// Track list from Spotify's embed page (no login needed): playlists, albums, artist top tracks.
    async fn spotify_list(&self, kind: Kind, id: &str) -> Result<(String, Vec<Item>)> {
        let what = match kind {
            Kind::Playlist => "playlist",
            Kind::Album => "album",
            Kind::Artist => "artist",
            Kind::Track => bail!("not a list"),
        };
        let html = self
            .http
            .get(format!("https://open.spotify.com/embed/{what}/{id}"))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let data = html
            .split_once("<script id=\"__NEXT_DATA__\" type=\"application/json\">")
            .and_then(|(_, r)| r.split_once("</script>"))
            .map(|(j, _)| j)
            .ok_or_else(|| anyhow!("Spotify did not return the {what} (private or removed?)"))?;
        let v: Value = serde_json::from_str(data)?;
        let e = v.pointer("/props/pageProps/state/data/entity").ok_or_else(|| anyhow!("unexpected Spotify page"))?;
        let name = e.get("name").or_else(|| e.get("title")).and_then(Value::as_str).unwrap_or("?").to_string();
        let items = e
            .get("trackList")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|t| {
                        let uri = t.get("uri")?.as_str()?;
                        let tid = uri.strip_prefix("spotify:track:")?;
                        Some(Item {
                            url: format!("https://open.spotify.com/track/{tid}"),
                            title: t.get("title")?.as_str()?.to_string(),
                            author: t.get("subtitle").and_then(Value::as_str).unwrap_or("").to_string(),
                            duration_ms: t.get("duration").and_then(Value::as_f64),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok((name, items))
    }

    /// Track list from Deezer's public API: playlists, albums, artist top tracks.
    async fn deezer_list(&self, kind: Kind, id: &str) -> Result<(String, Vec<Item>)> {
        let path = match kind {
            Kind::Playlist => format!("playlist/{id}"),
            Kind::Album => format!("album/{id}"),
            Kind::Artist => format!("artist/{id}/top?limit=50"),
            Kind::Track => bail!("not a list"),
        };
        let v: Value = serde_json::from_slice(
            &self.http.get(format!("https://api.deezer.com/{path}")).send().await?.error_for_status()?.bytes().await?,
        )?;
        if let Some(e) = v.pointer("/error/message").and_then(Value::as_str) {
            bail!("Deezer: {e}");
        }
        let name = v.get("title").or_else(|| v.get("name")).and_then(Value::as_str).unwrap_or("top tracks").to_string();
        let list = v.pointer("/tracks/data").or_else(|| v.get("data")).and_then(Value::as_array).cloned().unwrap_or_default();
        let items = list
            .iter()
            .filter_map(|t| {
                Some(Item {
                    url: t.get("link")?.as_str()?.to_string(),
                    title: t.get("title")?.as_str()?.to_string(),
                    author: t.pointer("/artist/name").and_then(Value::as_str).unwrap_or("").to_string(),
                    duration_ms: t.get("duration").and_then(Value::as_f64).map(|s| s * 1000.0),
                })
            })
            .collect();
        Ok((name, items))
    }

    /// Track list read from the service itself, where possible.
    async fn own_list(&self, url: &str, kind: Kind, id: Option<&str>) -> Result<Option<(String, String, Vec<Item>)>> {
        let Some(id) = id else { return Ok(None) };
        let h = host(url);
        if h.ends_with("spotify.com") {
            let (n, items) = self.spotify_list(kind, id).await?;
            return Ok(Some(("Spotify".into(), n, items)));
        }
        if h.ends_with("deezer.com") {
            let (n, items) = self.deezer_list(kind, id).await?;
            return Ok(Some(("Deezer".into(), n, items)));
        }
        Ok(None)
    }

    async fn from_own_list(&self, url: &str, kind: Kind, id: Option<&str>, what: &str) -> Result<(Converted, String)> {
        let Some((service, name, items)) = self.own_list(url, kind, id).await? else {
            bail!("linkhop could not read this {what}");
        };
        if items.is_empty() {
            bail!("the {service} {what} \"{name}\" is empty or private");
        }
        let desc = format!("{service} {what} \"{name}\"");
        // long lists: convert the first batch now so playback starts, the rest via more()
        let mut items: Vec<Item> = items.into_iter().take(MAX_TRACKS).collect();
        let rest = if items.len() > BATCH { items.split_off(BATCH) } else { Vec::new() };
        let (tracks, missing) = self.convert_items(items).await?;
        if tracks.is_empty() && rest.is_empty() {
            bail!("no track of the {service} {what} \"{name}\" was found on YouTube Music");
        }
        let note = if missing > 0 { format!(", {missing} track(s) not found on YouTube Music") } else { String::new() };
        if rest.is_empty() {
            return Ok((Converted::Tracks(tracks), format!("{desc}{note}")));
        }
        let token: String = (0..16).map(|_| format!("{:x}", rand_nibble())).collect();
        let mut p = self.pending.lock().unwrap();
        p.retain(|_, (t, _, _)| t.elapsed() < Duration::from_secs(600));
        p.insert(token.clone(), (Instant::now(), rest, desc.clone()));
        Ok((Converted::Partial(tracks, token), format!("{desc}{note}")))
    }

    /// The rest of a long list (token from Converted::Partial), usable once.
    pub async fn more(&self, token: &str) -> Result<(Vec<Track>, String)> {
        let entry = self.pending.lock().unwrap().remove(token);
        let (_, items, desc) = entry.ok_or_else(|| anyhow!("this list has expired, paste the link again"))?;
        let (tracks, missing) = self.convert_items(items).await?;
        let note = if missing > 0 { format!(" ({missing} not found on YouTube Music)") } else { String::new() };
        Ok((tracks, format!("{desc}{note}")))
    }

    /// Converts a music link. Returns the result and a description for the log.
    pub async fn convert(&self, q: &str) -> Result<(Converted, String)> {
        let mut url = normalize(q);
        if host_in(&host(&url), SHORT) {
            url = self.expand(&url).await?;
        }
        let (kind, id) = classify(&url);
        match kind {
            Kind::Track => self.track(&url).await,
            Kind::Album => match self.album(&url).await {
                Ok(r) => Ok(r),
                Err(e) => self.from_own_list(&url, kind, id.as_deref(), "album").await.map_err(|e2| {
                    if id.is_some() { e2 } else { e }
                }),
            },
            // Spotify / Deezer: own track list + batch conversion (linkhop's /playlist cannot read
            // Spotify playlists and is slow); other services: linkhop's /playlist
            Kind::Playlist if id.is_some() && (host(&url).ends_with("spotify.com") || host(&url).ends_with("deezer.com")) => {
                self.from_own_list(&url, kind, id.as_deref(), "playlist").await
            }
            Kind::Playlist => self.playlist(&url).await,
            Kind::Artist => self.from_own_list(&url, kind, id.as_deref(), "artist").await.map_err(|e| {
                if id.is_none() { anyhow!("artist links only work for Spotify and Deezer") } else { e }
            }),
        }
    }

    async fn convert_one(&self, url: &str) -> Result<Value> {
        self.get("/api/v1/convert", &[("url", url), ("targets", "youtube_music")]).await
    }

    async fn track(&self, url: &str) -> Result<(Converted, String)> {
        let v = self.convert_one(url).await?;
        let src = v.get("source").cloned().unwrap_or(Value::Null);
        let service = service_name(src.get("service").and_then(Value::as_str).unwrap_or("?"));
        let title = src.get("title").and_then(Value::as_str).unwrap_or("?");
        let kind = src.get("type").and_then(Value::as_str).unwrap_or("track");
        if kind == "album" {
            // the link was an album after all (e.g. a short link)
            return self.album_from(&v);
        }
        let target = yt_target(&v).ok_or_else(|| anyhow!("\"{title}\" was not found on YouTube Music"))?;
        let id = video_id(target).ok_or_else(|| anyhow!("linkhop returned no YouTube video"))?;
        let t = track(id, title, &artists(&src), src.get("duration_ms").and_then(Value::as_f64));
        Ok((Converted::Tracks(vec![t]), format!("{service} track \"{title}\" ({})", artists(&src))))
    }

    fn album_from(&self, v: &Value) -> Result<(Converted, String)> {
        let src = v.get("source").cloned().unwrap_or(Value::Null);
        let service = service_name(src.get("service").and_then(Value::as_str).unwrap_or("?"));
        let title = src.get("title").and_then(Value::as_str).unwrap_or("?");
        let target = yt_target(v).ok_or_else(|| anyhow!("the album \"{title}\" was not found on YouTube Music"))?;
        Ok((Converted::YouTube(target.to_string()), format!("{service} album \"{title}\" ({})", artists(&src))))
    }

    async fn album(&self, url: &str) -> Result<(Converted, String)> {
        let v = self.convert_one(url).await?;
        self.album_from(&v)
    }

    async fn playlist(&self, url: &str) -> Result<(Converted, String)> {
        let limit = MAX_TRACKS.to_string();
        let v = self.get("/api/v1/playlist", &[("url", url), ("limit", &limit), ("targets", "youtube_music")]).await?;
        let meta = v.get("playlist").cloned().unwrap_or(Value::Null);
        let service = service_name(meta.get("service").and_then(Value::as_str).unwrap_or("?"));
        let title = meta.get("title").and_then(Value::as_str).unwrap_or("?");
        let all = v.get("tracks").and_then(Value::as_array).cloned().unwrap_or_default();
        let tracks: Vec<Track> = all
            .iter()
            .filter_map(|t| {
                let id = video_id(yt_target(t.get("result")?)?)?;
                let title = t.get("title").and_then(Value::as_str).unwrap_or("?");
                Some(track(id, title, &artists(t), t.get("duration_ms").and_then(Value::as_f64)))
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

/// Random 4 bits for tokens (not security relevant: a token only names a pending list).
fn rand_nibble() -> u8 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    let x = t ^ N.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed).rotate_left(17);
    ((x ^ (x >> 29) ^ (x >> 47)) & 15) as u8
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

    #[test]
    fn kinds() {
        let k = |u: &str| classify(&normalize(u));
        assert_eq!(k("https://open.spotify.com/intl-de/playlist/37i9dQZF1DXcBWIGoYBM5M?si=1"), (Kind::Playlist, Some("37i9dQZF1DXcBWIGoYBM5M".into())));
        assert_eq!(k("spotify:album:5Z9iiGl2FcIfa3BMiv6OIw").0, Kind::Album);
        assert_eq!(k("https://open.spotify.com/artist/0gxyHStUsqpMadRV0Di1Qt").0, Kind::Artist);
        assert_eq!(k("https://www.deezer.com/de/playlist/908622995"), (Kind::Playlist, Some("908622995".into())));
        assert_eq!(k("https://music.apple.com/de/album/x/1469577723?i=1469577741").0, Kind::Track);
        assert_eq!(k("https://music.apple.com/de/album/x/1469577723").0, Kind::Album);
        assert_eq!(k("https://music.apple.com/de/playlist/x/pl.u-abc").0, Kind::Playlist);
        assert_eq!(k("https://tidal.com/browse/playlist/0b5df380-47d3").0, Kind::Playlist);
        assert_eq!(k("https://soundcloud.com/user/sets/mix").0, Kind::Playlist);
        assert_eq!(k("https://soundcloud.com/user/song").0, Kind::Track);
        assert_eq!(k("https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT").0, Kind::Track);
    }
}
