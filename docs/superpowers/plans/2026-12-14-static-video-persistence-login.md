# Computify: still videos, saved state, password and passkey sign-in

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rename the project to Computify. Show the cover instead of still videos. Save history and player state in SQLite and resume after restarts. Add password and passkey sign-in.

**Architecture:**
- A new `server/src/db.rs` wraps one `rusqlite::Connection` behind a `Mutex`. All new data lives there; `web.json` and `playlists.json` stay.
- Still detection runs in the video reader task of `video.rs`.
- Restore is a new control-socket message pair.
- WebAuthn is verified in a new `server/src/passkey.rs` with pure Rust crates.

**Tech Stack:** Rust (axum 0.8, tokio, rusqlite bundled, argon2, ciborium, p256, ed25519-dalek, rsa, sha2, base64), Lua (CC:Tweaked), vanilla JS dashboard.

**Spec:** `docs/superpowers/specs/2026-12-14-static-video-persistence-login-design.md`

## Global Constraints

- **Name:** the visible project name is **Computify**: README title, dashboard `<title>` and brand, Cargo `description`, Chat Box prefix, the egg name, the lyrics User-Agent URL.
- **Kept for compatibility:** the binary/package name `ccyt-server`, the `CCYT_*` env vars, `ytplayer.lua` and `ytplayer.*` settings, and release asset names.
- **Repository:** `wildesPepega/cctyt` becomes `wildesPepega/Computify` (`gh repo rename`). Default `CCYT_UPDATE_REPO` becomes `wildesPepega/Computify`. GitHub redirects the old URLs.
- **Database:** `ccyt.db` next to `web.json`, or `CCYT_DB_FILE`.
- **Release builds:** static musl (x86_64, aarch64) via cargo zigbuild. No OpenSSL, no system libraries.
- **Process:** each release: bump the minor version, `cargo test --release`, clippy shows no new warnings, README updated, then commit (`-c user.name=wildesPepega -c user.email=68642699+wildesPepega@users.noreply.github.com`, with the trailer `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`), tag, push, and watch CI.

## Review Focus

- **A database file that cannot be opened** (read-only volume): the server must still start, warn once, and run without saving. It must not crash.
- **Restore with a queue whose track ids are no longer valid, or a position beyond the duration:** the computer clamps the position (start at 0 when `pos >= duration - 2`) and does not loop on errors.
- **A computer that already has a queue when it connects** (the user added tracks before the server was reachable): no restore. Its own queue wins.
- **Passkey assertion with a wrong origin, an old challenge or a reused challenge:** rejected with 401. Each challenge works once.
- **Password login for a name without a password:** the same "wrong name or password" answer and the same rate limit as a wrong password.

---

### Task 0: Rename to Computify

**Files:**
- Modify: `README.md`, `server/Cargo.toml` (`description`), `server/web/index.html`, `server/web/app.js:1`, `cc/ytplayer.lua` (Chat Box prefix, test message), `server/src/main.rs:161`, `server/src/lyrics.rs:80`, `pterodactyl/egg-ccyt-server.json`, `pterodactyl/install.sh:35`.

- [ ] Replace the visible name and repository URLs as in Global Constraints.
  - Cargo description: `"Computify: YouTube music and video player server for CC:Tweaked (ComputerCraft) speakers and monitors, with a web dashboard"`.
- [ ] `gh repo rename Computify --yes`. Then point `origin` at `https://github.com/wildesPepega/Computify.git`, and update the repo description with `gh repo edit --description`.
- [ ] Build and test: `cargo test --release` passes.
- [ ] This ships with Task 1's release.

### Task 1: Database and still video detection (release v1.11.0)

**Files:**
- Create: `server/src/db.rs`.
- Modify: `server/Cargo.toml` (`rusqlite = { version = "0.32", features = ["bundled"] }`), `server/src/main.rs` (field `pub db: db::Db`, open at start), `server/src/video.rs`, `cc/ytplayer.lua` (`streamVideo`, `videoLoop`), `README.md`.

**Interfaces (produces):**
- `pub struct Db`.
- `Db::open(path: &Path) -> Db`: never fails. On error it logs and works without a connection; every method is then a no-op or returns `None`.
- `video_static(&self, id: &str) -> Option<bool>` and `set_video_static(&self, id: &str, still: bool)`.

**Still detector:**
- `pub struct StillCheck`, built with `StillCheck::new(fps: u32, start: f64)`.
- `fn push(&mut self, raw_rgb: &[u8]) -> Option<bool>` returns `Some(true)` when still, `Some(false)` when moving, `None` while undecided.
- Frames before 1 s of stream time are ignored. The reference is the first frame at or after 1 s. The decision comes at 10 s.
- A frame counts as moving when its mean absolute difference to the reference is above 1.5 % of 255.

