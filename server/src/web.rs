//! Web dashboard: remote control for in-game players, with a login that proves you are
//! the Minecraft player.
//!
//! Control channel: every CC client keeps `WS /api/control?cid=..&secret=..&label=..` open.
//! It pushes its state (now playing, queue, settings) and receives commands.
//!
//! Login flow (no passwords):
//!  1. The browser posts a Minecraft name to /api/web/login.
//!  2. For every online player computer the server creates a random one-time code (40 bit,
//!     5 minutes, 5 attempts), stores only its hash and sends the code to that computer.
//!  3. The computer checks the player's rights and, with a Player Detector, that the player is
//!     nearby, then sends the code privately via the Chat Box: only that
//!     player sees it. Computers that refuse report back and their code is deleted at once.
//!  4. The browser posts name + code to /api/web/verify and gets a session cookie
//!     (HttpOnly, SameSite=Strict, 30 days) for that player.
//!
//! Rights: every computer reports its owner and users (settings on the computer, which also
//! re-checks every command). A signed-in player controls the computers that list them. A
//! computer without owner/users can only be controlled by sessions whose code came from it.
//! The owner manages users from the dashboard; an open computer can be claimed from it.
//!
//! Hardening: rate limits per IP and per name, sessions/secrets stored as SHA-256 hashes,
//! POSTs need the custom header X-CCYT-Web (forces a CORS preflight, which is never allowed),
//! strict CSP, the computer can sign out all its sessions. Use HTTPS (reverse proxy) when the
//! dashboard is reachable over an untrusted network: plain HTTP exposes the cookie.

use axum::extract::ws::{Message, WebSocket};
use axum::extract::{ConnectInfo, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

use crate::cctext::cc_text;
use crate::{ytdlp, AppState};

const SESSION_DAYS: u64 = 30;
const CODE_TTL: Duration = Duration::from_secs(300);
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789"; // no 0/O, 1/I

pub const INDEX_HTML: &str = include_str!("../web/index.html");
pub const APP_JS: &str = include_str!("../web/app.js");
pub const APP_CSS: &str = include_str!("../web/app.css");

struct Client {
    label: String,
    conn: u64,
    tx: mpsc::UnboundedSender<String>,
    state: Option<(Instant, Value)>,
    queue: Value,
    /// owner + users as reported by the computer (None until its first state)
    acl: Option<Acl>,
}

#[derive(Clone, Default, Debug, PartialEq)]
struct Acl {
    owner: Option<String>,
    users: Vec<String>,
}

impl Acl {
    fn from_state(v: &Value) -> Acl {
        let owner = v.get("owner").and_then(Value::as_str).filter(|s| valid_player(s)).map(String::from);
        let users = v
            .get("users")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).filter(|s| valid_player(s)).take(100).map(String::from).collect())
            .unwrap_or_default();
        Acl { owner, users }
    }
    fn open(&self) -> bool {
        self.owner.is_none() && self.users.is_empty()
    }
}

/// What a session may do on a computer: "owner", "user", "open" (unclaimed computer, code
/// came from it) or None.
fn access(sess: &Session, cid: &str, c: &Client) -> Option<&'static str> {
    match &c.acl {
        Some(acl) if !acl.open() => {
            let p = &sess.player;
            if acl.owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(p)) {
                Some("owner")
            } else if acl.users.iter().any(|u| u.eq_ignore_ascii_case(p)) {
                Some("user")
            } else {
                None
            }
        }
        _ => (sess.cid == cid).then_some("open"),
    }
}

struct Code {
    hash: String,
    cid: String,
    player_lc: String,
    player: String,
    req: u64,
    expires: Instant,
    attempts: u8,
}

#[derive(Clone)]
struct Session {
    cid: String,
    player: String,
    expires: u64, // unix seconds
}

