//! ccyt-server: YouTube API for CC:Tweaked.
//!
//! Endpoints (all optionally protected with ?key=<CCYT_TOKEN> or header X-CCYT-Key):
//!   GET /api/health                       -> {"ok":true,"version":"x.y.z"}
//!   GET /api/search?q=..&limit=10          -> {"results":[Track]}
//!   GET /api/resolve?q=..&limit=10         -> {"results":[Track]}  (video/playlist URL or search)
//!   GET /api/thumb?id=..&w=..&h=..&fixed=f:0f0f0f,0:f0f0f0&fit=contain|cover&dither=0.85
//!                                          -> {"w","h","palette":[16],"rows":[[text,fg,bg]]}
//!   GET /api/related?id=..&limit=10        -> {"results":[Track]}  (YouTube mix, for autoplay)
//!   GET /api/prefetch?id=..&video=0&sb=..  -> starts resolving/caching a track in the background
//!   WS  /api/stream?id=..&start=0&chunk=16384&ch=1&sb=..   (see audio.rs)
//!   WS  /api/video?id=..&start=0&w=..&h=..&fps=10&fixed=..&bg=f&dither=0.5&sb=..   (see video.rs)
//!   WS  /api/control?cid=..&secret=..&label=..  (CC client <-> web dashboard, see web.rs)
//!   GET /                                  -> web dashboard (login via in-game chat code)
//!   GET /ytplayer.lua                      -> CC client with the server URL pre-filled (no key)

#[macro_use]
mod log;
mod audio;
mod cache;
mod ccimage;
mod cctext;
mod db;
mod link;
mod innertube;
mod linkhop;
mod lyrics;
mod offline;
mod passkey;
mod playlists;
mod self_update;
mod sponsorblock;
mod video;
mod web;
mod ytdlp;
mod ytdlp_update;

use axum::{
    extract::{Query, State, WebSocketUpgrade},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use image::DynamicImage;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Config {
    pub bind: String,
    pub token: Option<String>,
    pub ytdlp: String,
    pub ffmpeg: String,
    pub cookies: Option<String>,
    /// search through YouTube's web API first (fast), yt-dlp as fallback
    pub fast_search: bool,
    pub ytdlp_args: Vec<String>,
    pub audio_filter: String,
    /// CCYT_YTDLP_DIR: managed yt-dlp onedir install (see ytdlp_update.rs)
    pub ytdlp_dir: Option<String>,
    pub ytdlp_autoupdate: bool,
    /// CCYT_CACHE_DIR / CCYT_CACHE_MB (0 = off)
    pub cache_dir: String,
    pub cache_mb: u64,
    /// CCYT_AUTOUPDATE (egg: AUTO_UPDATE): update the server binary from GitHub releases
    pub autoupdate: bool,
    pub update_repo: String,
    /// CCYT_WEB=0 disables the dashboard; CCYT_WEB_FILE stores sessions; CCYT_TRUST_PROXY=1
    /// takes the client IP from X-Forwarded-For (only behind your own reverse proxy)
    pub web: bool,
    pub web_file: String,
    /// CCYT_LINKHOP: converter for Spotify/Deezer/Tidal/... links ("0" = off), CCYT_LINKHOP_KEY
    pub linkhop: Option<String>,
    pub linkhop_key: Option<String>,
    pub trust_proxy: bool,
    /// Minecraft names with every right on every computer and every group
    pub admins: Vec<String>,
}

fn find_in_path(bin: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(bin)).find(|p| p.is_file())
}