**Protocol:**
- A known still video: the server sends `meta`, then `{"type":"static"}`, then closes; ffmpeg is not started.
- A video found still while streaming: `{"type":"static"}` replaces the next frame, and the stream ends.

**Lua:**
- `streamVideo` returns `"static"` on that message.
- `videoLoop` then sets `track.noVideo = true` without a status message, and the cover is drawn.

- [ ] **Test** `db::tests::video_static_roundtrip`: open a temp file, `set_video_static("abcdefghijk", true)`, reopen, and `video_static` returns `Some(true)`. An unknown id returns `None`. Opening a path in a missing directory returns a working no-op Db (`video_static` returns `None`, with no panic).
- [ ] **Test** `video::tests::still_check`:
  - 120 identical frames at fps 10 give `Some(true)` exactly at the frame for 10 s.
  - Identical frames plus one changed frame at 5 s give `Some(false)`.
  - Frames during the first second that differ are ignored.
- [ ] Implement `db.rs` with table `video(id TEXT PRIMARY KEY, still INTEGER, checked INTEGER)`, and `StillCheck`. Wire both into `video::handle`.
- [ ] Lua: handle `static`. Lua sim: a scenario where the fake video socket sends `static` ends with `noVideo` set and no status error.
- [ ] e2e: the real server with a known still music upload streams `static` within 10 s.
  - Check with a websocat-free Python ws client, or by the server log line `video  ... is a still picture, showing the cover`.
  - Check that a second request answers at once.
- [ ] README: a note under video. Bump to 1.11.0, then commit, tag, push and watch CI.

### Task 2: History and player state, restore after restart (release v1.12.0)

**Files:**
- Modify: `server/src/db.rs`, `server/src/web.rs` (history push at `web.rs:707`, state/queue messages from computers, the control loop), `cc/ytplayer.lua` (`controlLoop`, a new `applyRestore(m)`), `README.md`.

**Interfaces (produces):**
- `history_load(&self) -> HashMap<String, VecDeque<Value>>`, using the newest 100 per cid in play order.
- `history_add(&self, cid: &str, entry: &Value)`: inserts and trims to 100 for that cid.
- `state_save(&self, cid: &str, state: &Value)` and `state_get(&self, cid: &str) -> Option<Value>`.
  - The state is `{queue, idx, pos, playing, shuffle, loop, autoplay, volume, saved}`.

**Server:**
- Keep the last state and queue per cid in memory. Write at most every 5 s per cid, and at once when `track`, `idx` or the queue signature changes.
- On `{"type":"restore"}` from a computer, answer `{"type":"restore", ...state}` or `{"type":"restore"}`.

**Lua:**
- After the first successful control connection of this boot, if `#S.queue == 0` and not following, send `{"type":"restore"}`.
- On the answer, with a non-empty `queue`:
  - Set the queue via `cleanTracks`, then clamp `idx`.
  - `S.startAt = pos`, set to 0 when `pos >= duration - 2`.
  - Set shuffle, loop, autoplay and `setVolume(volume)`.
  - `S.playing = playing`, then `bump()`.
  - Status: `Restored: <title> at <m:ss>`.
- Only once per boot.

- [ ] **Test** `db::tests::history_trim_and_order`: add 105 entries for "a" and 3 for "b". `history_load` gives 100 for "a" (the newest last) and 3 for "b".
- [ ] **Test** `db::tests::state_roundtrip`: save, then get, returns an equal JSON value; saving again overwrites it.
- [ ] Implement it. Load history in `Web::new` (pass `&Db`, or load after construction in main).
- [ ] Lua sim scenario `restore.lua`:
  - The server answers restore with 3 tracks, idx 2, pos 42, playing true, shuffle true. The sim shows the stream for track 2 starting at 42 and shuffle on.
  - A second scenario: the queue is already filled before the connection, and no restore is sent.
- [ ] e2e:
  - A fake computer reports a state, the server restarts, the fake computer reconnects and asks restore, and gets the same queue, idx and pos ±5 s.
  - The history survives the restart in the dashboard.
- [ ] README: a section on what is saved. Bump to 1.12.0, then commit, tag, push and watch CI.

### Task 3: Password and passkey sign-in (release v1.13.0)

**Files:**
- Create: `server/src/passkey.rs`.
- Modify: `server/Cargo.toml` (`argon2 = "0.5"`, `ciborium = "0.2"`, `p256 = { version = "0.13", features = ["ecdsa"] }`, `ed25519-dalek = "2"`, `rsa = "0.9"`, `base64 = "0.22"` if not present), `server/src/db.rs`, `server/src/web.rs` (login handlers, rate limits), `server/src/main.rs` (routes), `server/web/index.html`, `app.js` and `app.css` (login page, Settings → Sign-in card), `README.md`.