pub struct Web {
    clients: Mutex<HashMap<String, Client>>,
    secrets: Mutex<HashMap<String, String>>, // cid -> sha256(secret)
    sessions: Mutex<HashMap<String, Session>>, // sha256(token) -> session
    codes: Mutex<Vec<Code>>,
    limits: Mutex<HashMap<String, Vec<Instant>>>,
    next_id: AtomicU64,
    /// one save at a time: concurrent saves shared the temp file and failed
    save_lock: Mutex<()>,
    file: PathBuf,
    trust_proxy: bool,
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn sha_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Cryptographically secure random bytes from the kernel.
fn random_bytes(n: usize) -> Vec<u8> {
    use std::io::Read;
    let mut buf = vec![0u8; n];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buf)).expect("/dev/urandom");
    buf
}

fn random_code() -> String {
    // 8 chars of a 32-char alphabet = 40 bit; rejection-free because 256 % 32 == 0
    random_bytes(8).iter().map(|b| CODE_ALPHABET[(*b % 32) as usize] as char).collect()
}

fn valid_player(s: &str) -> bool {
    (3..=16).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn valid_cid(s: &str) -> bool {
    (8..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl Web {
    pub fn new(file: PathBuf, trust_proxy: bool) -> Self {
        let mut secrets = HashMap::new();
        let mut sessions = HashMap::new();
        if let Ok(txt) = std::fs::read_to_string(&file) {
            if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                if let Some(m) = v.get("secrets").and_then(Value::as_object) {
                    for (k, h) in m {
                        if let Some(h) = h.as_str() {
                            secrets.insert(k.clone(), h.to_string());
                        }
                    }
                }
                let now = now_unix();
                if let Some(m) = v.get("sessions").and_then(Value::as_object) {
                    for (k, s) in m {
                        let (Some(cid), Some(player), Some(exp)) = (
                            s.get("cid").and_then(Value::as_str),
                            s.get("player").and_then(Value::as_str),
                            s.get("expires").and_then(Value::as_u64),
                        ) else {
                            continue;
                        };
                        if exp > now {
                            sessions.insert(k.clone(), Session { cid: cid.into(), player: player.into(), expires: exp });
                        }
                    }
                }
            }
        }
        Self {
            clients: Mutex::new(HashMap::new()),
            secrets: Mutex::new(secrets),
            sessions: Mutex::new(sessions),
            codes: Mutex::new(Vec::new()),
            limits: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            save_lock: Mutex::new(()),
            file,
            trust_proxy,
        }
    }

    fn save(&self) {
        let _guard = self.save_lock.lock().unwrap();
        let secrets = self.secrets.lock().unwrap().clone();
        let sessions: serde_json::Map<String, Value> = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .map(|(k, s)| (k.clone(), json!({"cid": s.cid, "player": s.player, "expires": s.expires})))
            .collect();
        let body = json!({ "secrets": secrets, "sessions": sessions }).to_string();
        let tmp = self.file.with_extension("tmp");
        let ok = std::fs::write(&tmp, body).and_then(|_| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
            }
            std::fs::rename(&tmp, &self.file)
        });
        if let Err(e) = ok {
            fail!("web", "cannot save {}: {e}", self.file.display());
        }
    }

    /// Sliding-window rate limit: at most `max` events per `window` for `key`.
    fn allow(&self, key: String, max: usize, window: Duration) -> bool {
        let mut l = self.limits.lock().unwrap();
        if l.len() > 10_000 {
            l.retain(|_, v| v.last().is_some_and(|t| t.elapsed() < Duration::from_secs(3600)));
        }
        let v = l.entry(key).or_default();
        v.retain(|t| t.elapsed() < window);
        if v.len() >= max {
            return false;
        }
        v.push(Instant::now());
        true
    }

    fn client_ip(&self, addr: SocketAddr, h: &HeaderMap) -> String {
        if self.trust_proxy {
            if let Some(ip) = h
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(',').next())
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                return ip.to_string();
            }
        }
        addr.ip().to_string()
    }

    fn session(&self, h: &HeaderMap) -> Option<Session> {
        let cookies = h.get("cookie")?.to_str().ok()?;
        let token = cookies.split(';').find_map(|c| c.trim().strip_prefix("ccyt_s="))?;
        if token.len() != 64 {
            return None;
        }
        let key = sha_hex(token);
        let s = self.sessions.lock().unwrap().get(&key).cloned()?;
        (s.expires > now_unix()).then_some(s)
    }

    fn send_to(&self, cid: &str, msg: Value) -> bool {
        match self.clients.lock().unwrap().get(cid) {
            Some(c) => c.tx.send(msg.to_string()).is_ok(),
            None => false,
        }
    }
}

