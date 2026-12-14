# Still videos, saved player state, password and passkey sign-in

## Why

- Many music uploads are one still picture for the whole track. Streaming them as video costs server CPU and network and shows nothing more than the cover.
- After a restart (of ccyt-server or of the Minecraft server and with it the computers) the player should carry on where it was: same queue, same track, same second, same shuffle/repeat. The history should survive too.
- Signing in should work from outside the game once a player has proven who they are with an in-game code: a fixed password, or a passkey when the dashboard runs over HTTPS.

## Goals

1. **Still video detection.**
   - The server tells the computer when a video does not move. The computer then shows the cover picture instead of the video and stops the video stream.
   - The result is remembered per video id, so the next play shows the cover at once.
2. **Saved state** in an SQLite file on the server (`ccyt.db` next to `web.json`, or `CCYT_DB_FILE`):
   - The history of every computer (the last 100 tracks, as now).
   - The last player state of every computer: queue, current track, position, playing or paused, shuffle, repeat, autoplay, volume.
   - Still video results.
   - Passwords and passkeys.
3. **Resume after a restart.**
   - **ccyt-server restarts:** the computers keep playing and reconnect, as now. The history is loaded from the database.
   - **A computer restarts** (chunk reload, Minecraft server restart): on its first connection it asks the server for its saved state, but only if its own queue is empty.
     - The server sends queue, index, position, shuffle, repeat, autoplay and volume.
     - The computer restores them and starts at that second.
     - It plays on if it was playing before, otherwise it stays paused.
4. **Password sign-in.**
   - A player who is signed in (via in-game code) can set, change or remove a password in the dashboard (*Settings → Sign-in*).
   - The login page then accepts name and password.
   - Stored as an Argon2id hash. The existing rate limits per IP and per name apply.
   - Removing the password, or "sign out all sessions" on a computer, still works as now.
5. **Passkey sign-in** (WebAuthn).
   - A signed-in player can add passkeys and remove them, in *Settings → Sign-in*.
   - The login page offers *Sign in with a passkey* when the browser supports it and the page is a secure context: HTTPS, or `localhost`.
   - The relying party id is the host the page was loaded from. The origin is checked against that host and the scheme; `X-Forwarded-Proto` is used only with `CCYT_TRUST_PROXY`.

## Non-goals

- Moving `web.json` and `playlists.json` into SQLite. They work and are already saved; moving them is risk without gain. Only new data goes into the database.
- Checking attestation statements of passkeys ("none" attestation is enough here: nobody needs to prove which authenticator model they use).
- Detecting videos that are still for a while and then move (lyric videos with a still start). Only the opening window decides.

## Approaches considered

- **Still detection.**
  - *Chosen:* while streaming, compare the frames the server renders anyway.
    - It costs nothing extra.
    - The first play shows the still frame for some seconds, then the cover.
  - *Not chosen:* a probe before streaming (ffmpeg seeking to several points). It costs several seconds per track before the video starts, and more yt-dlp/network load.
- **State storage.**
  - *Chosen:* the server stores what the computer reports anyway, about once a second.
  - *Not chosen:* the computer stores its own state in its settings file. That works without the server, but the user asked for one database on the server, and the dashboard can then show the last state of an offline computer.
- **Passkeys.**
  - *Chosen:* our own WebAuthn verification with pure Rust crates: `ciborium` for CBOR, `p256` (ES256), `ed25519-dalek` (EdDSA) and `rsa` (RS256).
  - *Not chosen:* `webauthn-rs`. It needs OpenSSL, which the static musl release builds (zigbuild) do not have.
- **SQLite.** `rusqlite` with the `bundled` feature: SQLite is compiled in, which works with zigbuild for x86_64 and aarch64 musl.

## Details decided

- **Still video threshold.**
  - Look at frames from 1 s to 10 s after the start of the stream; the first second may fade in.
  - Measure the mean absolute difference of the scaled RGB frames ffmpeg delivers.
  - If no frame differs from the reference frame by more than about 1.5 % of the value range, the video counts as still.
  - The server then sends `{"type":"static"}`, closes the stream and saves `static = 1` for the id.
  - A stream that started later than 0 s also decides.
  - Videos that move are saved as `static = 0` after the window, so they are not checked again.
- **Known still video:** the server sends `{"type":"static"}` right after `meta`, without starting ffmpeg.
- **Lua client.** `streamVideo` returns `"static"`, the track gets `noVideo = true` without an error message, and the cover is drawn. A new track tries video again (the server answers from the database).
- **State writes:** at most every 5 s per computer, and at once when the track or the queue changes. Saving every 1 s report would wear the disk for nothing.
- **Restore message:**
  - The computer sends `{"type":"restore"}` once per boot, when its queue is empty.
  - The server answers `{"type":"restore", queue, idx, pos, playing, shuffle, loop, autoplay, volume}`, or `{"type":"restore"}` with nothing in it.
  - A computer that follows another (multiroom) does not restore.
- **Password rules:** 8 to 128 characters. Setting or changing it needs an active session. The login page answers "wrong name or password" in both cases (no hint whether the name exists).
- **Passkeys:**
  - Up to 10 per player, each with a name, the date it was added and the date it was last used.
  - The signature counter is checked when the authenticator uses one (a counter of 0 means none).
  - Challenges are random 32 bytes, valid for 2 minutes and used once.
  - User verification is "preferred".
- **Rate limits:** password and passkey logins count against the same per-IP and per-name limits as code logins.
- **Plain HTTP:** the dashboard warns under the password field when the page is not HTTPS (the password crosses the network readable). Passkeys are hidden there, because browsers refuse them.

## Left to the builder

- Table layout and indexes.
- The exact Lua code for restoring (reusing the existing add/jump paths).
- How the dashboard *Settings → Sign-in* card looks, in the existing style.

## Order and releases

1. Still video detection with the database (it introduces `ccyt.db`).
2. History and player state with restore.
3. Password and passkey sign-in.

Each step is its own release.
