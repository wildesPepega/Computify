# Computify – music and video player for CC:Tweaked

A YouTube player for ComputerCraft (CC:Tweaked). It plays audio through speakers and shows the cover, controls and queue on the computer and on any number of monitors.

```
server/       Rust API (axum + yt-dlp + ffmpeg)
cc/           ytplayer.lua – client for the Advanced Computer
pterodactyl/  egg (egg-ccyt-server.json) + install script
```

## Quality

**Audio.** `speaker.playAudio` takes 48 kHz mono 8-bit audio and encodes it to DFPWM internally. That is why the server sends raw PCM instead of DFPWM. With DFPWM, the audio would be lossy-encoded twice. The ffmpeg chain on the server:

- `highpass 25 Hz`: removes DC offset and sub-bass, which saves headroom for 8 bit and DFPWM.
- `loudnorm` (EBU R128, −14 LUFS, true peak −1.5 dB): all tracks are equally loud and nothing clips.
- `lowpass 12 kHz`: DFPWM handles high frequencies badly. In a round-trip simulation of CC:Tweaked's DFPWM encoder and client decoder this gives about +3.7 dB SNR. The decoder's own low-pass removes most content above that anyway.
- `soxr` at precision 28: high-quality resampling to exactly 48 kHz and a downmix to mono. If libsoxr is missing, the server falls back to swr with a long filter automatically.
- 8-bit quantisation **without** dither. DFPWM re-encodes dither noise as audible hiss in quiet parts. Without dither, silence stays completely silent.

**Cover art.** A monitor can only show 16 colours at a time. Every text cell has 2×3 sub-pixels but only 2 colours. The server optimises the image for exactly these limits:

- It trims letterbox bars and scales with Lanczos3 to the exact sub-pixel area.
- The palette is computed with k-means++ in the OKLab colour space. 5 slots stay fixed for the UI, 11 are optimised per image.
- For every cell it tests all 120 colour pairs and picks the best one.
- Floyd-Steinberg dithering respects the 2-colours-per-cell rule.

**Video.** The video can play on the screen with the largest cover area, synced to the audio. The server fetches a 360p video-only stream, lets ffmpeg output frames at the chosen frame rate and converts every frame with the same cover pipeline. Each frame's palette starts from the previous one, which is faster and flickers less. Frames are sent as blit-ready binary data, so Lua does no conversion. The client aligns every frame to the audio clock and drops late frames.

**Still videos.** Many music uploads are one picture for the whole track. The server compares the frames from 1 s to 10 s of a video; when nothing changes, the computer shows the cover instead and the video stream stops. The result is saved per video, so the next time the cover appears at once.

**Volume above 100 %.** Minecraft clamps a sound's gain to 1, so speaker volumes above 1 only make it audible further away. Above 100 % the client therefore amplifies the samples itself, with a soft limiter instead of hard clipping.