// ------------------------------------------------------------ errors ------

fn err(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg }))).into_response()
}

/// POSTs must carry X-CCYT-Web: browsers only send custom headers cross-origin after a
/// CORS preflight, which this server never allows (CSRF protection on top of SameSite).
fn csrf_ok(h: &HeaderMap) -> bool {
    h.get("x-ccyt-web").and_then(|v| v.to_str().ok()) == Some("1")
}

// ------------------------------------------------------- static files ------

fn secure_headers(ct: &'static str, body: &'static str) -> Response {
    (
        [
            ("content-type", ct),
            (
                "content-security-policy",
                "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' https://i.ytimg.com; \
                 connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
            ),
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "no-referrer"),
            ("x-frame-options", "DENY"),
            ("cache-control", "no-cache"),
        ],
        body,
    )
        .into_response()
}

pub async fn index() -> Response {
    secure_headers("text/html; charset=utf-8", INDEX_HTML)
}
pub async fn app_js() -> Response {
    secure_headers("text/javascript; charset=utf-8", APP_JS)
}
pub async fn app_css() -> Response {
    secure_headers("text/css; charset=utf-8", APP_CSS)
}

// ---------------------------------------------------- control channel ------

pub async fn control(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    h: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(e) = crate::auth(&s, &q, &h) {
        return e.into_response();
    }
    let (Some(cid), Some(secret)) = (q.get("cid").cloned(), q.get("secret").cloned()) else {
        return err(StatusCode::BAD_REQUEST, "cid and secret required");
    };
    if !valid_cid(&cid) || secret.len() < 16 || secret.len() > 128 {
        return err(StatusCode::BAD_REQUEST, "invalid cid/secret");
    }
    // trust on first use: a computer id belongs to whoever registered it first
    {
        let mut secrets = s.web.secrets.lock().unwrap();
        let hash = sha_hex(&secret);
        match secrets.get(&cid) {
            Some(known) if *known != hash => return err(StatusCode::FORBIDDEN, "wrong secret for this computer id"),
            Some(_) => {}
            None => {
                secrets.insert(cid.clone(), hash);
                drop(secrets);
                s.web.save();
            }
        }
    }
    let label: String = cc_text(q.get("label").map(String::as_str).unwrap_or("Player")).chars().take(40).collect();
    ws.max_message_size(1 << 20).on_upgrade(move |sock| control_loop(sock, s, cid, label))
}