/// PyInstaller onefile builds (e.g. the single-file yt-dlp_linux) end with the archive cookie
/// "MEI\x0c\x0b\x0a\x0b\x0e". They unpack ~100 MB into /tmp on every call; killed runs leave
/// that behind, so a small /tmp tmpfs fills up and every later call fails.
fn is_pyinstaller_onefile(p: &std::path::Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(p) else { return false };
    let Ok(len) = f.metadata().map(|m| m.len()) else { return false };
    if len < 1_000_000 {
        return false; // a pip-installed yt-dlp is a small Python script
    }
    if p.parent().is_some_and(|d| d.join("_internal").is_dir()) {
        return false; // onedir build: has the cookie too, but runs from disk
    }
    let mut tail = vec![0u8; 8192.min(len as usize)];
    if f.seek(SeekFrom::End(-(tail.len() as i64))).is_err() || f.read_exact(&mut tail).is_err() {
        return false;
    }
    tail.windows(8).any(|w| w == b"MEI\x0c\x0b\x0a\x0b\x0e")
}

/// yt-dlp on the PATH that is safe to use (not a PyInstaller onefile build)
fn usable_ytdlp_in_path() -> bool {
    match find_in_path("yt-dlp") {
        Some(p) if is_pyinstaller_onefile(&p) => {
            warn!("yt-dlp", "ignoring the single-file build {} (it unpacks into /tmp), using bin/yt-dlp-dir", p.display());
            false
        }
        Some(_) => true,
        None => false,
    }
}

