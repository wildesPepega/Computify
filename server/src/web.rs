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
//! Rights (like Discord): every computer reports its owner and rules (settings on the computer,
//! which also re-checks every command). A rule allows / denies single rights (play, queue,
//! volume, settings, ingame, manage) for everyone, a group or a player; order everyone ->
//! groups -> player, deny before allow. The owner has every right. Groups (name, color,
//! members) live on this server and are pushed to the computers. Server admins (CCYT_ADMINS)
//! have every right everywhere. A computer without owner/rules can only be controlled by
//! sessions whose code came from it; it can be claimed from the dashboard.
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
use tokio::sync::{broadcast, mpsc};

use crate::cctext::cc_text;
use crate::{ytdlp, AppState};

const SESSION_DAYS: u64 = 30;
const CODE_TTL: Duration = Duration::from_secs(300);
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789"; // no 0/O, 1/I

pub const INDEX_HTML: &str = include_str!("../web/index.html");
pub const APP_JS: &str = include_str!("../web/app.js");
pub const APP_CSS: &str = include_str!("../web/app.css");

struct Client {
    /// the name shown in the dashboard: set there, or the label the computer reports
    label: String,
    icon: String,
    /// the label the computer itself reports (os.getComputerLabel)
    reported: String,
    conn: u64,
    tx: mpsc::UnboundedSender<String>,
    state: Option<(Instant, Value)>,
    queue: Value,
    /// owner + rules as reported by the computer (None until its first state)
    acl: Option<Acl>,
    /// last save of the player state in the database (time, signature)
    saved: Option<(Instant, String)>,
}

/// What is saved of a computer's player (restored after it restarts): built from its last
/// state report and queue.
fn saved_state(state: &Value, queue: &Value) -> Value {
    let mut v = json!({"queue": queue, "saved": now_unix()});
    for k in ["idx", "pos", "playing", "shuffle", "loop", "autoplay", "volume"] {
        if let Some(x) = state.get(k) {
            v[k] = x.clone();
        }
    }
    v
}

/// Signature of what must be saved at once when it changes (track, position in the queue, queue).
fn save_sig(state: &Value, queue: &Value) -> String {
    let ids: Vec<&str> = queue.as_array().map(|q| q.iter().filter_map(|t| t["id"].as_str()).collect()).unwrap_or_default();
    format!("{}|{}|{}|{}|{}", state["idx"], state["track"], state["playing"], state["shuffle"], ids.join(","))
        + &format!("|{}|{}", state["loop"], state["volume"])
}

/// Saving: at once when the signature changed, otherwise at most every 5 s.
fn save_due(last: Option<&(Instant, String)>, sig: &str, now: Instant) -> bool {
    match last {
        None => true,
        Some((t, old)) => old != sig || now.duration_since(*t) >= Duration::from_secs(5),
    }
}

/// icons a computer can get in the dashboard
pub const PC_ICONS: [&str; 12] = ["speaker", "tv", "home", "bed", "kitchen", "music", "party", "work", "tree", "castle", "boat", "pickaxe"];

/// A computer name set in the dashboard: CC-safe, at most 32 characters; "" = use the label of the computer.
fn clean_pc_name(s: &str) -> Option<String> {
    let n = cc_text(s).trim().to_string();
    (n.chars().count() <= 32).then_some(n)
}

pub const FLAGS: [&str; 6] = ["play", "queue", "volume", "settings", "ingame", "manage"];
const ALL: u8 = 0b11_1111;
/// rights of the "users" of v1.6 computers: everything but managing rights
const LEGACY_USER: u8 = ALL & !(1 << 5);
pub const COLORS: [&str; 16] = [
    "white", "orange", "magenta", "lightBlue", "yellow", "lime", "pink", "gray", "lightGray", "cyan", "purple", "blue",
    "brown", "green", "red", "black",
];

fn flag_bit(name: &str) -> Option<u8> {
    FLAGS.iter().position(|f| *f == name).map(|i| 1 << i)
}
fn flags_from(v: Option<&Value>) -> u8 {
    v.and_then(Value::as_array).map_or(0, |a| a.iter().filter_map(Value::as_str).filter_map(flag_bit).fold(0, |x, b| x | b))
}
fn flag_names(f: u8) -> Vec<&'static str> {
    FLAGS.iter().enumerate().filter(|(i, _)| f & (1 << i) != 0).map(|(_, n)| *n).collect()
}
/// "everyone", a Minecraft name or "g:<group id>"
fn valid_who(s: &str) -> bool {
    s == "everyone"
        || valid_player(s)
        || s.strip_prefix("g:").is_some_and(|g| (1..=32).contains(&g.len()) && g.bytes().all(|b| b.is_ascii_hexdigit()))
}
/// "@DJs" for group rules, else the name
fn who_label(who: &str, groups: &HashMap<String, Group>) -> String {
    match who.strip_prefix("g:") {
        Some(g) => groups.get(g).map_or("@(deleted group)".to_string(), |g| format!("@{}", g.name)),
        None => who.to_string(),
    }
}

/// "play+queue -volume"
fn rule_text(allow: u8, deny: u8) -> String {
    let mut t = flag_names(allow).join("+");
    for d in flag_names(deny) {
        t.push_str(&format!("{}-{d}", if t.is_empty() { "" } else { " " }));
    }
    if t.is_empty() { "-".into() } else { t }
}

/// Flag needed for a (sanitized) command.
fn cmd_flag(c: &Value) -> u8 {
    let name = match c["cmd"].as_str().unwrap_or("") {
        "toggle" | "next" | "prev" | "seek" | "jump" => "play",
        "add" | "remove" | "clear" | "move" | "removemany" => "queue",
        "alarm" => "settings",
        "volume" => "volume",
        "set" if matches!(c["key"].as_str(), Some("loop" | "shuffle")) => "play",
        "set" => "settings",
        _ => "manage",
    };
    flag_bit(name).unwrap_or(ALL)
}

#[derive(Clone, Debug, PartialEq)]
struct Rule {
    who: String,
    allow: u8,
    deny: u8,
}

#[derive(Clone, Default, Debug, PartialEq)]
struct Acl {
    owner: Option<String>,
    rules: Vec<Rule>,
}

#[derive(Clone, Debug)]
struct Group {
    name: String,
    color: String,
    owner: String,
    members: Vec<String>,
}

impl Group {
    fn has(&self, p: &str) -> bool {
        self.members.iter().any(|m| m.eq_ignore_ascii_case(p))
    }
}

impl Acl {
    fn from_state(v: &Value) -> Acl {
        let owner = v.get("owner").and_then(Value::as_str).filter(|s| valid_player(s)).map(String::from);
        let rules = match v.get("rules").and_then(Value::as_array) {
            Some(a) => a
                .iter()
                .filter_map(|r| {
                    let who = r.get("who")?.as_str().filter(|w| valid_who(w))?;
                    Some(Rule { who: who.to_string(), allow: flags_from(r.get("allow")), deny: flags_from(r.get("deny")) })
                })
                .take(200)
                .collect(),
            // v1.6 computers: owner + users
            None => v
                .get("users")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .filter(|s| valid_player(s))
                        .take(100)
                        .map(|u| Rule { who: u.to_string(), allow: LEGACY_USER, deny: 0 })
                        .collect()
                })
                .unwrap_or_default(),
        };
        Acl { owner, rules }
    }
    fn open(&self) -> bool {
        self.owner.is_none() && self.rules.is_empty()
    }
    fn is_owner(&self, p: &str) -> bool {
        self.owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(p))
    }
    fn rule(&self, who: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.who.eq_ignore_ascii_case(who))
    }
    /// Rights of a player: everyone -> groups -> own rule, each deny before allow.
    fn resolve(&self, p: &str, groups: &HashMap<String, Group>) -> u8 {
        if self.is_owner(p) {
            return ALL;
        }
        let apply = |f: &mut u8, rs: &[&Rule]| {
            for r in rs {
                *f &= !r.deny;
            }
            for r in rs {
                *f |= r.allow;
            }
        };
        let everyone: Vec<&Rule> = self.rules.iter().filter(|r| r.who == "everyone").collect();
        let grp: Vec<&Rule> = self
            .rules
            .iter()
            .filter(|r| r.who.strip_prefix("g:").and_then(|g| groups.get(g)).is_some_and(|g| g.has(p)))
            .collect();
        let own: Vec<&Rule> = self.rules.iter().filter(|r| r.who.eq_ignore_ascii_case(p)).collect();
        let mut f = 0;
        apply(&mut f, &everyone);
        apply(&mut f, &grp);
        apply(&mut f, &own);
        f
    }
}