async fn control_loop(mut ws: WebSocket, s: Arc<AppState>, cid: String, label: String) {
    let conn = s.web.next_id.fetch_add(1, Ordering::SeqCst);
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    s.web.clients.lock().unwrap().insert(
        cid.clone(),
        Client { label: label.clone(), conn, tx, state: None, queue: json!([]), acl: None },
    );
    info!("web", "computer \"{label}\" connected");
    loop {
        tokio::select! {
            out = rx.recv() => {
                let Some(out) = out else { break };
                if ws.send(Message::Text(out.into())).await.is_err() { break; }
            }
            msg = ws.recv() => {
                let Some(Ok(msg)) = msg else { break };
                let Message::Text(t) = msg else { continue };
                let Ok(v) = serde_json::from_str::<Value>(t.as_str()) else { continue };
                match v.get("type").and_then(Value::as_str) {
                    Some("state") => {
                        if let Some(c) = s.web.clients.lock().unwrap().get_mut(&cid) {
                            let acl = Acl::from_state(&v);
                            if c.acl.as_ref().is_some_and(|old| *old != acl) {
                                info!(
                                    "web",
                                    "\"{label}\" rights: owner {}, users: {}",
                                    acl.owner.as_deref().unwrap_or("-"),
                                    if acl.users.is_empty() { "-".to_string() } else { acl.users.join(", ") }
                                );
                            }
                            c.acl = Some(acl);
                            c.state = Some((Instant::now(), v));
                        }
                    }
                    Some("queue") => {
                        if let Some(c) = s.web.clients.lock().unwrap().get_mut(&cid) {
                            c.queue = v.get("queue").cloned().unwrap_or(json!([]));
                        }
                    }
                    Some("code_result") => {
                        // the computer refused (not nearby, not whitelisted, chat failed): drop the code
                        let req = v.get("req").and_then(Value::as_u64).unwrap_or(0);
                        let why: String = v.get("msg").and_then(Value::as_str).unwrap_or("?").chars().take(200).collect();
                        let mut codes = s.web.codes.lock().unwrap();
                        let player = codes.iter().find(|c| c.cid == cid && c.req == req).map(|c| c.player.clone()).unwrap_or_default();
                        if v.get("ok").and_then(Value::as_bool) == Some(true) {
                            good!("web", "login code for {player} sent by \"{label}\"");
                        } else {
                            codes.retain(|c| !(c.cid == cid && c.req == req));
                            info!("web", "\"{label}\" sent no login code to {player}: {why}");
                        }
                    }
                    Some("revoke_all") => {
                        s.web.sessions.lock().unwrap().retain(|_, x| x.cid != cid);
                        s.web.codes.lock().unwrap().retain(|c| c.cid != cid);
                        s.web.save();
                        warn!("web", "\"{label}\" signed out all web sessions that logged in through it");
                    }
                    _ => {}
                }
            }
        }
    }
    let mut clients = s.web.clients.lock().unwrap();
    if clients.get(&cid).is_some_and(|c| c.conn == conn) {
        clients.remove(&cid);
    }
    info!("web", "computer \"{label}\" disconnected");
}

// --------------------------------------------------------------- login ------

pub async fn login(
    State(s): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    let player = body.get("player").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if !valid_player(&player) {
        return err(StatusCode::BAD_REQUEST, "invalid Minecraft name");
    }
    let ip = s.web.client_ip(addr, &h);
    let lc = player.to_ascii_lowercase();
    if !s.web.allow(format!("login-ip:{ip}"), 5, Duration::from_secs(600)) {
        return err(StatusCode::TOO_MANY_REQUESTS, "too many login requests, try again in a few minutes");
    }
    if !s.web.allow(format!("login-name:{lc}"), 1, Duration::from_secs(30)) {
        return err(StatusCode::TOO_MANY_REQUESTS, "a code for this name was just requested, wait 30 seconds");
    }
    let targets: Vec<String> = s.web.clients.lock().unwrap().keys().cloned().collect();
    if targets.is_empty() {
        return err(StatusCode::SERVICE_UNAVAILABLE, "no player computer is online");
    }
    info!("web", "login code requested for {player} ({} computer(s) online)", targets.len());
    let mut codes = s.web.codes.lock().unwrap();
    codes.retain(|c| c.expires > Instant::now() && c.player_lc != lc);
    for cid in targets {
        let code = random_code();
        let req = s.web.next_id.fetch_add(1, Ordering::SeqCst);
        if s.web.send_to(&cid, json!({"type": "login", "req": req, "player": player, "code": format!("{}-{}", &code[..4], &code[4..])})) {
            codes.push(Code {
                hash: sha_hex(&code),
                cid,
                player_lc: lc.clone(),
                player: player.clone(),
                req,
                expires: Instant::now() + CODE_TTL,
                attempts: 5,
            });
        }
    }
    // same answer whether or not the player is near a computer (no presence oracle)
    Json(json!({"ok": true, "msg": "If you are near a player computer, you got a code in the chat."})).into_response()
}