impl Config {
    fn from_env() -> Self {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let port = env("SERVER_PORT").or(env("PORT")).unwrap_or_else(|| "8080".into());
        let ffmpeg = env("CCYT_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
        let audio_filter = env("CCYT_AUDIO_FILTER").unwrap_or_else(|| audio::detect_filter(&ffmpeg).into());
        Config {
            audio_filter,
            bind: env("CCYT_BIND").unwrap_or_else(|| format!("0.0.0.0:{port}")),
            token: env("CCYT_TOKEN"),
            ytdlp: env("CCYT_YTDLP").unwrap_or_else(|| "yt-dlp".into()),
            ffmpeg,
            cookies: env("CCYT_COOKIES"),
            fast_search: !matches!(env("CCYT_FAST_SEARCH").as_deref(), Some("0" | "false" | "off")),
            // explicit dir, or bin/yt-dlp-dir when no yt-dlp is configured or on the PATH
            ytdlp_dir: env("CCYT_YTDLP_DIR").or_else(|| {
                (env("CCYT_YTDLP").is_none() && !usable_ytdlp_in_path()).then(|| "bin/yt-dlp-dir".into())
            }),
            // AUTO_UPDATE_YTDLP is the Pterodactyl egg variable
            ytdlp_autoupdate: matches!(
                env("CCYT_YTDLP_AUTOUPDATE").or(env("AUTO_UPDATE_YTDLP")).as_deref(),
                Some("1" | "true" | "yes")
            ),
            cache_dir: env("CCYT_CACHE_DIR").unwrap_or_else(|| "cache".into()),
            cache_mb: env("CCYT_CACHE_MB").and_then(|v| v.parse().ok()).unwrap_or(2048),
            // a source build is not replaced by release binaries
            // unset: on inside Pterodactyl (P_SERVER_UUID), so existing eggs get it without re-import
            autoupdate: match env("CCYT_AUTOUPDATE").or(env("AUTO_UPDATE")).as_deref() {
                Some(v) => matches!(v, "1" | "true" | "yes"),
                None => env("P_SERVER_UUID").is_some(),
            } && env("BUILD_FROM_SOURCE").as_deref() != Some("1"),
            web: env("CCYT_WEB").as_deref() != Some("0"),
            web_file: env("CCYT_WEB_FILE").unwrap_or_else(|| "web.json".into()),
            linkhop: match env("CCYT_LINKHOP").as_deref() {
                Some("0" | "off" | "false") => None,
                Some(url) => Some(url.to_string()),
                None => Some("https://linkhop.paul.wtf".into()),
            },
            linkhop_key: env("CCYT_LINKHOP_KEY"),
            trust_proxy: matches!(env("CCYT_TRUST_PROXY").as_deref(), Some("1" | "true" | "yes")),
            admins: env("CCYT_ADMINS")
                .map(|v| v.split([',', ' ']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
                .unwrap_or_default(),
            update_repo: env("CCYT_UPDATE_REPO").unwrap_or_else(|| "wildesPepega/Computify".into()),
            ytdlp_args: env("CCYT_YTDLP_ARGS")
                .map(|s| s.split_whitespace().map(String::from).collect())
                .unwrap_or_default(),
        }
    }
}

type ThumbKey = (String, u32, u32, String, ccimage::Fit, u32, bool);

pub struct AppState {
    pub cfg: Config,
    pub yt: ytdlp::YtDlp,
    http: reqwest::Client,
    images: Mutex<HashMap<String, (Instant, Arc<DynamicImage>)>>,
    thumbs: Mutex<HashMap<ThumbKey, (Instant, Arc<String>)>>,
    pub cache: Option<Arc<cache::MediaCache>>,
    pub sb: sponsorblock::SponsorBlock,
    /// active audio/video streams (auto-update waits for 0)
    pub active: Arc<std::sync::atomic::AtomicUsize>,
    pub web: web::Web,
    pub playlists: playlists::Playlists,
    pub lyrics: lyrics::Lyrics,
    /// ccyt.db: history, player state, still videos, passwords, passkeys
    pub db: db::Db,
    /// wakes the downloader of offline playlists
    pub offline_wake: tokio::sync::Notify,
    /// the kept files of offline playlists fill the cache
    pub offline_full: std::sync::atomic::AtomicBool,
    /// tracks of offline playlists that could not be downloaded (retried every 10 minutes)
    pub offline_failed: Mutex<std::collections::HashSet<String>>,
}

// ------------------------------------------------------------------ Errors --

struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError(StatusCode::BAD_GATEWAY, e.to_string())
    }
}

fn bad(msg: &str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}

type Params = Query<HashMap<String, String>>;

fn auth(state: &AppState, q: &HashMap<String, String>, h: &HeaderMap) -> Result<(), ApiError> {
    let Some(tok) = &state.cfg.token else { return Ok(()) };
    let given = q
        .get("key")
        .map(String::as_str)
        .or_else(|| h.get("x-ccyt-key").and_then(|v| v.to_str().ok()));
    if given == Some(tok.as_str()) {
        Ok(())
    } else {
        Err(ApiError(StatusCode::UNAUTHORIZED, "wrong or missing key".into()))
    }
}

fn num<T: std::str::FromStr>(q: &HashMap<String, String>, k: &str, def: T) -> T {
    q.get(k).and_then(|v| v.parse().ok()).unwrap_or(def)
}

// --------------------------------------------------------------- Handler ---

async fn lyrics(State(s): State<Arc<AppState>>, Query(q): Params, h: HeaderMap) -> Response {
    if let Err(e) = auth(&s, &q, &h) {
        return e.into_response();
    }
    web::lyrics_for(&s, &q).await
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "ok": true, "version": self_update::VERSION }))
}

async fn related(State(s): State<Arc<AppState>>, Query(q): Params, h: HeaderMap) -> Result<Json<serde_json::Value>, ApiError> {
    auth(&s, &q, &h)?;
    let id = q.get("id").filter(|v| ytdlp::valid_id(v)).ok_or_else(|| bad("invalid id"))?;
    let res = s.yt.related(id, num(&q, "limit", 10)).await?;
    Ok(Json(json!({ "results": res })))
}

/// Resolves (and caches) a track ahead of time so the next track starts at once.
async fn prefetch(State(s): State<Arc<AppState>>, Query(q): Params, h: HeaderMap) -> Result<Json<serde_json::Value>, ApiError> {
    auth(&s, &q, &h)?;
    let id = q.get("id").filter(|v| ytdlp::valid_id(v)).ok_or_else(|| bad("invalid id"))?.clone();
    let video = q.get("video").map(String::as_str) == Some("1");
    let sb = sponsorblock::parse_categories(q.get("sb").map(String::as_str).unwrap_or(""));
    tokio::spawn(async move {
        let _ = tokio::join!(
            audio::open_source(&s, &id, cache::Kind::Audio, false),
            async {
                if video {
                    let _ = audio::open_source(&s, &id, cache::Kind::Video, false).await;
                }
            },
            s.sb.segments(&id, &sb, None)
        );
    });
    Ok(Json(json!({ "ok": true })))
}

