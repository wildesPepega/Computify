//! Sign-in from outside the game, for players who signed in once with an in-game code:
//! a password (Argon2id) and passkeys (WebAuthn, needs HTTPS or localhost).

use super::*;
use crate::db::Db;

/// The answer for every failed password login (no hint whether the name has a password).
pub(super) const WRONG: &str = "wrong name or password";

pub(super) fn hash_password(pw: &str) -> String {
    use argon2::password_hash::{PasswordHasher, SaltString};
    let salt = SaltString::encode_b64(&random_bytes(16)).expect("16 bytes are a valid salt");
    argon2::Argon2::default().hash_password(pw.as_bytes(), &salt).expect("argon2 with default parameters").to_string()
}

fn verify_password(hash: &str, pw: &str) -> bool {
    use argon2::password_hash::{PasswordHash, PasswordVerifier};
    PasswordHash::new(hash).is_ok_and(|h| argon2::Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
}

/// Checks a password login; Ok(the player's name as saved).
pub(super) fn password_check(web: &Web, db: &Db, ip: &str, player: &str, pw: &str) -> Result<String, (StatusCode, &'static str)> {
    let lc = player.trim().to_ascii_lowercase();
    if !web.allow(format!("pw-ip:{ip}"), 20, Duration::from_secs(600)) || !web.allow(format!("pw-name:{lc}"), 10, Duration::from_secs(600)) {
        return Err((StatusCode::TOO_MANY_REQUESTS, "too many attempts, try again in a few minutes"));
    }
    match db.pw_hash(&lc) {
        Some((name, hash)) if verify_password(&hash, pw) => Ok(name),
        Some(_) => Err((StatusCode::UNAUTHORIZED, WRONG)),
        None => {
            // as slow as a real check: the answer time does not tell whether the name has a password
            static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            let _ = verify_password(DUMMY.get_or_init(|| hash_password("dummy password")), pw);
            Err((StatusCode::UNAUTHORIZED, WRONG))
        }
    }
}

// --------------------------------------------------------------- handlers ---

fn b64e(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}
fn b64d(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok()
}

/// Starts a session for `player` (cid "" = not signed in through a computer) and sets the cookie.
pub(super) fn start_session(s: &AppState, h: &HeaderMap, player: &str, cid: &str) -> Response {
    let token: String = random_bytes(32).iter().map(|b| format!("{b:02x}")).collect();
    s.web.sessions.lock().unwrap().insert(
        sha_hex(&token),
        Session { cid: cid.to_string(), player: player.to_string(), expires: now_unix() + SESSION_DAYS * 86400 },
    );
    s.web.save();
    let secure = h.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https");
    let cookie = format!(
        "ccyt_s={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}{}",
        SESSION_DAYS * 86400,
        if secure { "; Secure" } else { "" }
    );
    ([("set-cookie", cookie)], Json(json!({"ok": true, "player": player}))).into_response()
}

/// The page's origin and relying party id, from the Host header and the scheme
/// (https only via X-Forwarded-Proto with CCYT_TRUST_PROXY). None: passkeys are not possible
/// (no secure context: plain http on another host than localhost).
fn origin_rp(web: &Web, h: &HeaderMap) -> Option<(String, String)> {
    let host = h.get("host").and_then(|v| v.to_str().ok())?.trim();
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b)) {
        return None;
    }
    let https = web.trust_proxy && h.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https");
    let rp = if host.starts_with('[') { host.split(']').next().map(|x| format!("{x}]"))? } else { host.split(':').next()?.to_string() };
    let local = rp == "localhost" || rp.ends_with(".localhost");
    if !https && !local {
        return None;
    }
    Some((format!("{}://{host}", if https { "https" } else { "http" }), rp.to_ascii_lowercase()))
}

const NO_PASSKEYS: &str = "passkeys need HTTPS: open the dashboard through an HTTPS reverse proxy (CCYT_TRUST_PROXY=1)";

enum Purpose {
    /// adding a passkey for this player (lowercase)
    Register(String),
    Login,
}
struct Challenge {
    bytes: Vec<u8>,
    purpose: Purpose,
    expires: Instant,
}
/// open challenges: valid for 2 minutes, each used once
static CHALLENGES: Mutex<Vec<Challenge>> = Mutex::new(Vec::new());