**Database:**
- `pw_hash(&self, player: &str) -> Option<String>` and `set_pw_hash(&self, player: &str, hash: Option<&str>)`. Player names are matched case-insensitively and stored lowercase.
- `pk_add(&self, pk: &StoredPasskey)`, `pk_list(&self, player: &str) -> Vec<StoredPasskey>`, `pk_get(&self, cred_id: &[u8]) -> Option<StoredPasskey>`, `pk_touch(&self, cred_id: &[u8], counter: u32)`, `pk_remove(&self, player: &str, cred_id: &[u8]) -> bool`.
- `StoredPasskey { cred_id: Vec<u8>, player: String, name: String, alg: i64, key: Vec<u8> /* COSE key bytes */, counter: u32, created: u64, used: u64 }`.

**passkey.rs:**
- `parse_registration(attestation_object: &[u8], client_data_json: &[u8], challenge: &[u8], origin: &str, rp_id: &str) -> Result<(Vec<u8> cred_id, i64 alg, Vec<u8> cose_key, u32 counter)>`.
- `verify_assertion(pk: &StoredPasskey, auth_data: &[u8], client_data_json: &[u8], signature: &[u8], challenge: &[u8], origin: &str, rp_id: &str) -> Result<u32 new_counter>`.
- Checks:
  - `type` (`webauthn.create` or `webauthn.get`).
  - The challenge (base64url) and the origin.
  - The rpIdHash is the SHA-256 of `rp_id`.
  - The UP flag is set.
  - The signature over `auth_data || sha256(client_data_json)`.
  - The counter is greater than the stored one, unless both are 0.
- Algorithms: -7 ES256, -8 EdDSA, -257 RS256.

**Routes** (all need the CSRF header; the session is required where noted):
- `POST /api/web/password {password|null}`: session required. Set or remove the password.
- `POST /api/web/login/password {player, password}`: sets the session cookie like a code login.
- `POST /api/web/passkey/register/start {}`: session required. Returns the creation options (challenge, rp `{id, name:"Computify"}`, user `{id: sha256(player)[..16], name, displayName}`, `pubKeyCredParams` -7, -8, -257, `excludeCredentials`).
- `POST /api/web/passkey/register/finish {name, attestationObject, clientDataJSON}`: base64url.
- `POST /api/web/passkey/login/start {}`: returns `{challenge, rpId}` (discoverable credentials, no allowList).
- `POST /api/web/passkey/login/finish {id, authenticatorData, clientDataJSON, signature}`: sets the session cookie.
- `POST /api/web/passkey/remove {id}`: session required.
- `GET /api/web/signin`: session required. Returns `{password: bool, passkeys: [{id, name, created, used}]}`.

**Origin and rp id:**
- Taken from the `Host` header and the scheme: `https` when `X-Forwarded-Proto: https` and `CCYT_TRUST_PROXY` is on. Otherwise `http`.
- The rp id is the host without the port.

**Challenges:** kept in memory with a 2 minute expiry, removed on use.

**Dashboard:**
- **Login page:** tabs or links *Code from the game* / *Password*, plus a *Sign in with a passkey* button when `window.PublicKeyCredential && isSecureContext`.
- ***Settings → Sign-in* card:**
  - Set, change or remove the password, with a warning when `location.protocol !== "https:"` and the host is not localhost.
  - The passkey list with *Add passkey* (asks a name) and remove buttons.

**Tests:**
- [ ] `passkey::tests::es256_roundtrip`:
  - Generate a p256 key in the test, build authData (rpIdHash, flags 0x45 with AT, counter 0, attested credential data with the COSE EC2 key), clientDataJSON and an attestationObject with `fmt:"none"`.
  - `parse_registration` returns the cred id and key.
  - Sign an assertion with counter 1: `verify_assertion` returns 1.
  - The same with a wrong origin gives Err. A wrong challenge gives Err. A counter of 1 again, after the stored 1, gives Err.
- [ ] `passkey::tests::ed25519_roundtrip`: the same for EdDSA.
- [ ] `web::tests::password_login`:
  - Set the hash for "Steve".
  - The right password returns a session; the wrong one returns 401 "wrong name or password".
  - An unknown name gives the same 401 and counts against the rate limit.
- [ ] Implement it.
- [ ] e2e (curl): set the password with the Steve cookie, log in with the password into a new cookie jar, and check that `/api/web/computers` works with it.
- [ ] e2e (browser):
  - The login page shows the password form.
  - The Settings card shows "password set".
  - Firefox WebDriver BiDi has no virtual authenticator, so the passkey browser flow is covered by the Rust tests only. Say so in the report.
- [ ] README: sign-in section (password, passkey, the HTTPS note) and API routes. Bump to 1.13.0, then commit, tag, push and watch CI.