/// What a session may do on a computer: role ("admin", "owner", "member", "open" = unclaimed
/// computer whose code it was) and rights. None = nothing.
fn access(sess: &Session, cid: &str, c: &Client, groups: &HashMap<String, Group>, admin: bool) -> Option<(&'static str, u8)> {
    if admin {
        return Some(("admin", ALL));
    }
    match &c.acl {
        Some(acl) if !acl.open() => {
            if acl.is_owner(&sess.player) {
                return Some(("owner", ALL));
            }
            let f = acl.resolve(&sess.player, groups);
            (f != 0).then_some(("member", f))
        }
        _ => (sess.cid == cid).then_some(("open", ALL)),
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
    /// group id -> group
    groups: Mutex<HashMap<String, Group>>,
    /// multiroom: follower cid -> leader cid
    links: Mutex<HashMap<String, String>>,
    /// set in the dashboard: cid -> (name, icon); an empty name keeps the computer's own label
    names: Mutex<HashMap<String, (String, String)>>,
    /// live updates for open dashboards: (kind, cid). kinds: state, queue, computers, groups;
    /// cid "*" = every computer
    events: broadcast::Sender<(&'static str, String)>,
    /// recently played per computer (newest last)
    history: Mutex<HashMap<String, std::collections::VecDeque<Value>>>,
    /// skip votes per computer: (track id, voters)
    votes: Mutex<HashMap<String, (String, Vec<String>)>>,
    /// server admins (lowercase), CCYT_ADMINS
    admins: Vec<String>,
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
    pub fn new(file: PathBuf, trust_proxy: bool, admins: &[String]) -> Self {
        let mut secrets = HashMap::new();
        let mut sessions = HashMap::new();
        let mut groups = HashMap::new();
        let mut links = HashMap::new();
        let mut names = HashMap::new();
        if let Ok(txt) = std::fs::read_to_string(&file) {
            if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                if let Some(m) = v.get("secrets").and_then(Value::as_object) {
                    for (k, h) in m {
                        if let Some(h) = h.as_str() {
                            secrets.insert(k.clone(), h.to_string());
                        }
                    }
                }
                if let Some(m) = v.get("groups").and_then(Value::as_object) {
                    for (id, g) in m {
                        let text = |k: &str| g.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                        let members = g
                            .get("members")
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_str).filter(|p| valid_player(p)).map(String::from).collect())
                            .unwrap_or_default();
                        groups.insert(
                            id.clone(),
                            Group { name: text("name"), color: text("color"), owner: text("owner"), members },
                        );
                    }
                }
                if let Some(m) = v.get("links").and_then(Value::as_object) {
                    for (f, l) in m {
                        if let Some(l) = l.as_str().filter(|l| valid_cid(l)) {
                            links.insert(f.clone(), l.to_string());
                        }
                    }
                }
                if let Some(m) = v.get("computers").and_then(Value::as_object) {
                    for (cid, c) in m {
                        let name = c.get("name").and_then(Value::as_str).and_then(clean_pc_name).unwrap_or_default();
                        let icon = c.get("icon").and_then(Value::as_str).filter(|i| PC_ICONS.contains(i)).unwrap_or("speaker");
                        if valid_cid(cid) {
                            names.insert(cid.clone(), (name, icon.to_string()));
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
            groups: Mutex::new(groups),
            links: Mutex::new(links),
            names: Mutex::new(names),
            events: broadcast::channel(512).0,
            history: Mutex::new(HashMap::new()),
            votes: Mutex::new(HashMap::new()),
            admins: admins.iter().filter(|a| valid_player(a)).map(|a| a.to_ascii_lowercase()).collect(),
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
        let groups: serde_json::Map<String, Value> = self
            .groups
            .lock()
            .unwrap()
            .iter()
            .map(|(k, g)| (k.clone(), json!({"name": g.name, "color": g.color, "owner": g.owner, "members": g.members})))
            .collect();
        let links = self.links.lock().unwrap().clone();
        let names: serde_json::Map<String, Value> = self
            .names
            .lock()
            .unwrap()
            .iter()
            .map(|(k, (n, i))| (k.clone(), json!({"name": n, "icon": i})))
            .collect();
        let body =
            json!({ "secrets": secrets, "sessions": sessions, "groups": groups, "links": links, "computers": names }).to_string();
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

    fn is_admin(&self, p: &str) -> bool {
        self.admins.iter().any(|a| a.eq_ignore_ascii_case(p))
    }

    fn groups(&self) -> HashMap<String, Group> {
        self.groups.lock().unwrap().clone()
    }

    /// Group members + admins for the computers' own rights checks.
    fn groups_msg(&self) -> String {
        let g: serde_json::Map<String, Value> = self
            .groups()
            .into_iter()
            .map(|(id, g)| (id, json!({"name": g.name, "members": g.members})))
            .collect();
        json!({"type": "groups", "groups": g, "admins": self.admins}).to_string()
    }

    fn push_groups(&self) {
        let msg = self.groups_msg();
        for c in self.clients.lock().unwrap().values() {
            let _ = c.tx.send(msg.clone());
        }
    }

    /// History saved in the database (at start).
    pub fn load_history(&self, h: HashMap<String, std::collections::VecDeque<Value>>) {
        *self.history.lock().unwrap() = h;
    }

    pub fn notify(&self, kind: &'static str, cid: &str) {
        let _ = self.events.send((kind, cid.to_string()));
    }

    fn leader_of(&self, cid: &str) -> Option<String> {
        self.links.lock().unwrap().get(cid).cloned()
    }

    fn followers(&self, leader: &str) -> Vec<String> {
        self.links.lock().unwrap().iter().filter(|(_, l)| *l == leader).map(|(f, _)| f.clone()).collect()
    }

    /// Hands the leader's position (and with `queue` its queue) on to the given followers.
    fn relay(&self, leader: &str, to: &[String], queue: bool) {
        if to.is_empty() {
            return;
        }
        let clients = self.clients.lock().unwrap();
        let msgs: Vec<String> = match clients.get(leader) {
            None => vec![json!({"type": "sync", "offline": true}).to_string()],
            Some(c) => {
                let mut m = Vec::new();
                if queue {
                    m.push(json!({"type": "syncqueue", "queue": c.queue}).to_string());
                }
                if let Some((_, st)) = &c.state {
                    let mut sync = json!({"type": "sync"});
                    for k in ["playing", "pos", "epoch", "started", "idx", "track", "nextid", "dur", "crossfade", "sb"] {
                        if let Some(x) = st.get(k) {
                            sync[k] = x.clone();
                        }
                    }
                    m.push(sync.to_string());
                }
                m
            }
        };
        for f in to {
            if let Some(c) = clients.get(f) {
                for m in &msgs {
                    let _ = c.tx.send(m.clone());
                }
            }
        }
    }

    /// Tells a computer whom it follows (and sends the leader's current state).
    fn send_follow(&self, cid: &str) {
        let leader = self.leader_of(cid);
        let label = leader.as_ref().and_then(|l| self.clients.lock().unwrap().get(l).map(|c| c.label.clone()));
        self.send_to(cid, json!({"type": "follow", "leader": leader, "label": label}));
        if let Some(l) = leader {
            self.relay(&l, &[cid.to_string()], true);
        }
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
/// CC:Tweaked writes an empty Lua table as `{}`: turn the list fields a computer sends back
/// into lists, so an empty queue (or no alarms) reaches the dashboard as `[]`.
fn fix_lua_lists(v: &mut Value) {
    for k in ["queue", "alarms", "rules", "tracks"] {
        if v.get(k).is_some_and(|x| !x.is_array()) {
            v[k] = json!([]);
        }
    }
}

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

async fn control_loop(mut ws: WebSocket, s: Arc<AppState>, cid: String, reported: String) {
    let conn = s.web.next_id.fetch_add(1, Ordering::SeqCst);
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let _ = tx.send(s.web.groups_msg());
    let (label, icon) = s.web.display_name(&cid, &reported);
    s.web.clients.lock().unwrap().insert(
        cid.clone(),
        Client { label: label.clone(), icon, reported: reported.clone(), conn, tx, state: None, queue: json!([]), acl: None, saved: None },
    );
    info!("web", "computer \"{label}\" connected");
    s.web.notify("computers", &cid);
    if s.web.leader_of(&cid).is_some() {
        s.web.send_follow(&cid);
    }
    loop {
        tokio::select! {
            out = rx.recv() => {
                let Some(out) = out else { break };
                if ws.send(Message::Text(out.into())).await.is_err() { break; }
            }
            msg = ws.recv() => {
                let Some(Ok(msg)) = msg else { break };
                let Message::Text(t) = msg else { continue };
                let Ok(mut v) = serde_json::from_str::<Value>(t.as_str()) else { continue };
                fix_lua_lists(&mut v);
                // written to the database after the client lock is released
                let mut to_save: Option<Value> = None;
                let mut hist_new: Option<Value> = None;
                match v.get("type").and_then(Value::as_str) {
                    Some("state") => {
                        if let Some(c) = s.web.clients.lock().unwrap().get_mut(&cid) {
                            let acl = Acl::from_state(&v);
                            if c.acl.as_ref().is_some_and(|old| *old != acl) {
                                let groups = s.web.groups();
                                let rules: Vec<String> = acl
                                    .rules
                                    .iter()
                                    .map(|r| format!("{} {}", who_label(&r.who, &groups), rule_text(r.allow, r.deny)))
                                    .collect();
                                info!(
                                    "web",
                                    "\"{label}\" rights: owner {}, rules: {}",
                                    acl.owner.as_deref().unwrap_or("-"),
                                    if rules.is_empty() { "-".to_string() } else { rules.join(", ") }
                                );
                            }
                            let playing = |x: Option<&Value>| x.and_then(|v| v.get("playing")).and_then(Value::as_bool);
                            let changed = playing(c.state.as_ref().map(|x| &x.1)) != playing(Some(&v));
                            // history: every track that starts playing
                            if let (Some(tid), Some(true)) = (v.get("track").and_then(Value::as_str), playing(Some(&v))) {
                                let mut hist = s.web.history.lock().unwrap();
                                let h = hist.entry(cid.clone()).or_default();
                                if h.back().and_then(|e| e["id"].as_str()) != Some(tid) {
                                    let entry = c.queue.as_array().and_then(|q| q.iter().find(|t| t["id"].as_str() == Some(tid)));
                                    if let Some(e) = entry {
                                        let mut e = e.clone();
                                        e["t"] = json!(now_unix());
                                        h.push_back(e.clone());
                                        if h.len() > 100 {
                                            h.pop_front();
                                        }
                                        hist_new = Some(e);
                                        s.web.notify("history", &cid);
                                    }
                                }
                            }
                            c.acl = Some(acl);
                            let sig = save_sig(&v, &c.queue);
                            if save_due(c.saved.as_ref(), &sig, Instant::now()) {
                                to_save = Some(saved_state(&v, &c.queue));
                                c.saved = Some((Instant::now(), sig));
                            }
                            c.state = Some((Instant::now(), v));
                            if changed {
                                s.web.notify("computers", &cid);
                            }
                        }
                        s.web.notify("state", &cid);
                        s.web.relay(&cid, &s.web.followers(&cid), false);
                    }
                    Some("queue") => {
                        if let Some(c) = s.web.clients.lock().unwrap().get_mut(&cid) {
                            c.queue = v.get("queue").cloned().unwrap_or(json!([]));
                            if let Some((_, st)) = &c.state {
                                let sig = save_sig(st, &c.queue);
                                if save_due(c.saved.as_ref(), &sig, Instant::now()) {
                                    to_save = Some(saved_state(st, &c.queue));
                                    c.saved = Some((Instant::now(), sig));
                                }
                            }
                        }
                        s.web.notify("queue", &cid);
                        s.web.relay(&cid, &s.web.followers(&cid), true);
                    }
                    Some("restore") => {
                        // the computer just started with an empty queue: its last saved state
                        let mut m = s.db.state_get(&cid).unwrap_or_else(|| json!({}));
                        m["type"] = json!("restore");
                        if m["queue"].as_array().is_some_and(|q| !q.is_empty()) {
                            info!("web", "\"{label}\" restores its queue ({} tracks)", m["queue"].as_array().map_or(0, Vec::len));
                        }
                        s.web.send_to(&cid, m);
                    }
                    Some("fwd") => {
                        // multiroom: a control on a follower acts on its leader
                        let Some(leader) = s.web.leader_of(&cid) else { continue };
                        let Some(mut c) = v.get("cmd").and_then(sanitize_cmd) else { continue };
                        if matches!(c["cmd"].as_str(), Some("perm" | "set" | "volume")) {
                            continue;
                        }
                        info!("web", "\"{label}\" (multiroom): {}", describe(&c));
                        c["type"] = json!("cmd");
                        c["by"] = json!(label);
                        c["sync"] = json!(true);
                        s.web.send_to(&leader, c);
                    }
                    Some("playlists") => {
                        // in-game playlist menu: what this computer's owner and groups may see
                        let acl = s.web.clients.lock().unwrap().get(&cid).and_then(|c| c.acl.clone()).unwrap_or_default();
                        let groups = s.web.groups();
                        let in_rules = |g: &str| acl.rules.iter().any(|r| r.who.strip_prefix("g:") == Some(g));
                        let mut list: Vec<Value> = s
                            .playlists
                            .map
                            .lock()
                            .unwrap()
                            .iter()
                            .filter(|(_, p)| {
                                p.share == "public"
                                    || acl.owner.as_deref().is_some_and(|o| p.is_owner(o))
                                    || p.share.strip_prefix("g:").is_some_and(|g| in_rules(g) && groups.contains_key(g))
                            })
                            .map(|(id, p)| json!({"id": id, "name": if p.fav { format!("{} (Favorites)", p.owner) } else { p.name.clone() }, "count": p.tracks.len()}))
                            .collect();
                        list.sort_by_key(|p| p["name"].as_str().unwrap_or("").to_lowercase());
                        list.truncate(60);
                        s.web.send_to(&cid, json!({"type": "playlists", "list": list}));
                    }
                    Some("playlist") => {
                        let id = v.get("id").and_then(Value::as_str).unwrap_or("");
                        let msg = s.playlists.map.lock().unwrap().get(id).map(|p| {
                            let tracks: Vec<Value> = p.tracks.iter().take(500).map(crate::playlists::PTrack::json).collect();
                            json!({"type": "playlist", "id": id, "name": p.name, "tracks": tracks, "req": v.get("req")})
                        });
                        let msg = msg.unwrap_or_else(|| json!({"type": "playlist", "id": id, "error": "playlist not found", "req": v.get("req")}));
                        s.web.send_to(&cid, msg);
                    }
                    Some("unfollow") => {
                        s.web.notify("state", "*");
                        if s.web.links.lock().unwrap().remove(&cid).is_some() {
                            s.web.save();
                            info!("web", "\"{label}\" plays alone again (multiroom)");
                        }
                        s.web.send_follow(&cid);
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
                if let Some(e) = hist_new {
                    s.db.history_add(&cid, &e);
                }
                if let Some(st) = to_save {
                    s.db.state_save(&cid, &st);
                }
            }
        }
    }
    let removed = {
        let mut clients = s.web.clients.lock().unwrap();
        if clients.get(&cid).is_some_and(|c| c.conn == conn) { clients.remove(&cid) } else { None }
    };
    let gone = removed.is_some();
    // the computer went away (often: the Minecraft server stops): save its very last state
    if let Some(Client { state: Some((_, st)), queue, .. }) = &removed {
        s.db.state_save(&cid, &saved_state(st, queue));
    }
    if gone {
        s.web.relay(&cid, &s.web.followers(&cid), false);
        s.web.notify("computers", &cid);
        s.web.notify("state", &cid);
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

impl Web {
    /// Name and icon of a computer: the ones set in the dashboard, else its own label.
    fn display_name(&self, cid: &str, reported: &str) -> (String, String) {
        match self.names.lock().unwrap().get(cid) {
            Some((n, i)) => (if n.is_empty() { reported.to_string() } else { n.clone() }, i.clone()),
            None => (reported.to_string(), "speaker".to_string()),
        }
    }

    /// Online computers this session may control.
    fn computers_json(&self, sess: &Session) -> Value {
        let groups = self.groups();
        let admin = self.is_admin(&sess.player);
        let clients = self.clients.lock().unwrap();
        let mut list: Vec<Value> = clients
            .iter()
            .filter_map(|(cid, c)| {
                let (role, _) = access(sess, cid, c, &groups, admin)?;
                let playing = c.state.as_ref().and_then(|(_, v)| v.get("playing")).and_then(Value::as_bool) == Some(true);
                Some(json!({"cid": cid, "label": c.label, "icon": c.icon, "role": role, "playing": playing}))
            })
            .collect();
        list.sort_by(|a, b| a["label"].as_str().cmp(&b["label"].as_str()));
        json!({"player": sess.player, "computers": list})
    }

    /// Player state, rights and multiroom of a computer (with or without its queue).
    fn state_json(&self, sess: &Session, cid: &str, with_queue: bool) -> Result<Value, (StatusCode, &'static str)> {
        let groups = self.groups();
        let admin = self.is_admin(&sess.player);
        let leader = self.leader_of(cid);
        let follower_ids = self.followers(cid);
        let clients = self.clients.lock().unwrap();
        let Some(c) = clients.get(cid) else {
            return Ok(json!({"player": sess.player, "cid": cid, "online": false}));
        };
        let Some((role, flags)) = access(sess, cid, c, &groups, admin) else {
            return Err((StatusCode::FORBIDDEN, "you have no rights on this computer"));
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
        if let (Some(v), true) = (st.as_mut(), with_queue) {
            v["queue"] = c.queue.clone();
        }
        let acl = c.acl.clone().unwrap_or_default();
        let rules: Vec<Value> = acl
            .rules
            .iter()
            .map(|r| {
                let label = who_label(&r.who, &groups);
                let color = r.who.strip_prefix("g:").and_then(|g| groups.get(g)).map(|g| g.color.clone());
                json!({"who": r.who, "label": label, "color": color, "allow": flag_names(r.allow), "deny": flag_names(r.deny)})
            })
            .collect();
        let follow = leader.as_ref().map(|l| {
            json!({"cid": l, "label": clients.get(l).map(|x| x.label.clone()), "online": clients.contains_key(l)})
        });
        let followers: Vec<Value> = follower_ids
            .iter()
            .map(|f| json!({"cid": f, "label": clients.get(f).map(|x| x.label.clone()), "online": clients.contains_key(f)}))
            .collect();
        let track = c.state.as_ref().and_then(|(_, v)| v.get("track")).and_then(Value::as_str).unwrap_or("");
        let need = c.state.as_ref().and_then(|(_, v)| v.get("skipvotes")).and_then(Value::as_u64).unwrap_or(2);
        let votes = match self.votes.lock().unwrap().get(cid) {
            Some((t, list)) if t == track => {
                json!({"count": list.len(), "need": need, "mine": list.iter().any(|p| p.eq_ignore_ascii_case(&sess.player))})
            }
            _ => json!({"count": 0, "need": need, "mine": false}),
        };
        Ok(json!({
            "player": sess.player, "cid": cid, "label": c.label, "icon": c.icon, "online": true, "role": role,
            "flags": flag_names(flags), "owner": acl.owner, "rules": rules, "state": st,
            "follow": follow, "followers": followers, "votes": votes,
        }))
    }

    fn queue_json(&self, sess: &Session, cid: &str) -> Option<Value> {
        let groups = self.groups();
        let admin = self.is_admin(&sess.player);
        let clients = self.clients.lock().unwrap();
        let c = clients.get(cid)?;
        access(sess, cid, c, &groups, admin)?;
        Some(json!({"cid": cid, "queue": c.queue}))
    }

    fn history_json(&self, sess: &Session, cid: &str) -> Option<Value> {
        let groups = self.groups();
        let admin = self.is_admin(&sess.player);
        {
            let clients = self.clients.lock().unwrap();
            access(sess, cid, clients.get(cid)?, &groups, admin)?;
        }
        let list: Vec<Value> = self.history.lock().unwrap().get(cid).map(|h| h.iter().rev().cloned().collect()).unwrap_or_default();
        Some(json!({"cid": cid, "history": list}))
    }

    /// All groups (everyone signed in may see them, to use them in rules).
    fn groups_json(&self, sess: &Session) -> Value {
        let admin = self.is_admin(&sess.player);
        let mut list: Vec<Value> = self
            .groups()
            .into_iter()
            .map(|(id, g)| {
                let edit = admin || g.owner.eq_ignore_ascii_case(&sess.player);
                json!({"id": id, "name": g.name, "color": g.color, "owner": g.owner, "members": g.members, "edit": edit})
            })
            .collect();
        list.sort_by_key(|g| g["name"].as_str().unwrap_or("").to_lowercase());
        json!({"groups": list, "admin": admin, "colors": COLORS})
    }
}

pub async fn computers(State(s): State<Arc<AppState>>, h: HeaderMap) -> Response {
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    Json(s.web.computers_json(&sess)).into_response()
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
    match s.web.state_json(&sess, &cid, true) {
        Ok(v) => Json(v).into_response(),
        Err((code, msg)) => err(code, msg),
    }
}

/// Live updates (Server-Sent Events) for one computer: events "computers", "state" (without
/// queue), "queue", "groups"; each carries the same JSON as the matching GET endpoint.
pub async fn events(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    use std::collections::VecDeque;
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    let cid = pick_cid(&sess, q.get("cid").map(String::as_str));
    let rx = s.web.events.subscribe();
    let all: Vec<&'static str> = vec!["computers", "state", "queue", "groups", "playlists", "history"];
    struct St {
        s: Arc<AppState>,
        h: HeaderMap,
        cid: String,
        rx: broadcast::Receiver<(&'static str, String)>,
        pending: VecDeque<&'static str>,
    }
    let st = St { s, h, cid, rx, pending: all.into_iter().collect() };
    let stream = futures_util::stream::unfold(st, |mut st| async move {
        loop {
            if let Some(kind) = st.pending.pop_front() {
                // the session may have been signed out meanwhile
                let sess = st.s.web.session(&st.h)?;
                let data = match kind {
                    "computers" => Some(st.s.web.computers_json(&sess)),
                    "playlists" => Some(playlists_json(&st.s, &sess)),
                    "history" => st.s.web.history_json(&sess, &st.cid),
                    "groups" => Some(st.s.web.groups_json(&sess)),
                    "queue" => st.s.web.queue_json(&sess, &st.cid),
                    _ => match st.s.web.state_json(&sess, &st.cid, false) {
                        Ok(v) => Some(v),
                        Err((_, msg)) => Some(json!({"error": msg})),
                    },
                };
                let Some(data) = data else { continue };
                let ev = Event::default().event(kind).data(data.to_string());
                return Some((Ok::<_, std::convert::Infallible>(ev), st));
            }
            match st.rx.recv().await {
                Ok((kind, c)) => {
                    let mine = c == "*" || c == st.cid || matches!(kind, "computers" | "groups" | "playlists");
                    if mine && !st.pending.contains(&kind) {
                        st.pending.push_back(kind);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    st.pending = ["computers", "state", "queue", "groups", "playlists", "history"].into_iter().collect();
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    let mut r = Sse::new(stream).keep_alive(KeepAlive::default()).into_response();
    // reverse proxies (nginx) must not buffer the stream
    r.headers_mut().insert("x-accel-buffering", axum::http::HeaderValue::from_static("no"));
    r.headers_mut().insert("cache-control", axum::http::HeaderValue::from_static("no-cache"));
    r
}

pub async fn history(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    let cid = pick_cid(&sess, q.get("cid").map(String::as_str));
    match s.web.history_json(&sess, &cid) {
        Some(v) => Json(v).into_response(),
        None => err(StatusCode::FORBIDDEN, "you have no rights on this computer"),
    }
}

/// Lyrics of a track: ?id=&title=&author=&dur=
pub async fn lyrics(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    if s.web.session(&h).is_none() {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    }
    lyrics_for(&s, &q).await
}

pub async fn lyrics_for(s: &AppState, q: &HashMap<String, String>) -> Response {
    let Some(id) = q.get("id").filter(|i| ytdlp::valid_id(i)) else {
        return err(StatusCode::BAD_REQUEST, "missing id");
    };
    let text = |k: &str| q.get(k).map(|v| v.chars().take(200).collect::<String>()).unwrap_or_default();
    let dur = q.get("dur").and_then(|d| d.parse::<f64>().ok()).filter(|d| d.is_finite() && *d > 0.0);
    Json(s.lyrics.get(id, &text("title"), &text("author"), dur).await).into_response()
}

/// Skip vote: anyone with access to the computer; at `skipvotes` votes (computer setting,
/// default 2) the track is skipped.
fn vote_cmd(s: &AppState, sess: &Session, body: &Value) -> Response {
    let cid = pick_cid(sess, body.get("cid").and_then(Value::as_str));
    let groups = s.web.groups();
    let admin = s.web.is_admin(&sess.player);
    let (track, need, label) = {
        let clients = s.web.clients.lock().unwrap();
        let Some(c) = clients.get(&cid) else {
            return err(StatusCode::SERVICE_UNAVAILABLE, "the player computer is offline");
        };
        if access(sess, &cid, c, &groups, admin).is_none() {
            return err(StatusCode::FORBIDDEN, "you have no rights on this computer");
        }
        let st = c.state.as_ref().map(|x| &x.1);
        let Some(track) = st.and_then(|v| v.get("track")).and_then(Value::as_str).map(String::from) else {
            return err(StatusCode::CONFLICT, "nothing is playing");
        };
        (track, st.and_then(|v| v.get("skipvotes")).and_then(Value::as_u64).unwrap_or(2).clamp(1, 20) as usize, c.label.clone())
    };
    let (count, skip) = {
        let mut votes = s.web.votes.lock().unwrap();
        let e = votes.entry(cid.clone()).or_insert_with(|| (track.clone(), Vec::new()));
        if e.0 != track {
            *e = (track.clone(), Vec::new());
        }
        if !e.1.iter().any(|p| p.eq_ignore_ascii_case(&sess.player)) {
            e.1.push(sess.player.clone());
        }
        let n = e.1.len();
        if n >= need {
            e.1.clear();
        }
        (n, n >= need)
    };
    info!("web", "{} votes to skip {} on \"{label}\" ({count}/{need})", sess.player, s.yt.title(&track));
    if skip {
        good!("web", "\"{label}\": vote passed, skipping {}", s.yt.title(&track));
        s.web.send_to(&cid, json!({"type": "cmd", "cmd": "next", "by": "vote", "vote": true}));
    }
    s.web.notify("state", &cid);
    Json(json!({"ok": true, "count": count, "need": need, "skipped": skip})).into_response()
}

// ---------------------------------------------------------- playlists ------

fn pl_visible(p: &crate::playlists::Playlist, player: &str, groups: &HashMap<String, Group>, admin: bool) -> bool {
    admin
        || p.is_owner(player)
        || p.share == "public"
        || p.share.strip_prefix("g:").and_then(|g| groups.get(g)).is_some_and(|g| g.has(player))
}

fn pl_can_edit(p: &crate::playlists::Playlist, player: &str, groups: &HashMap<String, Group>, admin: bool) -> bool {
    admin || p.is_owner(player) || p.share.strip_prefix("g:").and_then(|g| groups.get(g)).is_some_and(|g| g.has(player))
}

fn playlists_json(s: &AppState, sess: &Session) -> Value {
    let groups = s.web.groups();
    let admin = s.web.is_admin(&sess.player);
    let map = s.playlists.map.lock().unwrap();
    let mut list: Vec<Value> = map
        .iter()
        .filter(|(_, p)| pl_visible(p, &sess.player, &groups, admin))
        .filter(|(_, p)| !p.fav || p.is_owner(&sess.player)) // others' favorites only by link
        .map(|(id, p)| {
            let mut v = p.summary(id);
            v["edit"] = json!(pl_can_edit(p, &sess.player, &groups, admin));
            v["mine"] = json!(p.is_owner(&sess.player));
            v
        })
        .collect();
    list.sort_by_key(|p| (!p["fav"].as_bool().unwrap_or(false), p["name"].as_str().unwrap_or("").to_lowercase()));
    let favs: Vec<&str> = map
        .values()
        .find(|p| p.fav && p.is_owner(&sess.player))
        .map(|p| p.tracks.iter().map(|t| t.id.as_str()).collect())
        .unwrap_or_default();
    json!({"playlists": list, "favs": favs})
}

pub async fn playlists(State(s): State<Arc<AppState>>, h: HeaderMap) -> Response {
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    Json(playlists_json(&s, &sess)).into_response()
}

pub async fn playlist(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    let groups = s.web.groups();
    let admin = s.web.is_admin(&sess.player);
    let id = q.get("id").cloned().unwrap_or_default();
    let map = s.playlists.map.lock().unwrap();
    let Some(p) = map.get(&id).filter(|p| pl_visible(p, &sess.player, &groups, admin)) else {
        return err(StatusCode::NOT_FOUND, "no such playlist");
    };
    let mut v = p.summary(&id);
    v["edit"] = json!(pl_can_edit(p, &sess.player, &groups, admin));
    v["mine"] = json!(p.is_owner(&sess.player) || admin);
    v["tracks"] = json!(p.tracks.iter().map(crate::playlists::PTrack::json).collect::<Vec<_>>());
    // download state: how many tracks are in the server cache
    if let Some(c) = &s.cache {
        let mut seen = std::collections::HashSet::new();
        let ids: Vec<&str> = p.tracks.iter().map(|t| t.id.as_str()).filter(|id| seen.insert(*id)).collect();
        v["cached"] = json!(ids.iter().filter(|id| c.has(crate::cache::Kind::Audio, id)).count());
        v["unique"] = json!(ids.len());
        v["cache_full"] = json!(s.offline_full.load(std::sync::atomic::Ordering::Relaxed));
        let failed = s.offline_failed.lock().unwrap();
        v["failed"] = json!(ids.iter().filter(|id| failed.contains(**id) && !c.has(crate::cache::Kind::Audio, id)).count());
    }
    Json(v).into_response()
}

/// create {name, tracks?, share?} | rename {id, name} | delete {id} | share {id, share}
/// | add {id, tracks} | remove {id, items: [{index, id}]} (0-based) | move {id, from, to}
/// | fav {track} (toggles the track in the player's Favorites)
/// | offline {id, on} (download: keep every track in the server cache)
pub async fn playlist_cmd(State(s): State<Arc<AppState>>, h: HeaderMap, Json(b): Json<Value>) -> Response {
    use crate::playlists::{move_item, now_unix as pnow, PTrack, Playlist, MAX_ALL, MAX_OWN, MAX_TRACKS};
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    let groups = s.web.groups();
    let admin = s.web.is_admin(&sess.player);
    let action = b.get("action").and_then(Value::as_str).unwrap_or("");
    let name = || -> Option<String> {
        let n: String = cc_text(b.get("name")?.as_str()?).trim().chars().take(60).collect();
        (!n.is_empty()).then_some(n)
    };
    let tracks = || -> Vec<PTrack> {
        b.get("tracks").and_then(Value::as_array).map(|a| a.iter().filter_map(PTrack::from_value).collect()).unwrap_or_default()
    };
    let share_ok = |sh: &str| -> bool {
        sh == "private" || sh == "public" || sh.strip_prefix("g:").and_then(|g| groups.get(g)).is_some_and(|g| admin || g.has(&sess.player))
    };
    let mut answer = json!({"ok": true});
    let log;
    {
        let mut map = s.playlists.map.lock().unwrap();
        let own = map.values().filter(|p| p.is_owner(&sess.player)).count();
        match action {
            "create" | "fav" if map.len() >= MAX_ALL || own >= MAX_OWN => {
                return err(StatusCode::TOO_MANY_REQUESTS, "too many playlists");
            }
            "create" => {
                let Some(n) = name() else { return err(StatusCode::BAD_REQUEST, "invalid name") };
                let share = b.get("share").and_then(Value::as_str).filter(|x| share_ok(x)).unwrap_or("private").to_string();
                let id: String = random_bytes(8).iter().map(|b| format!("{b:02x}")).collect();
                let mut t = tracks();
                t.truncate(MAX_TRACKS);
                log = format!("created the playlist \"{n}\" ({} tracks)", t.len());
                map.insert(id.clone(), Playlist { name: n, owner: sess.player.clone(), share, fav: false, tracks: t, updated: pnow(), offline: false });
                answer["id"] = json!(id);
            }
            "fav" => {
                let Some(t) = b.get("track").and_then(PTrack::from_value) else {
                    return err(StatusCode::BAD_REQUEST, "invalid track");
                };
                let id = match map.iter().find(|(_, p)| p.fav && p.is_owner(&sess.player)) {
                    Some((id, _)) => id.clone(),
                    None => {
                        let id: String = random_bytes(8).iter().map(|b| format!("{b:02x}")).collect();
                        let p = Playlist { name: "Favorites".into(), owner: sess.player.clone(), share: "private".into(), fav: true, tracks: Vec::new(), updated: pnow(), offline: false };
                        map.insert(id.clone(), p);
                        id
                    }
                };
                let p = map.get_mut(&id).unwrap();
                let on = match p.tracks.iter().position(|x| x.id == t.id) {
                    Some(i) => {
                        p.tracks.remove(i);
                        false
                    }
                    None if p.tracks.len() >= MAX_TRACKS => return err(StatusCode::TOO_MANY_REQUESTS, "your favorites are full"),
                    None => {
                        p.tracks.insert(0, t.clone());
                        true
                    }
                };
                p.updated = pnow();
                log = format!("{} \"{}\" {} favorites", if on { "added" } else { "removed" }, crate::log::short(&t.title, 50), if on { "to" } else { "from" });
                answer["fav"] = json!(on);
            }
            _ => {
                let id = b.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                let Some(p) = map.get_mut(&id).filter(|p| pl_visible(p, &sess.player, &groups, admin)) else {
                    return err(StatusCode::NOT_FOUND, "no such playlist");
                };
                let boss = admin || p.is_owner(&sess.player);
                let edit = pl_can_edit(p, &sess.player, &groups, admin);
                match action {
                    "rename" | "delete" | "share" if !boss => {
                        return err(StatusCode::FORBIDDEN, "only the owner can do that");
                    }
                    "add" | "remove" | "move" | "offline" if !edit => {
                        return err(StatusCode::FORBIDDEN, "you may not change this playlist");
                    }
                    "offline" => {
                        if s.cache.is_none() {
                            return err(StatusCode::SERVICE_UNAVAILABLE, "the server cache is off (CCYT_CACHE_MB=0)");
                        }
                        let on = b.get("on").and_then(Value::as_bool) == Some(true);
                        log = format!("{} the playlist \"{}\"", if on { "downloads" } else { "no longer downloads" }, p.name);
                        p.offline = on;
                    }
                    "rename" => {
                        let Some(n) = name() else { return err(StatusCode::BAD_REQUEST, "invalid name") };
                        log = format!("renamed \"{}\" to \"{n}\"", p.name);
                        p.name = n;
                    }
                    "share" => {
                        let Some(sh) = b.get("share").and_then(Value::as_str).filter(|x| share_ok(x)) else {
                            return err(StatusCode::BAD_REQUEST, "invalid sharing");
                        };
                        log = format!("shared \"{}\": {sh}", p.name);
                        p.share = sh.to_string();
                    }
                    "delete" => {
                        log = format!("deleted the playlist \"{}\"", p.name);
                        map.remove(&id);
                    }
                    "add" => {
                        let t = tracks();
                        let room = MAX_TRACKS.saturating_sub(p.tracks.len());
                        if room == 0 || t.is_empty() {
                            return err(StatusCode::BAD_REQUEST, if room == 0 { "the playlist is full" } else { "no tracks" });
                        }
                        let n = t.len().min(room);
                        p.tracks.extend(t.into_iter().take(room));
                        log = format!("added {n} track(s) to \"{}\"", p.name);
                        answer["added"] = json!(n);
                    }
                    "remove" => {
                        let mut idx: Vec<usize> = b
                            .get("items")
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(|x| {
                                        let i = x.get("index")?.as_u64()? as usize;
                                        let tid = x.get("id")?.as_str()?;
                                        (p.tracks.get(i).map(|t| t.id.as_str()) == Some(tid)).then_some(i)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        idx.sort_unstable();
                        idx.dedup();
                        for i in idx.iter().rev() {
                            p.tracks.remove(*i);
                        }
                        log = format!("removed {} track(s) from \"{}\"", idx.len(), p.name);
                    }
                    "move" => {
                        let (Some(from), Some(to)) = (b.get("from").and_then(Value::as_u64), b.get("to").and_then(Value::as_u64)) else {
                            return err(StatusCode::BAD_REQUEST, "from and to needed");
                        };
                        if !move_item(&mut p.tracks, from as usize, to as usize) {
                            return err(StatusCode::BAD_REQUEST, "invalid position");
                        }
                        log = format!("reordered \"{}\"", p.name);
                    }
                    _ => return err(StatusCode::BAD_REQUEST, "invalid playlist command"),
                }
                if let Some(p) = map.get_mut(&id) {
                    p.updated = pnow();
                }
            }
        }
    }
    s.playlists.save();
    s.web.notify("playlists", "*");
    s.offline_wake.notify_one();
    info!("web", "{} {log}", sess.player);
    Json(answer).into_response()
}

/// Search suggestions while typing.
pub async fn suggest(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    if s.web.session(&h).is_none() {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    }
    let query: String = q.get("q").map(|v| v.trim().chars().take(100).collect()).unwrap_or_default();
    if query.is_empty() || query.contains("://") {
        return Json(json!({"suggestions": []})).into_response();
    }
    match s.yt.suggest(&query).await {
        Ok(list) => Json(json!({"suggestions": list})).into_response(),
        Err(_) => Json(json!({"suggestions": []})).into_response(),
    }
}

pub async fn search(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    if s.web.session(&h).is_none() {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    }
    if let Some(token) = q.get("more") {
        return match s.yt.resolve_more(token).await {
            Ok(r) => Json(json!(r)).into_response(),
            Err(e) => err(StatusCode::BAD_GATEWAY, &e.to_string()),
        };
    }
    let Some(query) = q.get("q").filter(|v| !v.trim().is_empty()) else {
        return err(StatusCode::BAD_REQUEST, "missing q");
    };
    match s.yt.resolve(query, 20).await {
        Ok(r) => Json(json!(r)).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, &e.to_string()),
    }
}

/// "22:00-07:00"
fn valid_window(s: &str) -> bool {
    let hm = |t: &str| -> bool {
        let Some((h, m)) = t.trim().split_once(':') else { return false };
        matches!((h.parse::<u32>(), m.parse::<u32>()), (Ok(h), Ok(m)) if h < 24 && m < 60 && m.to_string().len() <= 2 && h.to_string().len() <= 2)
    };
    s.split_once('-').is_some_and(|(a, b)| hm(a) && hm(b))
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
                "owner" => {
                    let player = v.get("player")?.as_str().map(str::trim).filter(|p| valid_player(p))?;
                    json!({ "cmd": cmd, "action": action, "player": player })
                }
                "rule" => {
                    let who = v.get("who")?.as_str().map(str::trim).filter(|w| valid_who(w))?;
                    let allow = flags_from(v.get("allow"));
                    let deny = flags_from(v.get("deny")) & !allow;
                    json!({ "cmd": cmd, "action": action, "who": who, "allow": flag_names(allow), "deny": flag_names(deny) })
                }
                _ => return None,
            }
        }
        "seek" => json!({ "cmd": cmd, "pos": num("pos")?.max(0.0) }),
        "volume" => json!({ "cmd": cmd, "value": num("value")?.clamp(0.0, 3.0) }),
        "jump" | "remove" => json!({ "cmd": cmd, "index": num("index")? as u64, "id": id()? }),
        "move" => json!({ "cmd": cmd, "from": num("from")?.max(1.0) as u64, "to": num("to")?.max(1.0) as u64, "id": id()? }),
        "removemany" => {
            let items: Vec<Value> = v
                .get("items")?
                .as_array()?
                .iter()
                .take(500)
                .filter_map(|x| {
                    let i = x.get("index")?.as_f64().filter(|i| i.is_finite() && *i >= 1.0)? as u64;
                    let id = x.get("id")?.as_str().filter(|i| ytdlp::valid_id(i))?;
                    Some(json!({"index": i, "id": id}))
                })
                .collect();
            if items.is_empty() {
                return None;
            }
            json!({ "cmd": cmd, "items": items })
        }
        "alarm" => match v.get("action")?.as_str()? {
            "add" => {
                let time = v.get("time")?.as_str().map(str::trim).filter(|t| valid_window(&format!("{t}-00:00")))?;
                let days: String = v.get("days")?.as_str()?.chars().filter(|c| ('1'..='7').contains(c)).collect();
                if days.is_empty() {
                    return None;
                }
                let pl = v.get("playlist")?.as_str().filter(|p| p.len() == 16 && p.bytes().all(|b| b.is_ascii_hexdigit()))?;
                let name: String = cc_text(v.get("name").and_then(Value::as_str).unwrap_or("")).chars().take(40).collect();
                let vol = v.get("volume").and_then(Value::as_f64).filter(|x| x.is_finite()).map(|x| x.clamp(0.0, 3.0));
                json!({ "cmd": cmd, "action": "add", "time": time, "days": days, "playlist": pl, "name": name, "volume": vol })
            }
            "remove" => json!({ "cmd": cmd, "action": "remove", "index": num("index")?.max(1.0) as u64 }),
            _ => return None,
        },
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
                "crossfade" => json!({ "cmd": cmd, "key": key, "value": val.as_f64()?.clamp(0.0, 12.0).round() }),
                "skipvotes" => json!({ "cmd": cmd, "key": key, "value": val.as_f64()?.clamp(1.0, 20.0).round() }),
                "lyrics" => json!({ "cmd": cmd, "key": key, "value": val.as_bool()? }),
                "idlestop" => json!({ "cmd": cmd, "key": key, "value": val.as_f64()?.clamp(0.0, 240.0).round() }),
                "quietvol" => json!({ "cmd": cmd, "key": key, "value": (val.as_f64()?.clamp(0.0, 1.0) * 100.0).round() / 100.0 }),
                "quietmode" => {
                    let s = val.as_str().filter(|s| matches!(*s, "pause" | "limit"))?;
                    json!({ "cmd": cmd, "key": key, "value": s })
                }
                "quiet" => {
                    let s = val.as_str()?.trim();
                    if !(s.is_empty() || valid_window(s)) {
                        return None;
                    }
                    json!({ "cmd": cmd, "key": key, "value": s })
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
    match body.get("cmd").and_then(Value::as_str) {
        Some("follow") => return follow_cmd(&s, &sess, &body),
        Some("vote") => return vote_cmd(&s, &sess, &body),
        _ => {}
    }
    let Some(mut c) = sanitize_cmd(&body) else {
        return err(StatusCode::BAD_REQUEST, "invalid command");
    };
    let cid = pick_cid(&sess, body.get("cid").and_then(Value::as_str));
    let groups = s.web.groups();
    let admin = s.web.is_admin(&sess.player);
    let (acc, label, acl) = {
        let clients = s.web.clients.lock().unwrap();
        let Some(client) = clients.get(&cid) else {
            return err(StatusCode::SERVICE_UNAVAILABLE, "the player computer is offline");
        };
        (access(&sess, &cid, client, &groups, admin), client.label.clone(), client.acl.clone().unwrap_or_default())
    };
    let Some((role, flags)) = acc else {
        return err(StatusCode::FORBIDDEN, "you have no rights on this computer");
    };
    if c["cmd"] == "perm" {
        let boss = matches!(role, "owner" | "admin");
        let why = match c["action"].as_str() {
            Some("claim") => (role != "open").then_some("this computer already has an owner"),
            Some("owner") => (!boss).then_some("only the owner can hand over this computer"),
            _ if flags & flag_bit("manage").unwrap() == 0 => Some("you may not change rights here"),
            _ => {
                // managers may only hand out (or take away) rights they have themselves
                let old = acl.rule(c["who"].as_str().unwrap_or("")).map_or(0, |r| r.allow | r.deny);
                let new = flags_from(c.get("allow")) | flags_from(c.get("deny")) | old;
                (!boss && new & !flags != 0).then_some("you can only hand out rights you have yourself")
            }
        };
        if let Some(why) = why {
            return err(StatusCode::FORBIDDEN, why);
        }
        let mut shown = c.clone();
        if let Some(w) = c["who"].as_str() {
            shown["who"] = json!(who_label(w, &groups));
        }
        good!("web", "{} on \"{label}\": {}", sess.player, describe(&shown));
    } else if flags & cmd_flag(&c) == 0 {
        return err(StatusCode::FORBIDDEN, "you do not have the right for this here");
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

/// Multiroom: {cmd: "follow", cid: <follower>, leader: <cid> | ""}. Needs the settings right on
/// the follower and the play right on the leader. No chains: a leader follows nobody.
fn follow_cmd(s: &AppState, sess: &Session, body: &Value) -> Response {
    let cid = pick_cid(sess, body.get("cid").and_then(Value::as_str));
    let leader = body.get("leader").and_then(Value::as_str).unwrap_or("").to_string();
    let groups = s.web.groups();
    let admin = s.web.is_admin(&sess.player);
    let settings = flag_bit("settings").unwrap();
    let play = flag_bit("play").unwrap();
    let (flabel, llabel) = {
        let clients = s.web.clients.lock().unwrap();
        let Some(fc) = clients.get(&cid) else {
            return err(StatusCode::SERVICE_UNAVAILABLE, "the player computer is offline");
        };
        if access(sess, &cid, fc, &groups, admin).is_none_or(|(_, f)| f & settings == 0) {
            return err(StatusCode::FORBIDDEN, "you need the settings right on this computer");
        }
        let llabel = if leader.is_empty() {
            None
        } else if leader == cid {
            return err(StatusCode::BAD_REQUEST, "a computer cannot play along with itself");
        } else {
            let Some(lc) = clients.get(&leader).filter(|_| valid_cid(&leader) && leader != cid) else {
                return err(StatusCode::BAD_REQUEST, "that computer is not online");
            };
            if access(sess, &leader, lc, &groups, admin).is_none_or(|(_, f)| f & play == 0) {
                return err(StatusCode::FORBIDDEN, "you need the play right on the other computer");
            }
            // ytplayer before 1.7 does not report what it plays in a form followers can use
            if lc.state.as_ref().is_some_and(|(_, st)| st.get("started").is_none()) {
                return err(
                    StatusCode::CONFLICT,
                    &format!("\"{}\" runs an old ytplayer: stop it there (Ctrl+T) and start ytplayer again, it updates itself", lc.label),
                );
            }
            Some(lc.label.clone())
        };
        (fc.label.clone(), llabel)
    };
    {
        let mut links = s.web.links.lock().unwrap();
        if leader.is_empty() {
            links.remove(&cid);
        } else {
            if links.contains_key(&leader) {
                return err(StatusCode::CONFLICT, "that computer plays along with another one itself");
            }
            if links.values().any(|l| *l == cid) {
                return err(StatusCode::CONFLICT, "other computers play along with this one");
            }
            links.insert(cid.clone(), leader.clone());
        }
    }
    s.web.save();
    s.web.send_follow(&cid);
    s.web.notify("state", "*");
    match llabel {
        Some(l) => good!("web", "{}: \"{flabel}\" plays along with \"{l}\" (multiroom)", sess.player),
        None => info!("web", "{}: \"{flabel}\" plays alone (multiroom)", sess.player),
    }
    Json(json!({"ok": true})).into_response()
}

// ------------------------------------------------------------ computers ----

/// Name and icon of a computer, set in the dashboard: {cid, name?, icon?}. Needs the settings right.
pub async fn computer(State(s): State<Arc<AppState>>, h: HeaderMap, Json(body): Json<Value>) -> Response {
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    let name = match body.get("name") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_str().and_then(clean_pc_name) {
            Some(n) => Some(n),
            None => return err(StatusCode::BAD_REQUEST, "the name may have at most 32 characters"),
        },
    };
    let icon = match body.get("icon") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_str().filter(|i| PC_ICONS.contains(i)) {
            Some(i) => Some(i.to_string()),
            None => return err(StatusCode::BAD_REQUEST, "unknown icon"),
        },
    };
    let cid = pick_cid(&sess, body.get("cid").and_then(Value::as_str));
    let groups = s.web.groups();
    let admin = s.web.is_admin(&sess.player);
    let (old, new) = {
        let mut clients = s.web.clients.lock().unwrap();
        let Some(c) = clients.get_mut(&cid) else {
            return err(StatusCode::SERVICE_UNAVAILABLE, "the player computer is offline");
        };
        if access(&sess, &cid, c, &groups, admin).is_none_or(|(_, f)| f & flag_bit("settings").unwrap() == 0) {
            return err(StatusCode::FORBIDDEN, "you need the settings right on this computer");
        }
        let mut names = s.web.names.lock().unwrap();
        let e = names.entry(cid.clone()).or_insert_with(|| (String::new(), c.icon.clone()));
        if let Some(n) = name {
            e.0 = n;
        }
        if let Some(i) = icon {
            e.1 = i;
        }
        let old = c.label.clone();
        c.label = if e.0.is_empty() { c.reported.clone() } else { e.0.clone() };
        c.icon = e.1.clone();
        (old, c.label.clone())
    };
    s.web.save();
    s.web.notify("computers", &cid);
    s.web.notify("state", "*");
    if old != new {
        info!("web", "{} renamed \"{old}\" to \"{new}\"", sess.player);
    }
    Json(json!({"ok": true})).into_response()
}

// ------------------------------------------------------------- groups ------

pub async fn groups(State(s): State<Arc<AppState>>, h: HeaderMap) -> Response {
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    Json(s.web.groups_json(&sess)).into_response()
}

const MAX_GROUPS: usize = 200;
const MAX_OWN_GROUPS: usize = 20;
const MAX_MEMBERS: usize = 100;

fn group_name(v: &Value) -> Option<String> {
    let n: String = cc_text(v.get("name")?.as_str()?).trim().chars().take(24).collect();
    (!n.is_empty()).then_some(n)
}

/// create {name, color} | update {id, name?, color?} | delete {id} | add / remove {id, player}
/// | owner {id, player}. Only the group's owner or an admin may change a group.
pub async fn group_cmd(State(s): State<Arc<AppState>>, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    let admin = s.web.is_admin(&sess.player);
    let action = b.get("action").and_then(Value::as_str).unwrap_or("");
    let color = b.get("color").and_then(Value::as_str).filter(|c| COLORS.contains(c)).map(String::from);
    let player = b.get("player").and_then(Value::as_str).map(str::trim).filter(|p| valid_player(p)).map(String::from);
    let log;
    {
        let mut groups = s.web.groups.lock().unwrap();
        let taken = |groups: &HashMap<String, Group>, n: &str, except: &str| {
            groups.iter().any(|(id, g)| id != except && g.name.eq_ignore_ascii_case(n))
        };
        if action == "create" {
            let Some(name) = group_name(&b) else { return err(StatusCode::BAD_REQUEST, "invalid group name") };
            if taken(&groups, &name, "") {
                return err(StatusCode::CONFLICT, "a group with this name exists");
            }
            let own = groups.values().filter(|g| g.owner.eq_ignore_ascii_case(&sess.player)).count();
            if groups.len() >= MAX_GROUPS || (!admin && own >= MAX_OWN_GROUPS) {
                return err(StatusCode::TOO_MANY_REQUESTS, "too many groups");
            }
            let id: String = random_bytes(4).iter().map(|b| format!("{b:02x}")).collect();
            let g = Group {
                name: name.clone(),
                color: color.unwrap_or_else(|| "lightBlue".into()),
                owner: sess.player.clone(),
                members: Vec::new(),
            };
            groups.insert(id.clone(), g);
            log = format!("created the group @{name}");
        } else {
            let id = b.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            let Some(g) = groups.get(&id).cloned() else { return err(StatusCode::NOT_FOUND, "no such group") };
            if !admin && !g.owner.eq_ignore_ascii_case(&sess.player) {
                return err(StatusCode::FORBIDDEN, "only the creator of the group can change it");
            }
            let mut g2 = g.clone();
            match (action, player) {
                ("delete", _) => {
                    groups.remove(&id);
                    log = format!("deleted the group @{}", g.name);
                }
                ("update", _) => {
                    if let Some(name) = group_name(&b) {
                        if taken(&groups, &name, &id) {
                            return err(StatusCode::CONFLICT, "a group with this name exists");
                        }
                        g2.name = name;
                    }
                    if let Some(c) = color {
                        g2.color = c;
                    }
                    log = format!("changed the group @{}", g2.name);
                    groups.insert(id, g2);
                }
                ("add", Some(p)) => {
                    if !g2.has(&p) {
                        if g2.members.len() >= MAX_MEMBERS {
                            return err(StatusCode::TOO_MANY_REQUESTS, "the group is full");
                        }
                        g2.members.push(p.clone());
                    }
                    log = format!("added {p} to @{}", g.name);
                    groups.insert(id, g2);
                }
                ("remove", Some(p)) => {
                    g2.members.retain(|m| !m.eq_ignore_ascii_case(&p));
                    log = format!("removed {p} from @{}", g.name);
                    groups.insert(id, g2);
                }
                ("owner", Some(p)) => {
                    g2.owner = p.clone();
                    log = format!("handed @{} over to {p}", g.name);
                    groups.insert(id, g2);
                }
                _ => return err(StatusCode::BAD_REQUEST, "invalid group command"),
            }
        }
    }
    s.web.save();
    s.web.push_groups();
    s.web.notify("groups", "*");
    s.web.notify("computers", "*");
    s.web.notify("state", "*");
    good!("web", "{} {log}", sess.player);
    Json(json!({"ok": true})).into_response()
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
        "perm" => match c["action"].as_str().unwrap_or("") {
            "claim" => "claimed the computer".into(),
            "owner" => format!("made {} the owner", c["player"].as_str().unwrap_or("?")),
            _ => {
                let (a, d) = (flags_from(c.get("allow")), flags_from(c.get("deny")));
                let who = c["who"].as_str().unwrap_or("?");
                if a | d == 0 {
                    format!("removed the rule of {who}")
                } else {
                    format!("rights of {who}: {}", rule_text(a, d))
                }
            }
        },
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
    fn saved_state_keeps_player_fields() {
        let st = json!({"type": "state", "playing": true, "pos": 42.5, "dur": 200.0, "idx": 2, "track": "bbbbbbbbbbb",
                        "shuffle": true, "loop": "all", "autoplay": false, "volume": 0.7, "owner": "Steve", "rules": []});
        let q = json!([{"id": "aaaaaaaaaaa", "title": "A", "author": "x", "duration": 100.0},
                       {"id": "bbbbbbbbbbb", "title": "B", "author": "y", "duration": 200.0}]);
        let v = saved_state(&st, &q);
        assert_eq!(v["queue"], q);
        assert_eq!(v["idx"], 2);
        assert_eq!(v["pos"], 42.5);
        assert_eq!(v["playing"], true);
        assert_eq!(v["shuffle"], true);
        assert_eq!(v["loop"], "all");
        assert_eq!(v["autoplay"], false);
        assert_eq!(v["volume"], 0.7);
        assert!(v.get("owner").is_none(), "rights are not part of the player state");
    }

    #[test]
    fn save_timing() {
        let st = json!({"idx": 1, "track": "aaaaaaaaaaa", "pos": 1.0});
        let q = json!([{"id": "aaaaaaaaaaa"}]);
        let sig = save_sig(&st, &q);
        let now = Instant::now();
        assert!(save_due(None, &sig, now), "first report is saved");
        let last = (now, sig.clone());
        assert!(!save_due(Some(&last), &sig, now + Duration::from_secs(2)), "same track, 2 s later: wait");
        assert!(save_due(Some(&last), &sig, now + Duration::from_secs(6)), "5 s passed");
        let other = save_sig(&json!({"idx": 2, "track": "bbbbbbbbbbb", "pos": 0.0}), &json!([{"id": "aaaaaaaaaaa"}, {"id": "bbbbbbbbbbb"}]));
        assert_ne!(sig, other);
        assert!(save_due(Some(&last), &other, now + Duration::from_secs(1)), "new track: at once");
        let same_track_new_pos = save_sig(&json!({"idx": 1, "track": "aaaaaaaaaaa", "pos": 3.0}), &q);
        assert_eq!(sig, same_track_new_pos, "the position alone does not force a save");
    }

    #[test]
    fn computer_names() {
        assert_eq!(clean_pc_name("  Keller "), Some("Keller".to_string()));
        assert_eq!(clean_pc_name(""), Some(String::new()));
        assert_eq!(clean_pc_name(&"x".repeat(33)), None);
        assert!(PC_ICONS.contains(&"castle") && !PC_ICONS.contains(&"evil"));
    }

    #[test]
    fn empty_lua_tables_become_lists() {
        let mut v = json!({"type": "queue", "queue": {}});
        fix_lua_lists(&mut v);
        assert_eq!(v["queue"], json!([]));
        let mut v = json!({"type": "state", "alarms": {}, "rules": {}, "idx": 0});
        fix_lua_lists(&mut v);
        assert_eq!(v, json!({"type": "state", "alarms": [], "rules": [], "idx": 0}));
        let mut v = json!({"type": "queue", "queue": [{"id": "dQw4w9WgXcQ"}]});
        fix_lua_lists(&mut v);
        assert_eq!(v["queue"][0]["id"], "dQw4w9WgXcQ");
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
        assert!(sanitize_cmd(&json!({"cmd": "perm", "action": "owner", "player": "a b"})).is_none());
        assert!(sanitize_cmd(&json!({"cmd": "set", "key": "quiet", "value": "22:00-07:00"})).is_some());
        assert!(sanitize_cmd(&json!({"cmd": "set", "key": "quiet", "value": "25:00-07:00"})).is_none());
        assert_eq!(sanitize_cmd(&json!({"cmd": "set", "key": "crossfade", "value": 99})).unwrap()["value"], 12.0);
        assert_eq!(sanitize_cmd(&json!({"cmd": "perm", "action": "owner", "player": "Steve"})).unwrap()["player"], "Steve");
    }

    #[test]
    fn rights() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut c = Client { label: "x".into(), icon: "speaker".into(), reported: "x".into(), conn: 1, tx, state: None, queue: json!([]), acl: None, saved: None };
        let sess = |p: &str, cid: &str| Session { cid: cid.into(), player: p.into(), expires: 0 };
        let mut groups = HashMap::new();
        // unknown / open computer: only sessions whose code came from it
        assert_eq!(access(&sess("Steve", "pc1"), "pc1", &c, &groups, false), Some(("open", ALL)));
        assert_eq!(access(&sess("Steve", "pc2"), "pc1", &c, &groups, false), None);
        assert_eq!(access(&sess("Steve", "pc2"), "pc1", &c, &groups, true), Some(("admin", ALL)));
        // v1.6 computer: owner + users
        c.acl = Some(Acl::from_state(&json!({"owner": "Steve", "users": ["Alex", "bad name"]})));
        assert_eq!(c.acl.as_ref().unwrap().rules.len(), 1);
        assert_eq!(access(&sess("steve", "pc2"), "pc1", &c, &groups, false), Some(("owner", ALL)));
        assert_eq!(access(&sess("ALEX", "pc2"), "pc1", &c, &groups, false), Some(("member", LEGACY_USER)));
        assert_eq!(access(&sess("Herobrine", "pc1"), "pc1", &c, &groups, false), None);
        // Discord-like: everyone may play, group DJs may queue, Bob is a DJ but must not play
        groups.insert(
            "ab12".to_string(),
            Group { name: "DJs".into(), color: "red".into(), owner: "Steve".into(), members: vec!["Bob".into(), "Eve".into()] },
        );
        c.acl = Some(Acl::from_state(&json!({"owner": "Steve", "rules": [
            {"who": "everyone", "allow": ["play"]},
            {"who": "g:ab12", "allow": ["queue", "volume"], "deny": ["play"]},
            {"who": "Bob", "allow": ["volume"], "deny": ["queue"]},
            {"who": "g:zz", "allow": ["play"]},
        ]})));
        assert_eq!(c.acl.as_ref().unwrap().rules.len(), 3); // "g:zz" is no valid id
        let f = |p: &str| access(&sess(p, "pc2"), "pc1", &c, &groups, false).map(|x| flag_names(x.1));
        assert_eq!(f("Herobrine"), Some(vec!["play"]));
        assert_eq!(f("Eve"), Some(vec!["queue", "volume"]));
        assert_eq!(f("bob"), Some(vec!["volume"]));
        assert_eq!(cmd_flag(&json!({"cmd": "add"})), flag_bit("queue").unwrap());
        assert_eq!(cmd_flag(&json!({"cmd": "set", "key": "shuffle"})), flag_bit("play").unwrap());
        assert_eq!(cmd_flag(&json!({"cmd": "set", "key": "quiet"})), flag_bit("settings").unwrap());
        let r = sanitize_cmd(&json!({"cmd": "perm", "action": "rule", "who": "g:ab12", "allow": ["play", "x"], "deny": ["play", "manage"]})).unwrap();
        assert_eq!(r["allow"], json!(["play"]));
        assert_eq!(r["deny"], json!(["manage"]));
        assert!(sanitize_cmd(&json!({"cmd": "perm", "action": "rule", "who": "a b"})).is_none());
    }
}