pub async fn verify(
    State(s): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    let ip = s.web.client_ip(addr, &h);
    if !s.web.allow(format!("verify-ip:{ip}"), 20, Duration::from_secs(600)) {
        return err(StatusCode::TOO_MANY_REQUESTS, "too many attempts, try again later");
    }
    let lc = body.get("player").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase();
    let code: String = body
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let hash = sha_hex(&code);
    let found = {
        let mut codes = s.web.codes.lock().unwrap();
        codes.retain(|c| c.expires > Instant::now() && c.attempts > 0);
        match codes.iter().position(|c| c.player_lc == lc && c.hash == hash) {
            Some(i) => {
                let c = codes.remove(i);
                codes.retain(|x| x.player_lc != lc); // all other codes of this login are void
                Some(c)
            }
            None => {
                for c in codes.iter_mut().filter(|c| c.player_lc == lc) {
                    c.attempts = c.attempts.saturating_sub(1);
                }
                None
            }
        }
    };
    let Some(c) = found else {
        warn!("web", "wrong or expired login code for {lc} (from {ip})");
        return err(StatusCode::UNAUTHORIZED, "wrong or expired code");
    };
    let token: String = random_bytes(32).iter().map(|b| format!("{b:02x}")).collect();
    s.web.sessions.lock().unwrap().insert(
        sha_hex(&token),
        Session { cid: c.cid.clone(), player: c.player.clone(), expires: now_unix() + SESSION_DAYS * 86400 },
    );
    s.web.save();
    let label = s.web.clients.lock().unwrap().get(&c.cid).map(|x| x.label.clone()).unwrap_or_default();
    good!("web", "{} signed in (code from \"{label}\")", c.player);
    let secure = h.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https");
    let cookie = format!(
        "ccyt_s={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}{}",
        SESSION_DAYS * 86400,
        if secure { "; Secure" } else { "" }
    );
    ([("set-cookie", cookie)], Json(json!({"ok": true, "player": c.player}))).into_response()
}

pub async fn logout(State(s): State<Arc<AppState>>, h: HeaderMap) -> Response {
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    if let Some(token) = h
        .get("cookie")
        .and_then(|v| v.to_str().ok())
        .and_then(|c| c.split(';').find_map(|c| c.trim().strip_prefix("ccyt_s=")))
    {
        s.web.sessions.lock().unwrap().remove(&sha_hex(token));
        s.web.save();
    }
    ([("set-cookie", "ccyt_s=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0")], Json(json!({"ok": true})))
        .into_response()
}

// ------------------------------------------------------------- session ------

/// Online computers this session may control.
pub async fn computers(State(s): State<Arc<AppState>>, h: HeaderMap) -> Response {
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    let clients = s.web.clients.lock().unwrap();
    let mut list: Vec<Value> = clients
        .iter()
        .filter_map(|(cid, c)| {
            let role = access(&sess, cid, c)?;
            let playing = c.state.as_ref().and_then(|(_, v)| v.get("playing")).and_then(Value::as_bool) == Some(true);
            Some(json!({"cid": cid, "label": c.label, "role": role, "playing": playing}))
        })
        .collect();
    list.sort_by(|a, b| a["label"].as_str().cmp(&b["label"].as_str()));
    Json(json!({"player": sess.player, "computers": list})).into_response()
}

/// The computer a request is about: ?cid= / "cid" if given, else the one the code came from.
fn pick_cid(sess: &Session, wanted: Option<&str>) -> String {
    wanted.filter(|c| valid_cid(c)).unwrap_or(&sess.cid).to_string()
}

pub async fn state(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    let cid = pick_cid(&sess, q.get("cid").map(String::as_str));
    let clients = s.web.clients.lock().unwrap();
    let Some(c) = clients.get(&cid) else {
        return Json(json!({"player": sess.player, "cid": cid, "online": false})).into_response();
    };
    let Some(role) = access(&sess, &cid, c) else {
        return err(StatusCode::FORBIDDEN, "you have no rights on this computer");
    };
    let mut st = c.state.as_ref().map(|(t, v)| {
        let mut v = v.clone();
        // move the position forward by the age of the report
        if v.get("playing").and_then(Value::as_bool) == Some(true) {
            if let Some(p) = v.get("pos").and_then(Value::as_f64) {
                v["pos"] = json!(p + t.elapsed().as_secs_f64());
            }
        }
        v
    });
    if let Some(v) = st.as_mut() {
        v["queue"] = c.queue.clone();
    }
    let acl = c.acl.clone().unwrap_or_default();
    Json(json!({
        "player": sess.player, "cid": cid, "label": c.label, "online": true, "role": role,
        "owner": acl.owner, "users": acl.users, "state": st,
    }))
    .into_response()
}