fn new_challenge(purpose: Purpose) -> Vec<u8> {
    let bytes = random_bytes(32);
    let mut c = CHALLENGES.lock().unwrap();
    c.retain(|x| x.expires > Instant::now());
    if c.len() > 1000 {
        c.remove(0);
    }
    c.push(Challenge { bytes: bytes.clone(), purpose, expires: Instant::now() + Duration::from_secs(120) });
    bytes
}

/// Takes the challenge named in the client data (once); None if unknown, expired or for another purpose.
fn take_challenge(client_data_json: &[u8], register_for: Option<&str>) -> Option<Vec<u8>> {
    let v: Value = serde_json::from_slice(client_data_json).ok()?;
    let bytes = b64d(v["challenge"].as_str()?)?;
    let mut c = CHALLENGES.lock().unwrap();
    c.retain(|x| x.expires > Instant::now());
    let i = c.iter().position(|x| {
        x.bytes == bytes
            && match (&x.purpose, register_for) {
                (Purpose::Register(p), Some(want)) => p == want,
                (Purpose::Login, None) => true,
                _ => false,
            }
    })?;
    Some(c.remove(i).bytes)
}

/// POST /api/web/password {password} sets or changes it, {password: null} removes it.
pub async fn password_set(State(s): State<Arc<AppState>>, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    match b.get("password") {
        Some(Value::Null) => {
            s.db.set_pw_hash(&sess.player, None);
            info!("web", "{} removed their password", sess.player);
            Json(json!({"ok": true, "password": false})).into_response()
        }
        Some(Value::String(pw)) => {
            let n = pw.chars().count();
            if !(8..=128).contains(&n) {
                return err(StatusCode::BAD_REQUEST, "the password needs 8 to 128 characters");
            }
            let pw = pw.clone();
            let Ok(hash) = tokio::task::spawn_blocking(move || hash_password(&pw)).await else {
                return err(StatusCode::INTERNAL_SERVER_ERROR, "could not save the password");
            };
            s.db.set_pw_hash(&sess.player, Some(&hash));
            info!("web", "{} set a password", sess.player);
            Json(json!({"ok": true, "password": true})).into_response()
        }
        _ => err(StatusCode::BAD_REQUEST, "password missing"),
    }
}

/// POST /api/web/login/password {player, password}
pub async fn password_login(
    State(s): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Json(b): Json<Value>,
) -> Response {
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    let player = b.get("player").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let pw = b.get("password").and_then(Value::as_str).unwrap_or("").to_string();
    if !valid_player(&player) || pw.is_empty() || pw.len() > 512 {
        return err(StatusCode::UNAUTHORIZED, WRONG);
    }
    let ip = s.web.client_ip(addr, &h);
    let st = s.clone();
    let (ip2, p2) = (ip.clone(), player.clone());
    let res = tokio::task::spawn_blocking(move || password_check(&st.web, &st.db, &ip2, &p2, &pw)).await;
    match res {
        Ok(Ok(name)) => {
            good!("web", "{name} signed in (password)");
            start_session(&s, &h, &name, "")
        }
        Ok(Err((code, msg))) => {
            warn!("web", "failed password login for {player} (from {ip})");
            err(code, msg)
        }
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "login failed"),
    }
}

/// GET /api/web/signin: the player's password and passkeys
pub async fn signin_info(State(s): State<Arc<AppState>>, h: HeaderMap) -> Response {
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    let keys: Vec<Value> = s
        .db
        .pk_list(&sess.player)
        .iter()
        .map(|k| json!({"id": b64e(&k.cred_id), "name": k.name, "created": k.created, "used": k.used}))
        .collect();
    Json(json!({"password": s.db.pw_hash(&sess.player).is_some(), "passkeys": keys, "passkeys_possible": origin_rp(&s.web, &h).is_some()}))
        .into_response()
}