**Spatial sound.** Speakers in CC always play positionally; a fully non-positional mode does not exist. With spatial sound off, the speakers play at maximum range (48 blocks) so loudness barely drops with distance, and the volume is applied to the samples instead. Left/right panning remains (Minecraft's *Directional Audio* option affects it; several speakers around the room help).

**Text.** The CC font has 256 glyphs: ASCII plus ISO-8859-1 (umlauts, accents, ß, ñ, ...). Those are shown as they are. The server transliterates other scripts to Latin letters (Cyrillic, Greek, Korean, Arabic, Japanese/Chinese as pinyin-style romanisation) and drops emoji. Typed umlauts work in the search; the on-screen keyboard on monitors has an `äé` layer.

**Start time.** The first play of a track needs a yt-dlp lookup (2–5 s). The client therefore asks the server to prepare the next track while the current one plays, and the server keeps played tracks in a disk cache. Cached tracks start in well under a second.

**SponsorBlock** (on by default): sponsor segments, self-promotion, "subscribe" reminders and non-music parts of music videos are cut out by the server before the audio reaches the speaker, gaplessly. Only a 4-character hash prefix of the video ID is sent to SponsorBlock.

**Autoplay** (on by default, `Auto` button): when the last track of the queue starts, related tracks from YouTube's mix are appended.

**Spotify and other services.** Paste a Spotify, Deezer, Tidal, Apple Music, SoundCloud or Bandcamp link (track, album or playlist, also `spotify:track:…`) into the search, in-game or in the dashboard. The server converts it with [linkhop](https://linkhop.paul.wtf/api/v1/docs) to the matching YouTube Music tracks: a track becomes one track, an album all its tracks, a playlist or an artist (top tracks) up to 100 tracks. Short links (`spotify.link`, `deezer.page.link`, `on.soundcloud.com`) work too. Spotify and Deezer playlists, albums and artists are read from the service itself, so private-looking editorial playlists work as well. Long lists start at once: the first 20 tracks play while the server converts the rest in the background and adds it to the queue. Only the link (and for Spotify/Deezer lists the track links) are sent to linkhop.

**Crossfade** (default 4 s, menu, dashboard or `set ytplayer.crossfade 0..12`): the server mixes the end of a track into the start of the next one in the same stream (equal-power fade), so there is no gap and no reconnect. At the end of the queue the track fades out.

**Quiet hours and auto-stop** (dashboard *Settings* page or settings): `ytplayer.quiet` (e.g. `22:00-07:00`, server clock) pauses the music or, with `ytplayer.quietmode limit`, caps the volume at `ytplayer.quietvol`. `ytplayer.idlestop` pauses after that many minutes without anyone within `ytplayer.idlerange` blocks of the Player Detector.

**Multiroom.** In the dashboard (*Settings* page, *Multiroom*) a computer can play along with another one: same queue, same track, same position, within a few tenths of a second (the computers share the Minecraft server's clock and re-sync when they drift more than 0.4 s). Controls on the following computer, in-game or in the dashboard, act on the leading one; volume, quiet hours and auto-stop stay per room. You need the *settings* right on the follower and the *play* right on the leader. In-game: options menu, *Multiroom*, to play alone again. `CCYT_LINKHOP` sets another linkhop instance (`0` = off), `CCYT_LINKHOP_KEY` an API key.

## Web dashboard

Open the server URL (e.g. `http://1.2.3.4:8080/`) in a browser. It works like a desktop music app:

- **Layout:**
  - On the left are Home, Search and *Your Library*, a list of your playlists. The library can be folded to a narrow rail of covers.
  - In the middle are the pages.
  - On the right is the *now playing view*: big cover, a lyrics card and the next track. The queue button shows the queue there instead.
  - At the bottom is the player bar.
- **Computers:** the computer you control is picked in the player bar with the devices button. The list shows every online computer you may control.
  - Give each computer a **name and an icon** with its ⋮ menu or in *Settings → This computer*. This needs the *settings* right.
  - The name is kept on the server. Leave it empty to use the computer's own label.
- **Full screen player** (the button at the bottom right, or the key `F`):
  - Big cover on a blurred background, with all controls.
  - It switches to synced **lyrics** (click a line to jump there) or to the queue.
  - Esc closes it. When the mouse rests, the controls fade out.
- **Phones:** a mini player sits above the bottom navigation. Tap it for the full screen player, which is the Now playing screen. The library becomes a menu.
- **Live:** the page gets every change at once (Server-Sent Events). The computers report changes immediately. A click shows its result before the computer confirms it; if the computer refuses, the page goes back.
- **Home:** quick tiles for your playlists, recently played tracks, and all playlists. Hover a tile and press play to start it.
- **Search:**
  - The search field is always at the top, in the middle, next to the Home button. Press Enter to open the results page (it has its own address, so Back returns to it).
  - Suggestions appear while you type.
  - Searches go straight to YouTube's own search API (well under a second). If that fails, yt-dlp is used; `CCYT_FAST_SEARCH=0` always uses yt-dlp.
  - Links show their tracks with *Play all*, *Add all to queue* and *Save as playlist*.
- **Track lists:**
  - Double-click a track to play it, or tap it on touch screens.
  - Click to select it. Ctrl or Shift click selects more; Delete removes the selected tracks.
  - Right-click (or ⋮) gives the track menu. Drag a cover to reorder.
- **Playlists** are stored on the server, in `playlists.json` next to `web.json` (or `CCYT_PLAYLIST_FILE`).
  - Create them, import a YouTube, Spotify or Deezer playlist or album link, or save the queue.
  - Add tracks with the ⋮ menu and reorder them by dragging.
  - Play or append them on any computer, also in-game (options menu, *Playlists*). The page header takes the colour of the cover.
  - A playlist is private, public (everyone signed in may play it) or shared with a group (its members may also edit it).
  - The heart puts a track into your own *Favorites*.
  - **Download** (the arrow button on a playlist page): the server keeps every track of the playlist in its cache (`CCYT_CACHE_MB`), so each track starts at once and does not need YouTube when played. The page shows the progress.
    - Downloaded tracks are never deleted to make room. Tracks that cannot be downloaded are tried again every 10 minutes.
    - When the downloaded tracks alone fill the cache, downloading stops; raise `CCYT_CACHE_MB` or remove a download.
    - Only the owner and the editors of a playlist can download it.
- **Recently played:** the last 100 tracks of each computer, saved in `ccyt.db`.
- **Saved state:** every computer's queue, current track and second, playing or paused, shuffle, repeat, autoplay and volume are saved on the server (about every 5 seconds, at once when the track or the queue changes, and when the computer goes offline).
  - When a computer starts with an empty queue (chunk reload, Minecraft server restart), it continues there: same track, same second, playing if it was playing.
  - If tracks were added before the server answered, those win. Computers that follow another one (multiroom) do not restore.
- **Skip votes:** players without the *play* right can vote to skip. At `skipvotes` votes (default 2, set in *Settings*) the track is skipped.
- **Alarms** (*Settings*): play a playlist at a set time on chosen weekdays (Minecraft server clock), optionally with its own volume. Up to 10 per computer.
- **Lyrics on big monitors:** the big now-playing layout shows the current line under the title (`ytplayer.lyrics`, on by default). Only the title, artist and duration of the track are sent to lrclib.net.
- **Keys:** space = play/pause, `/` = search field, `F` = full screen player, Esc = close.

**Sign-in without passwords** (needs [Advanced Peripherals](https://www.curseforge.com/minecraft/mc-mods/advanced-peripherals)):

1. Enter your Minecraft name and press *Send code*.
2. Every online player computer gets its own one-time code from the server. A computer only passes it on if you have rights on it (or it is unclaimed) and its **Player Detector** sees you within `ytplayer.webrange` blocks (default 16).
3. The **Chat Box** sends the code privately to you, nobody else sees it (Advanced Peripherals 0.7 and 0.8 are supported). Without a Chat Box the code is shown on the computer's screens for a minute (anyone looking at the screen can read it).
4. Enter the code. You stay signed in for 30 days.

**Password and passkeys** (after signing in once with a code): in *Settings → Sign-in* you can set a password (8 to 128 characters, stored as an Argon2id hash) and add passkeys (up to 10). The login page then offers *Sign in with a password* and *Sign in with a passkey*.
- Passkeys need a secure page: an HTTPS reverse proxy with `CCYT_TRUST_PROXY=1` (the server takes the host from `Host` and the scheme from `X-Forwarded-Proto`), or `localhost`.
- Over plain HTTP a password crosses the network readable; the dashboard warns about it.
- Failed password and passkey logins count against rate limits per IP and per name.

**Rights** work like Discord roles. Every player computer can have an **owner** (may do everything) and **rules**. A rule is for *everyone*, a **group** or one player and allows (✓) or denies (✕) single rights:

| Right | Allows |
|---|---|
| `play` | play/pause, skip, seek, repeat, shuffle, jump in the queue |
| `queue` | add, remove, reorder and clear tracks |
| `volume` | change the volume |
| `settings` | autoplay, video, SponsorBlock, crossfade, quiet hours, alarms, skip votes, multiroom |
| `ingame` | use the monitors and keyboard (lock, see below) |
| `manage` | change the rules (only rights you have yourself) |

Rules are applied in this order: everyone, then all groups the player is in, then the player's own rule, denies before allows. Example: everyone may `play`, the group *DJs* may also `queue`, and Eve is a DJ but has `queue` denied. Presets for new rules: *Listener* (play, volume), *DJ* (+ queue, in-game), *Trusted* (+ settings), *Admin* (+ manage). A player with no right at all gets no login code from that computer and does not see it in the dashboard.

- **Groups** are made in the dashboard (*Rights & groups* page): name, colour and members. Any signed-in player can create groups; only the creator (and admins) can change them. A group does nothing until a computer's rules list it, then it works on every such computer. The server sends the member lists to the computers, so the in-game lock knows them too.
- **Admins:** `CCYT_ADMINS=Steve,Alex` gives these players every right on every computer and every group.
- Unclaimed computer (no owner, no rules): everyone can use it in-game. In the dashboard only players whose code came from this computer can control it, and they can **claim** it.
- On the computer: `ytplayer owner <name>`, `ytplayer allow <name|@group|everyone> [listener|dj|trusted|admin]` (default *trusted*), `ytplayer deny <name|@group|everyone>` (removes the rule), `ytplayer rights`. `ytplayer webtest <name>` shows what a player may do. Users of v1.6 become rules with *trusted*.
- **In-game lock:** with an owner set, monitors and keyboard only react while a player with the `ingame` right is within `ytplayer.lockrange` blocks (default 8) of the computer's Player Detector; anyone else sees *Locked*. Ctrl+T is blocked the same way. Monitors do not report who touched them, so a stranger standing next to such a player can still press buttons. Without a Player Detector the controls stay locked, but Ctrl+T works so the owner can never be locked out. `set ytplayer.lock false` turns the lock off. Protect the computer itself too (claims or a protection mod): whoever can break it or boot it from a disk can change its settings.

Security: codes are random (40 bit), valid for 5 minutes and one use, with 5 attempts. Login requests and code attempts are rate-limited per IP and per name. The server stores only SHA-256 hashes of codes and session tokens (`web.json`, mode 600). The cookie is `HttpOnly` and `SameSite=Strict`, and every state-changing request needs a custom header (CSRF). The page has a strict Content-Security-Policy. The dashboard only forwards a fixed set of commands with checked values, never code. *Web: sign out all* in the options menu ends every session that signed in with a code from that computer. The page always gives the same answer whether or not you are near a computer, so it does not reveal where players are.

**Use HTTPS** when the dashboard is reachable from the internet: over plain HTTP (the Pterodactyl default) the session cookie can be read on the network. Put a reverse proxy with TLS in front (it should send `X-Forwarded-Proto: https`, then the cookie gets `Secure`). Set `CCYT_TRUST_PROXY=1` only behind your own proxy, so rate limits use the real client IP. `CCYT_WEB=0` turns the dashboard off. The dashboard does not need `CCYT_TOKEN`; the player computers do.

## Server

### Pterodactyl

1. In the panel, go to *Admin → Nests → Import Egg* and import `pterodactyl/egg-ccyt-server.json`.
2. Create a server with the egg.
3. The install script downloads the prebuilt static binary from the [latest release](https://github.com/wildesPepega/Computify/releases/latest) (x86_64 or aarch64), plus `yt-dlp` and a static `ffmpeg` into `bin/`. No compiler is needed.
4. Start the server. The console shows the settings and then `ccyt listening on 0.0.0.0:<port>`. Each line after that has the time, an area (`audio`, `video`, `cache`, `link`, `web`, `update`, `yt-dlp`) and a readable message with song titles, e.g. `14:03:22  audio    ▶ "Never Gonna Give You Up" from 0:00 · stereo · from cache`. Errors are red, warnings yellow; `NO_COLOR=1` or `CCYT_COLOR=0` turns colours off.

Variables:

| Variable | Meaning |
|---|---|
| `CCYT_TOKEN` | Optional API key. If set, the client must use `ytplayer <url> <key>`. |
| `AUTO_UPDATE` | `1` installs new ccyt-server releases from GitHub by itself (on start and every 6 hours, only while nothing plays). The binary is checked against the release's SHA-256 file. The in-game client updates itself from the server on its next start. |
| `CCYT_DB_FILE` | SQLite database (default `ccyt.db` next to `web.json`): still video results, history, the last player state of every computer, passwords and passkeys. If it cannot be opened, the server runs without saving these. |
| `CCYT_CACHE_MB` | Disk cache for songs and videos in `cache/` (default 2048 MB, `0` = off). Cached tracks start without yt-dlp and seek instantly; the least recently played are deleted first, except the tracks of downloaded playlists. |
| `AUTO_UPDATE_YTDLP` | The server installs the yt-dlp onedir build into `bin/yt-dlp-dir` itself and, with this set to `1`, checks for updates on start and every 12 hours (recommended). |
| `CCYT_COOKIES` | Path to a `cookies.txt`. Needed when YouTube says *"Sign in to confirm you're not a bot"*, which often happens on datacenter IPs. |
| `CCYT_YTDLP_ARGS` | Extra yt-dlp arguments. |
| `CCYT_AUDIO_FILTER` | Custom ffmpeg filter chain, for experts only. |
| `CCYT_VERSION` | Release to install: `latest` or a tag such as `v1.0.0`. |
| `CCYT_ADMINS` | Minecraft names (comma separated) with every right on every computer and group in the dashboard. |
| `CCYT_FAST_SEARCH` | `0` sends searches to yt-dlp instead of YouTube's search API (default on, falls back to yt-dlp by itself). |
| `CCYT_LINKHOP` | linkhop instance for Spotify/Deezer/Tidal/Apple Music/SoundCloud links (default `https://linkhop.paul.wtf`, `0` = off). `CCYT_LINKHOP_KEY`: optional API key. |
| `BUILD_FROM_SOURCE` | `1` compiles with cargo instead of downloading the binary. Needs about 1.5 GB of RAM. |

### Manual

You need Rust, plus `yt-dlp` and `ffmpeg` in your `PATH`.

```sh
cd server
cargo build --release
SERVER_PORT=8080 CCYT_TOKEN=secret ./target/release/ccyt-server
```

More environment variables: `CCYT_BIND` (default `0.0.0.0:$SERVER_PORT`), `CCYT_YTDLP` and `CCYT_FFMPEG` (paths to the binaries). Without `CCYT_YTDLP` and without `yt-dlp` on the `PATH`, the server installs yt-dlp into `CCYT_YTDLP_DIR` (default `bin/yt-dlp-dir`); `CCYT_YTDLP_AUTOUPDATE=1` keeps it up to date.

### API

| Endpoint | Description |
|---|---|
| `GET /api/health` | `{"ok":true,"version":"x.y.z"}` |
| `GET /api/related?id=..&limit=10` | Related tracks (YouTube mix) for autoplay. |
| `GET /api/prefetch?id=..&video=0&sb=..` | Resolves and caches a track in the background; the client calls it for the next track. |
| `GET /api/search?q=..&limit=10` | `{"results":[{id,title,author,duration}]}` |
| `GET /api/resolve?q=..` | Like `search`, but video and playlist URLs are resolved directly; Spotify/Deezer/Tidal/Apple Music/SoundCloud/Bandcamp links are converted via linkhop. Long lists return the first tracks and `"more":"<token>"`; `GET /api/resolve?more=<token>` returns the rest (once, within 10 minutes). |
| `GET /api/thumb?id=..&w=..&h=..&fixed=f:111111,0:f0f0f0&fit=contain\|cover&dither=0.85` | Cover for `w`×`h` text cells: `{palette:[16], rows:[[text,fg,bg]]}`. `text` is base32-encoded, character = `128 + tonumber(c, 32)`. |
| `WS /api/stream?id=..&start=0&chunk=16384&ch=1&sb=..` | Pull protocol: the server first sends `{"type":"meta",...,"skips":[[a,b]]}`. The client sends `"n"` and receives one binary block of u8 PCM (sample = byte − 128): `ch=1` mono, `ch=2` left then right, `ch=3` left, right, mono (each `chunk` bytes). `sb` lists SponsorBlock categories; those segments are cut out and listed in `skips`. At the end the server sends `{"type":"eof"}`. Crossfade: `&xfade=4&next=<id>`; the client may change the next track any time with the text `{"next":"<id>"}`. When the stream continues with the next track the server sends `{"type":"next","id":..,"duration":..,"skips":[..]}` right before the first mixed block. |
| `WS /api/video?id=..&start=0&w=..&h=..&fps=10&fixed=..&bg=f&dither=0.5` | Pull protocol like `stream`. Each binary frame holds 48 bytes of palette (16 × RGB), then per row `w` bytes of text (chars 128–159), `w` bytes of fg and `w` bytes of bg (hex digits). Frame `k` belongs to `k / fps` seconds of video after `start`, with the same `skips` cut out as in the audio. `{"type":"static"}` instead of frames: the video is one still picture (show the cover). |
| `GET /api/lyrics?id=..&title=..&author=..&dur=..` | Lyrics from lrclib.net: `{"synced":[[seconds,line]]\|null,"plain":..}` (cached 1 h). |
| `GET /ytplayer.lua` | Returns the Lua client with the server URL already filled in. |

The dashboard uses `/api/web/*` with its session cookie: `events?cid=` (Server-Sent Events `computers`, `state`, `queue`, `groups`, `playlists`, `history`, each with the same JSON as the matching GET), `computers`, `state`, `history`, `search`, `suggest`, `lyrics`, `playlists` (GET list, POST `create`/`rename`/`delete`/`share`/`add`/`remove`/`move`/`fav`/`offline` (`{id, on}`: download)), `playlist?id=` (with `cached`, `unique`, `failed` and `cache_full` for the download state), `groups`, `cmd`, `password` (POST `{password}`, `null` removes it), `login/password` (POST `{player, password}`), `signin` (GET: password set, passkeys), `passkey/register/start`, `passkey/register/finish`, `passkey/login/start`, `passkey/login/finish`, `passkey/remove`, `computer` (POST `{cid, name, icon}`: name up to 32 characters, "" = the computer's own label; icon one of `speaker`, `tv`, `home`, `bed`, `kitchen`, `music`, `party`, `work`, `tree`, `castle`, `boat`, `pickaxe`; needs the settings right). Commands for `cmd`: `toggle`, `next`, `prev`, `seek`, `jump`, `volume`, `add` (`mode` `now`/`next`/`queue`), `remove`, `removemany`, `move`, `clear`, `set`, `alarm`, `follow`, `vote`, `perm`. Computers ask the control socket for `{"type":"playlists"}`, `{"type":"playlist","id":..}` and, once after starting with an empty queue, `{"type":"restore"}` (answer: `{"type":"restore", queue, idx, pos, playing, shuffle, loop, autoplay, volume}`, or only the type when nothing is saved).

If a token is set, every `/api` call needs `?key=<token>` or the `X-CCYT-Key` header.

## Minecraft / CC:Tweaked

**Important:** By default, CC:Tweaked blocks HTTP connections to private addresses (`127.0.0.1`, `192.168.x.x` and so on). If the API runs in the same network or on the same machine, add an exception in `config/computercraft-server.toml` (on servers in `world/serverconfig/`) before the `$private → deny` rule:

```toml
[[http.rules]]
    host = "192.168.1.50"   # IP of the API
    action = "allow"
```

Without this exception the client reports `Domain not permitted`.

### Installing in-game

```
wget http://<server>:<port>/ytplayer.lua ytplayer.lua
ytplayer                    -- or: ytplayer http://<server>:<port> <key>
```

The server URL and key are saved, so afterwards `ytplayer` is enough.

### Setup

- An **Advanced Computer** is required.
- You need at least one **speaker**. Multiple speakers play the same audio in sync.
- **Stereo:** run `ytplayer setup` once. Every speaker plays a tone and you assign it to *left*, *right* or *both*. Left/right speakers then get their own channel, *both* gets the mono mix.
- **Monitors** are optional, in any number and size. Advanced monitors are needed for colour and touch.

The UI adapts automatically:

| Setup | Behaviour |
|---|---|
| computer only | Full UI on the terminal: cover, controls, queue, search via keyboard. |
| 1 monitor | Full UI on the monitor. Search works through an on-screen keyboard. |
| 2 monitors | The largest shows *Now Playing* with a big cover, the second shows queue, search and controls. |
| 3+ monitors | All others show the cover in full screen with title and progress. |

The **Queue** button in the header shows or hides the queue on that screen. With the queue hidden you get a fullscreen player like Spotify's: the cover centred, below it title, artist, progress bar and controls. On big screens (from 40×24 characters) the layout follows Spotify's *Now Playing*: title and artist on the left, the progress bar over the full width with the times below, big pixel-icon buttons (shuffle, previous, a round play/pause button in the middle, next, repeat) and a bottom row with the options and a volume slider. On very big screens the buttons are twice as large. The choice is saved per screen.

For each screen the client picks the layout with the largest cover area based on the aspect ratio: on wide screens the cover goes left, on tall screens it goes on top. Screens too flat for a list show *Now Playing* only. Very small screens (below 26×7 characters) show a mini view. The monitor text scale is chosen automatically: 0.5 for cover screens so the image is as sharp as possible. You can attach, remove or enlarge monitors while the player is running.

Options:

```
set ytplayer.scale 1                               -- fixed text scale instead of auto
set ytplayer.roles monitor_0=now,monitor_1=list    -- roles: full | now | list | art
set ytplayer.hidequeue monitor_0                   -- screens with hidden queue (normally set via the Queue button)
set ytplayer.video false                           -- video off (normally set via the Vid button)
set ytplayer.fps 20                                -- video frame rate, 1-20 (Minecraft runs 20 ticks/s, so 20 is the limit)
set ytplayer.spatial false                         -- spatial sound off (normally via the 3D button or by tapping the volume)
set ytplayer.videooffset 0.2                       -- shift the video vs. the audio in seconds (+ = later)
set ytplayer.sponsorblock false                    -- don't skip SponsorBlock segments
set ytplayer.sbcats sponsor,music_offtopic         -- SponsorBlock categories (sponsor, selfpromo, interaction, intro, outro, preview, music_offtopic, filler)
set ytplayer.autoplay false                        -- stop when the queue ends instead of playing related tracks
set ytplayer.autoupdate false                      -- don't update the client from the server on start
set ytplayer.speakers speaker_0=left,speaker_1=right  -- stereo roles (normally via "ytplayer setup")
set ytplayer.web false                             -- no web dashboard connection
set ytplayer.webrange 8                            -- Player Detector range for web sign-in
set ytplayer.crossfade 6                           -- crossfade in seconds, 0 = off (default 4)
set ytplayer.quiet 22:00-07:00                     -- quiet hours (server clock), empty = off
set ytplayer.quietmode limit                       -- during quiet hours: pause (default) or limit
set ytplayer.quietvol 0.2                          -- volume cap for quietmode limit
set ytplayer.idlestop 15                           -- pause after 15 min with nobody near the Player Detector
set ytplayer.idlerange 16                          -- Player Detector range for idlestop
set ytplayer.lock false                            -- with an owner: don't lock monitors/keyboard
set ytplayer.lockrange 5                           -- Player Detector range for the lock (default 8)
```

Most of these can also be changed in-game in the options menu (`...` button).

### Controls

- **Touch and mouse:** tap a track to play it, `x` removes it. Tap a search result (or its `+`) to add it to the queue, `►` plays it right away. Tap the progress bar to seek.
- **Links:** paste or type any YouTube link, or a Spotify/Deezer/Tidal/Apple Music/SoundCloud/Bandcamp link, and press `Enter` (or OK on the on-screen keyboard). Supported: `youtu.be/…`, `youtube.com/watch?v=…`, `/shorts/…`, `/live/…`, `/embed/…`, `m.` and `music.youtube.com`, links without `https://`, bare video IDs and playlists (`list=…`). Timestamps (`t=90`, `t=1m30s`, `start=…`, `#t=…`) start the track at that position. A playlist link with a video (`watch?v=…&list=…`) starts at that video.
- **Keyboard on the computer:** type to search, `Enter` searches or loads a link, `Tab` switches the view, `←`/`→` seeks ±10 s, `↑`/`↓` scrolls, Space (with an empty search) pauses.
- **Buttons:** previous, play/pause, next, volume −/+ (0–300 %), `Rpt` (off / all / one), `Shuf` (shuffle), `3D` (spatial sound on/off, also by tapping the volume in the header), `Auto` (autoplay), `Vid` (video on/off), `...` (options menu: every setting, also on small screens). The header shows the measured video frame rate in the middle; tap it to switch between 5/10/15/20 fps.

## Development

Releases are built by GitHub Actions (`.github/workflows/release.yml`) as static musl binaries for x86_64 and aarch64. Push a tag such as `v1.0.1` to publish a new release.

```sh
cd server && cargo test --release    # image renderer test
# Preview any image the way CC shows it:
CCYT_TEST_IMG=image.png CCYT_TEST_OUT=preview.png cargo test --release -- --nocapture
```