pub async fn search(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    if s.web.session(&h).is_none() {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    }
    let Some(query) = q.get("q").filter(|v| !v.trim().is_empty()) else {
        return err(StatusCode::BAD_REQUEST, "missing q");
    };
    match s.yt.resolve(query, 20).await {
        Ok(r) => Json(json!(r)).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, &e.to_string()),
    }
}

/// Only known commands with checked fields are forwarded to the computer.
fn sanitize_cmd(v: &Value) -> Option<Value> {
    let cmd = v.get("cmd")?.as_str()?;
    let num = |k: &str| v.get(k).and_then(Value::as_f64).filter(|x| x.is_finite());
    let id = || v.get("id").and_then(Value::as_str).filter(|x| ytdlp::valid_id(x)).map(String::from);
    Some(match cmd {
        "toggle" | "next" | "prev" | "clear" => json!({ "cmd": cmd }),
        "perm" => {
            let action = v.get("action")?.as_str()?;
            match action {
                "claim" => json!({ "cmd": cmd, "action": action }),
                "add" | "remove" | "owner" => {
                    let player = v.get("player")?.as_str().map(str::trim).filter(|p| valid_player(p))?;
                    json!({ "cmd": cmd, "action": action, "player": player })
                }
                _ => return None,
            }
        }
        "seek" => json!({ "cmd": cmd, "pos": num("pos")?.max(0.0) }),
        "volume" => json!({ "cmd": cmd, "value": num("value")?.clamp(0.0, 3.0) }),
        "jump" | "remove" => json!({ "cmd": cmd, "index": num("index")? as u64, "id": id()? }),
        "set" => {
            let key = v.get("key")?.as_str()?;
            let val = v.get("value")?;
            match key {
                "loop" => {
                    let s = val.as_str().filter(|s| matches!(*s, "off" | "all" | "one"))?;
                    json!({ "cmd": cmd, "key": key, "value": s })
                }
                "shuffle" | "autoplay" | "sponsorblock" | "video" | "spatial" => {
                    json!({ "cmd": cmd, "key": key, "value": val.as_bool()? })
                }
                _ => return None,
            }
        }
        "add" => {
            let mode = v.get("mode").and_then(Value::as_str).filter(|m| matches!(*m, "queue" | "next" | "now"))?;
            let tracks: Vec<Value> = v
                .get("tracks")?
                .as_array()?
                .iter()
                .take(500)
                .filter_map(|t| {
                    let id = t.get("id")?.as_str().filter(|x| ytdlp::valid_id(x))?;
                    let text = |k: &str| {
                        cc_text(t.get(k).and_then(Value::as_str).unwrap_or("")).chars().take(200).collect::<String>()
                    };
                    Some(json!({
                        "id": id, "title": text("title"), "author": text("author"),
                        "duration": t.get("duration").and_then(Value::as_f64),
                    }))
                })
                .collect();
            if tracks.is_empty() {
                return None;
            }
            json!({ "cmd": cmd, "mode": mode, "tracks": tracks })
        }
        _ => return None,
    })
}