const LUA_CLIENT: &str = include_str!("../../cc/ytplayer.lua");

/// Serves the Lua client; DEFAULT_SERVER is set from the Host header (+ X-Forwarded-Proto).
async fn lua_client(h: HeaderMap) -> Response {
    let host = h.get("host").and_then(|v| v.to_str().ok()).unwrap_or("");
    let safe = !host.is_empty()
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-:[]_".contains(&b));
    let proto = match h.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) {
        Some("https") => "https",
        _ => "http",
    };
    let mut body = LUA_CLIENT.replacen(
        "local VERSION = \"dev\"",
        &format!("local VERSION = \"{}\"", self_update::VERSION),
        1,
    );
    if safe {
        body = body.replacen("local DEFAULT_SERVER = nil", &format!("local DEFAULT_SERVER = \"{proto}://{host}\""), 1);
    }
    ([("content-type", "text/plain; charset=utf-8")], body).into_response()
}

async fn search(State(s): State<Arc<AppState>>, Query(q): Params, h: HeaderMap) -> Result<Json<serde_json::Value>, ApiError> {
    auth(&s, &q, &h)?;
    let query = q.get("q").filter(|v| !v.trim().is_empty()).ok_or_else(|| bad("missing q"))?;
    let res = s.yt.search(query, num(&q, "limit", 10)).await?;
    Ok(Json(json!({ "results": res })))
}

async fn resolve(State(s): State<Arc<AppState>>, Query(q): Params, h: HeaderMap) -> Result<Json<serde_json::Value>, ApiError> {
    auth(&s, &q, &h)?;
    if let Some(token) = q.get("more") {
        return Ok(Json(json!(s.yt.resolve_more(token).await?)));
    }
    let query = q.get("q").filter(|v| !v.trim().is_empty()).ok_or_else(|| bad("missing q"))?;
    let res = s.yt.resolve(query, num(&q, "limit", 10)).await?;
    Ok(Json(json!(res)))
}

/// fixed=f:0f0f0f,0:f0f0f0  -> slot (hex digit) : colour (6 hex digits)
fn parse_fixed(s: &str) -> Result<[Option<u32>; 16], ApiError> {
    let mut out = [None; 16];
    for part in s.split(',').filter(|p| !p.is_empty()) {
        let (slot, col) = part.split_once(':').ok_or_else(|| bad("fixed: slot:rrggbb"))?;
        let slot = usize::from_str_radix(slot, 16).map_err(|_| bad("fixed: slot must be 0-f"))?;
        let col = u32::from_str_radix(col, 16).map_err(|_| bad("fixed: colour must be rrggbb"))?;
        if slot > 15 || col > 0xFF_FFFF {
            return Err(bad("fixed: out of range"));
        }
        out[slot] = Some(col);
    }
    Ok(out)
}