/// POST /api/web/passkey/register/start: options for navigator.credentials.create
pub async fn passkey_register_start(State(s): State<Arc<AppState>>, h: HeaderMap) -> Response {
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    let Some((_, rp)) = origin_rp(&s.web, &h) else {
        return err(StatusCode::BAD_REQUEST, NO_PASSKEYS);
    };
    let have = s.db.pk_list(&sess.player);
    if have.len() >= 10 {
        return err(StatusCode::TOO_MANY_REQUESTS, "you have 10 passkeys already, remove one first");
    }
    let lc = sess.player.to_ascii_lowercase();
    let ch = new_challenge(Purpose::Register(lc.clone()));
    let uid = &Sha256::digest(lc.as_bytes())[..16];
    Json(json!({
        "challenge": b64e(&ch),
        "rp": {"id": rp, "name": "Computify"},
        "user": {"id": b64e(uid), "name": sess.player, "displayName": sess.player},
        "pubKeyCredParams": [{"type": "public-key", "alg": -7}, {"type": "public-key", "alg": -8}, {"type": "public-key", "alg": -257}],
        "timeout": 120000,
        "attestation": "none",
        "authenticatorSelection": {"residentKey": "required", "requireResidentKey": true, "userVerification": "preferred"},
        "excludeCredentials": have.iter().map(|k| json!({"type": "public-key", "id": b64e(&k.cred_id)})).collect::<Vec<_>>(),
    }))
    .into_response()
}

/// POST /api/web/passkey/register/finish {name, attestationObject, clientDataJSON} (base64url)
pub async fn passkey_register_finish(State(s): State<Arc<AppState>>, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    let Some((origin, rp)) = origin_rp(&s.web, &h) else {
        return err(StatusCode::BAD_REQUEST, NO_PASSKEYS);
    };
    let field = |k: &str| b.get(k).and_then(Value::as_str).and_then(b64d);
    let (Some(att), Some(cd)) = (field("attestationObject"), field("clientDataJSON")) else {
        return err(StatusCode::BAD_REQUEST, "invalid passkey data");
    };
    let Some(ch) = take_challenge(&cd, Some(&sess.player.to_ascii_lowercase())) else {
        return err(StatusCode::BAD_REQUEST, "the request expired, try again");
    };
    let cred = match crate::passkey::parse_registration(&att, &cd, &ch, &origin, &rp) {
        Ok(c) => c,
        Err(e) => {
            warn!("web", "passkey of {} refused: {e}", sess.player);
            return err(StatusCode::BAD_REQUEST, "the passkey could not be checked");
        }
    };
    if s.db.pk_get(&cred.cred_id).is_some() {
        return err(StatusCode::CONFLICT, "this passkey is already added");
    }
    let name: String = cc_text(b.get("name").and_then(Value::as_str).unwrap_or("")).trim().chars().take(40).collect();
    let name = if name.is_empty() { "Passkey".to_string() } else { name };
    s.db.pk_add(&crate::passkey::StoredPasskey {
        cred_id: cred.cred_id,
        player: sess.player.clone(),
        name: name.clone(),
        alg: cred.alg,
        key: cred.key,
        counter: cred.counter,
        created: now_unix(),
        used: 0,
    });
    info!("web", "{} added the passkey \"{name}\"", sess.player);
    Json(json!({"ok": true})).into_response()
}

/// POST /api/web/passkey/login/start: options for navigator.credentials.get
pub async fn passkey_login_start(
    State(s): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    h: HeaderMap,
) -> Response {
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    let Some((_, rp)) = origin_rp(&s.web, &h) else {
        return err(StatusCode::BAD_REQUEST, NO_PASSKEYS);
    };
    let ip = s.web.client_ip(addr, &h);
    if !s.web.allow(format!("pk-ip:{ip}"), 30, Duration::from_secs(600)) {
        return err(StatusCode::TOO_MANY_REQUESTS, "too many attempts, try again in a few minutes");
    }
    let ch = new_challenge(Purpose::Login);
    Json(json!({"challenge": b64e(&ch), "rpId": rp, "timeout": 120000, "userVerification": "preferred"})).into_response()
}