pub async fn cmd(State(s): State<Arc<AppState>>, h: HeaderMap, Json(body): Json<Value>) -> Response {
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    let Some(mut c) = sanitize_cmd(&body) else {
        return err(StatusCode::BAD_REQUEST, "invalid command");
    };
    let cid = pick_cid(&sess, body.get("cid").and_then(Value::as_str));
    let (role, label) = {
        let clients = s.web.clients.lock().unwrap();
        let Some(client) = clients.get(&cid) else {
            return err(StatusCode::SERVICE_UNAVAILABLE, "the player computer is offline");
        };
        (access(&sess, &cid, client), client.label.clone())
    };
    let Some(role) = role else {
        return err(StatusCode::FORBIDDEN, "you have no rights on this computer");
    };
    if c["cmd"] == "perm" {
        let ok = match c["action"].as_str() {
            Some("claim") => role == "open",
            _ => role == "owner",
        };
        if !ok {
            return err(StatusCode::FORBIDDEN, "only the owner of this computer can change rights");
        }
        good!(
            "web",
            "{} on \"{label}\": rights {} {}",
            sess.player,
            c["action"].as_str().unwrap_or(""),
            c["player"].as_str().unwrap_or(&sess.player)
        );
    } else if !matches!(c["cmd"].as_str(), Some("volume" | "seek")) {
        info!("web", "{} on \"{label}\": {}", sess.player, describe(&c));
    }
    c["type"] = json!("cmd");
    c["by"] = json!(sess.player);
    if s.web.send_to(&cid, c) {
        Json(json!({"ok": true})).into_response()
    } else {
        err(StatusCode::SERVICE_UNAVAILABLE, "the player computer is offline")
    }
}

/// Short text for the log
fn describe(c: &Value) -> String {
    match c["cmd"].as_str().unwrap_or("") {
        "add" => {
            let n = c["tracks"].as_array().map_or(0, Vec::len);
            let what = if n == 1 {
                format!("\"{}\"", crate::log::short(c["tracks"][0]["title"].as_str().unwrap_or("?"), 60))
            } else {
                format!("{n} tracks")
            };
            match c["mode"].as_str() {
                Some("now") => format!("play {what} now"),
                Some("next") => format!("play {what} next"),
                _ => format!("queue {what}"),
            }
        }
        "set" => format!("{} = {}", c["key"].as_str().unwrap_or("?"), c["value"]),
        "toggle" => "play/pause".into(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_names() {
        let c = random_code();
        assert_eq!(c.len(), 8);
        assert!(c.bytes().all(|b| CODE_ALPHABET.contains(&b)));
        assert_ne!(random_code(), random_code());
        assert!(valid_player("Notch") && valid_player("a_b_c") && !valid_player("ab") && !valid_player("x y z"));
    }

    #[test]
    fn commands() {
        assert!(sanitize_cmd(&json!({"cmd": "rm -rf"})).is_none());
        assert_eq!(sanitize_cmd(&json!({"cmd": "volume", "value": 9})).unwrap()["value"], 3.0);
        assert!(sanitize_cmd(&json!({"cmd": "set", "key": "evil", "value": true})).is_none());
        let a = sanitize_cmd(&json!({"cmd": "add", "mode": "now", "tracks": [
            {"id": "dQw4w9WgXcQ", "title": "Кино", "x": 1}, {"id": "bad"}]}))
        .unwrap();
        assert_eq!(a["tracks"].as_array().unwrap().len(), 1);
        assert_eq!(a["tracks"][0]["title"], "Kino");
        assert!(a["tracks"][0].get("x").is_none());
        assert!(sanitize_cmd(&json!({"cmd": "perm", "action": "add", "player": "a b"})).is_none());
        assert_eq!(sanitize_cmd(&json!({"cmd": "perm", "action": "add", "player": "Steve"})).unwrap()["player"], "Steve");
    }

    #[test]
    fn rights() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut c = Client { label: "x".into(), conn: 1, tx, state: None, queue: json!([]), acl: None };
        let sess = |p: &str, cid: &str| Session { cid: cid.into(), player: p.into(), expires: 0 };
        // unknown / open computer: only sessions whose code came from it
        assert_eq!(access(&sess("Steve", "pc1"), "pc1", &c), Some("open"));
        assert_eq!(access(&sess("Steve", "pc2"), "pc1", &c), None);
        c.acl = Some(Acl::from_state(&json!({"owner": "Steve", "users": ["Alex", "bad name"]})));
        assert_eq!(c.acl.as_ref().unwrap().users, vec!["Alex"]);
        assert_eq!(access(&sess("steve", "pc2"), "pc1", &c), Some("owner"));
        assert_eq!(access(&sess("ALEX", "pc2"), "pc1", &c), Some("user"));
        assert_eq!(access(&sess("Herobrine", "pc1"), "pc1", &c), None);
    }
}