async fn source_image(s: &AppState, id: &str) -> Result<Arc<DynamicImage>, ApiError> {
    let ttl = Duration::from_secs(3600);
    if let Some((t, img)) = s.images.lock().unwrap().get(id) {
        if t.elapsed() < ttl {
            return Ok(img.clone());
        }
    }
    // highest resolution first; maxresdefault is missing for some videos (404 / 120px placeholder)
    for name in ["maxresdefault.jpg", "sddefault.jpg", "hqdefault.jpg", "mqdefault.jpg"] {
        let url = format!("https://i.ytimg.com/vi/{id}/{name}");
        let Ok(resp) = s.http.get(&url).send().await else { continue };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(bytes) = resp.bytes().await else { continue };
        let Ok(img) = image::load_from_memory(&bytes) else { continue };
        if img.width() < 200 {
            continue;
        }
        let img = Arc::new(img);
        let mut c = s.images.lock().unwrap();
        c.retain(|_, (t, _)| t.elapsed() < ttl);
        if c.len() > 128 {
            c.clear();
        }
        c.insert(id.to_string(), (Instant::now(), img.clone()));
        return Ok(img);
    }
    Err(ApiError(StatusCode::NOT_FOUND, "no thumbnail".into()))
}

async fn thumb(State(s): State<Arc<AppState>>, Query(q): Params, h: HeaderMap) -> Result<Response, ApiError> {
    auth(&s, &q, &h)?;
    let id = q.get("id").filter(|v| ytdlp::valid_id(v)).ok_or_else(|| bad("invalid id"))?.clone();
    let w: u32 = num(&q, "w", 0);
    let hh: u32 = num(&q, "h", 0);
    if w == 0 || hh == 0 || w > 400 || hh > 200 {
        return Err(bad("invalid w/h (1..400 x 1..200)"));
    }
    let fixed_s = q.get("fixed").cloned().unwrap_or_default();
    let fixed = parse_fixed(&fixed_s)?;
    if fixed.iter().flatten().count() > 14 {
        return Err(bad("at most 14 fixed colours"));
    }
    let fit = if q.get("fit").map(String::as_str) == Some("cover") { ccimage::Fit::Cover } else { ccimage::Fit::Contain };
    let dither: f32 = num(&q, "dither", 0.85f32).clamp(0.0, 1.0);
    let trim = q.get("trim").map(String::as_str) != Some("0");
    let bg_slot = q.get("bg").and_then(|v| usize::from_str_radix(v, 16).ok()).unwrap_or(15).min(15);
    let key: ThumbKey = (id.clone(), w, hh, format!("{fixed_s}|{bg_slot}"), fit, (dither * 100.0) as u32, trim);

    let cached = s.thumbs.lock().unwrap().get(&key).map(|(_, v)| v.clone());
    let body = match cached {
        Some(b) => b,
        None => {
            let img = source_image(&s, &id).await?;
            let r = tokio::task::spawn_blocking(move || {
                ccimage::render(&img, w, hh, &fixed, fit, bg_slot, dither, trim)
            })
            .await
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            let b = Arc::new(serde_json::to_string(&r).unwrap());
            let mut c = s.thumbs.lock().unwrap();
            if c.len() > 256 {
                c.clear();
            }
            c.insert(key, (Instant::now(), b.clone()));
            b
        }
    };
    Ok(([("content-type", "application/json")], (*body).clone()).into_response())
}

async fn stream(
    State(s): State<Arc<AppState>>,
    Query(q): Params,
    h: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    auth(&s, &q, &h)?;
    let id = q.get("id").filter(|v| ytdlp::valid_id(v)).ok_or_else(|| bad("invalid id"))?.clone();
    let start: f64 = num(&q, "start", 0.0f64).max(0.0);
    // CC:Tweaked: websocket messages max. 128 KiB (default), playAudio max. 128*1024 samples
    let ch: usize = num(&q, "ch", 1usize).clamp(1, 3);
    let chunk: usize = num(&q, "chunk", 16384usize).clamp(1024, 131_072 / ch);
    let sb = sponsorblock::parse_categories(q.get("sb").map(String::as_str).unwrap_or(""));
    let xfade: f64 = num(&q, "xfade", 0.0f64);
    let next = q.get("next").filter(|v| ytdlp::valid_id(v)).cloned();
    let p = audio::StreamParams { id, start, chunk, ch, sb, xfade: if xfade.is_finite() { xfade } else { 0.0 }, next };
    Ok(ws.max_message_size(1 << 16).on_upgrade(move |sock| audio::handle(sock, s, p)))
}