/// POST /api/web/passkey/login/finish {id, authenticatorData, clientDataJSON, signature} (base64url)
pub async fn passkey_login_finish(
    State(s): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Json(b): Json<Value>,
) -> Response {
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    let Some((origin, rp)) = origin_rp(&s.web, &h) else {
        return err(StatusCode::BAD_REQUEST, NO_PASSKEYS);
    };
    let ip = s.web.client_ip(addr, &h);
    if !s.web.allow(format!("pw-ip:{ip}"), 20, Duration::from_secs(600)) {
        return err(StatusCode::TOO_MANY_REQUESTS, "too many attempts, try again in a few minutes");
    }
    let field = |k: &str| b.get(k).and_then(Value::as_str).and_then(b64d);
    let (Some(id), Some(ad), Some(cd), Some(sig)) = (field("id"), field("authenticatorData"), field("clientDataJSON"), field("signature")) else {
        return err(StatusCode::BAD_REQUEST, "invalid passkey data");
    };
    let Some(ch) = take_challenge(&cd, None) else {
        return err(StatusCode::UNAUTHORIZED, "the request expired, try again");
    };
    let Some(pk) = s.db.pk_get(&id) else {
        warn!("web", "unknown passkey used (from {ip})");
        return err(StatusCode::UNAUTHORIZED, "this passkey is not known here (removed?)");
    };
    match crate::passkey::verify_assertion(&pk, &ad, &cd, &sig, &ch, &origin, &rp) {
        Ok(counter) => {
            s.db.pk_touch(&id, counter);
            good!("web", "{} signed in (passkey \"{}\")", pk.player, pk.name);
            start_session(&s, &h, &pk.player, "")
        }
        Err(e) => {
            warn!("web", "passkey sign-in of {} refused (from {ip}): {e}", pk.player);
            err(StatusCode::UNAUTHORIZED, "the passkey could not be checked")
        }
    }
}

/// POST /api/web/passkey/remove {id}
pub async fn passkey_remove(State(s): State<Arc<AppState>>, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if !csrf_ok(&h) {
        return err(StatusCode::FORBIDDEN, "missing X-CCYT-Web header");
    }
    let Some(sess) = s.web.session(&h) else {
        return err(StatusCode::UNAUTHORIZED, "not signed in");
    };
    let Some(id) = b.get("id").and_then(Value::as_str).and_then(b64d) else {
        return err(StatusCode::BAD_REQUEST, "invalid id");
    };
    if !s.db.pk_remove(&sess.player, &id) {
        return err(StatusCode::NOT_FOUND, "no such passkey");
    }
    info!("web", "{} removed a passkey", sess.player);
    Json(json!({"ok": true})).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::TempDb;

    fn web() -> (Web, std::path::PathBuf) {
        let f = std::env::temp_dir().join(format!("ccyt-test-web-{}-{}.json", std::process::id(), random_bytes(4).iter().map(|b| format!("{b:02x}")).collect::<String>()));
        (Web::new(f.clone(), false, &[]), f)
    }

    #[test]
    fn password_hashes_verify() {
        let h = hash_password("correct horse");
        assert!(h.starts_with("$argon2id$"), "{h}");
        assert!(verify_password(&h, "correct horse"));
        assert!(!verify_password(&h, "correct hors"));
        assert!(!verify_password("garbage", "correct horse"));
        assert_ne!(hash_password("correct horse"), h, "salted");
    }

    #[test]
    fn password_login() {
        let (web, f) = web();
        let t = TempDb::new("login");
        let db = Db::open(&t.0);
        db.set_pw_hash("Steve", Some(&hash_password("correct horse")));
        assert_eq!(password_check(&web, &db, "1.2.3.4", "steve", "correct horse"), Ok("Steve".to_string()));
        assert_eq!(password_check(&web, &db, "1.2.3.4", "Steve", "wrong horse"), Err((StatusCode::UNAUTHORIZED, WRONG)));
        assert_eq!(password_check(&web, &db, "1.2.3.4", "Nobody", "whatever12"), Err((StatusCode::UNAUTHORIZED, WRONG)));
        // a name without a password counts against the rate limit like a wrong password
        for _ in 0..10 {
            assert_eq!(password_check(&web, &db, "5.6.7.8", "Alex", "guess1234").unwrap_err().0, StatusCode::UNAUTHORIZED);
        }
        assert_eq!(password_check(&web, &db, "5.6.7.9", "Alex", "guess1234").unwrap_err().0, StatusCode::TOO_MANY_REQUESTS);
        let _ = std::fs::remove_file(f);
    }
}