async fn video_stream(
    State(s): State<Arc<AppState>>,
    Query(q): Params,
    h: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    auth(&s, &q, &h)?;
    let id = q.get("id").filter(|v| ytdlp::valid_id(v)).ok_or_else(|| bad("invalid id"))?.clone();
    let w: usize = num(&q, "w", 0);
    let hh: usize = num(&q, "h", 0);
    if w == 0 || hh == 0 || 48 + w * hh * 3 > video::MAX_FRAME_BYTES {
        return Err(bad("invalid w/h (frame must fit into 128 KiB)"));
    }
    let fixed = parse_fixed(&q.get("fixed").cloned().unwrap_or_default())?;
    if fixed.iter().flatten().count() > 14 {
        return Err(bad("at most 14 fixed colours"));
    }
    let bg_slot = q.get("bg").and_then(|v| usize::from_str_radix(v, 16).ok()).unwrap_or(15).min(15);
    let params = video::VideoParams {
        id,
        start: num(&q, "start", 0.0f64).max(0.0),
        w,
        h: hh,
        fps: num(&q, "fps", 10u32).clamp(1, 20),
        bg: fixed[bg_slot].unwrap_or(0),
        fixed,
        dither: num(&q, "dither", 0.5f32).clamp(0.0, 1.0),
        sb: sponsorblock::parse_categories(q.get("sb").map(String::as_str).unwrap_or("")),
    };
    Ok(ws.max_message_size(1 << 16).on_upgrade(move |sock| video::handle(sock, s, params)))
}

#[tokio::main]
async fn main() {
    let mut cfg = Config::from_env();
    if cfg.autoupdate {
        self_update::on_start(&cfg.update_repo).await;
    }
    if let Some(dir) = cfg.ytdlp_dir.clone() {
        let mut dir = std::path::PathBuf::from(dir);
        if dir.is_relative() {
            if let Ok(cwd) = std::env::current_dir() {
                dir = cwd.join(dir);
            }
        }
        if cfg.ytdlp_autoupdate || !ytdlp_update::exe_path(&dir).exists() {
            match ytdlp_update::ensure(&dir).await {
                Ok(Some(_)) => {}
                Ok(None) => good!("yt-dlp", "up to date"),
                Err(e) => fail!("yt-dlp", "install/update failed: {e:#}"),
            }
        }
        if std::env::var("CCYT_YTDLP").map_or(true, |v| v.trim().is_empty()) {
            cfg.ytdlp = ytdlp_update::exe_path(&dir).to_string_lossy().into_owned();
        }
        if cfg.ytdlp_autoupdate {
            ytdlp_update::spawn_auto_update(dir);
        }
    }
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("Mozilla/5.0 (X11; Linux x86_64) ccyt-server")
        .build()
        .expect("http client");
    let state = Arc::new(AppState {
        yt: ytdlp::YtDlp::new(cfg.clone()),
        cfg: cfg.clone(),
        http,
        images: Mutex::new(HashMap::new()),
        thumbs: Mutex::new(HashMap::new()),
        cache: cache::MediaCache::new(cfg.cache_dir.clone().into(), cfg.cache_mb),
        sb: sponsorblock::SponsorBlock::new(),
        active: Default::default(),
        web: web::Web::new(cfg.web_file.clone().into(), cfg.trust_proxy, &cfg.admins),
        playlists: playlists::Playlists::new(
            std::env::var("CCYT_PLAYLIST_FILE")
                .map(Into::into)
                .unwrap_or_else(|_| std::path::Path::new(&cfg.web_file).with_file_name("playlists.json")),
        ),
        lyrics: lyrics::Lyrics::new(),
        db: db::Db::open(&std::env::var("CCYT_DB_FILE").map(Into::into).unwrap_or_else(|_| std::path::Path::new(&cfg.web_file).with_file_name("ccyt.db"))),
        offline_wake: tokio::sync::Notify::new(),
        offline_full: Default::default(),
        offline_failed: Default::default(),
    });
    state.web.load_history(state.db.history_load());
    tokio::spawn(offline::run(state.clone()));
    if cfg.autoupdate {
        self_update::spawn_periodic(cfg.update_repo.clone(), state.active.clone());
    }
    let cache_info = match &state.cache {
        Some(c) => format!("{} ({} MB)", c.dir().display(), cfg.cache_mb),
        None => "off".into(),
    };

    let app = Router::new()
        .route("/api/health", get(health))
        .route("/ytplayer.lua", get(lua_client))
        .route("/api/search", get(search))
        .route("/api/resolve", get(resolve))
        .route("/api/thumb", get(thumb))
        .route("/api/stream", get(stream))
        .route("/api/video", get(video_stream))
        .route("/api/related", get(related))
        .route("/api/prefetch", get(prefetch))
        .route("/api/lyrics", get(lyrics))
        .route("/api/control", get(web::control));
    let app = if cfg.web {
        app.route("/", get(web::index))
            .route("/app.js", get(web::app_js))
            .route("/app.css", get(web::app_css))
            .route("/api/web/login", post(web::login))
            .route("/api/web/verify", post(web::verify))
            .route("/api/web/logout", post(web::logout))
            .route("/api/web/password", post(web::password_set))
            .route("/api/web/login/password", post(web::password_login))
            .route("/api/web/signin", get(web::signin_info))
            .route("/api/web/passkey/register/start", post(web::passkey_register_start))
            .route("/api/web/passkey/register/finish", post(web::passkey_register_finish))
            .route("/api/web/passkey/login/start", post(web::passkey_login_start))
            .route("/api/web/passkey/login/finish", post(web::passkey_login_finish))
            .route("/api/web/passkey/remove", post(web::passkey_remove))
            .route("/api/web/state", get(web::state))
            .route("/api/web/computers", get(web::computers))
            .route("/api/web/events", get(web::events))
            .route("/api/web/suggest", get(web::suggest))
            .route("/api/web/history", get(web::history))
            .route("/api/web/lyrics", get(web::lyrics))
            .route("/api/web/playlists", get(web::playlists).post(web::playlist_cmd))
            .route("/api/web/playlist", get(web::playlist))
            .route("/api/web/search", get(web::search))
            .route("/api/web/cmd", post(web::cmd))
            .route("/api/web/computer", post(web::computer))
            .route("/api/web/groups", get(web::groups).post(web::group_cmd))
    } else {
        app
    };
    let app = app.with_state(state);

    let listener = tokio::net::TcpListener::bind(&cfg.bind).await.expect("failed to bind");
    let onoff = |b: bool| if b { "on" } else { "off" };
    info!("server", "version     {}", self_update::VERSION);
    info!("server", "API key     {}", if cfg.token.is_some() { "required (CCYT_TOKEN)" } else { "off (anyone can use the API)" });
    info!("server", "yt-dlp      {}", cfg.ytdlp);
    info!("server", "ffmpeg      {} (resampler: {})", cfg.ffmpeg, if cfg.audio_filter.contains("soxr") { "soxr" } else { "swr" });
    info!("server", "cache       {cache_info}");
    info!("server", "dashboard   {}", onoff(cfg.web));
    info!("server", "auto-update {}", onoff(cfg.autoupdate));
    info!("server", "music links {}", cfg.linkhop.as_deref().map_or("off".to_string(), |u| format!("via {u}")));
    if !cfg.admins.is_empty() {
        info!("server", "admins      {}", cfg.admins.join(", "));
    }
    // Pterodactyl waits for this line ("done" string of the egg): keep the prefix
    println!("ccyt listening on {} - ready. In Minecraft: wget http://<address>:<port>/ytplayer.lua", cfg.bind);
    axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
        .await
        .expect("server");
}
