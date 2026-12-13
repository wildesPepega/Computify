//! Audio streaming: cached file or yt-dlp URL -> ffmpeg -> 48 kHz 8-bit PCM -> WebSocket (pull protocol).
//!
//! Why PCM instead of DFPWM: `speaker.playAudio` encodes to DFPWM internally.
//! If the server sent DFPWM, the audio would be lossy-encoded twice
//! (DFPWM -> Lua decoder with low-pass -> DFPWM). With PCM there is exactly one encode.
//!
//! Protocol (WebSocket /api/stream?id=..&start=..&chunk=..&ch=1&sb=sponsor,music_offtopic):
//!   Server -> Text   {"type":"meta","rate":48000,"chunk":N,"ch":C,"start":s,"duration":d,"skips":[[a,b]..]}
//!   Client -> Text   "n"                       (request next block)
//!   Server -> Binary C planes of N bytes u8-PCM (sample = byte - 128)
//!                    ch=1: mono | ch=2: left, right | ch=3: left, right, mono
//!   Server -> Text   {"type":"eof"} | {"type":"error","msg":".."}
//! `skips` (SponsorBlock, absolute seconds) are already cut out of the audio; the client
//! uses them to map played time to the position in the video.
//!
//! Crossfade (&xfade=<seconds>&next=<id>): the last `xfade` seconds of the track are held back.
//! About 30 s before the end the next track is prepared (source + a waiting ffmpeg). At the end
//! both are mixed (equal power) and the stream simply continues with the next track:
//!   Server -> Text   {"type":"next","id":..,"duration":..,"skips":[..]}   before the first mixed block
//! The client tells the server its next track any time with the text {"next":"<id>"} ("" = none).
//! Without a next track (end of the queue) the held-back end is faded out.

use anyhow::Result;
use axum::extract::ws::{Message, WebSocket};
use std::time::Duration;
use serde_json::json;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, watch};

use crate::cache::Kind;
use crate::self_update::ActiveGuard;
use crate::AppState;

pub const RATE: u32 = 48_000;

/// Filter chain tuned for the speaker's DFPWM encode (measured with a DFPWM round-trip
/// simulation of CC:Tweaked's encoder + client decoder):
///  * highpass 25 Hz:   removes DC/sub-bass, saves headroom
///  * loudnorm:         EBU R128 loudness normalisation (all tracks equally loud), true peak -1.5 dB
///  * lowpass 12 kHz:   DFPWM handles high frequencies badly; +3.7 dB SNR, and the client's
///                      DFPWM decoder low-pass removes most content above that anyway
///  * aresample soxr:   high-quality resampling to exactly 48 kHz, downmix to mono, 8 bit
///  * no dither:        dither noise is re-encoded by DFPWM as audible hiss in quiet parts;
///                      without it digital silence stays silent
pub const DEFAULT_FILTER: &str = "highpass=f=25,loudnorm=I=-14:TP=-1.5:LRA=11,lowpass=f=12000:poles=2,\
aresample=48000:resampler=soxr:precision=28:ochl=mono:osf=u8:dither_method=none";

/// Fallback without libsoxr: swresample with a long filter (nearly the same quality).
pub const FALLBACK_FILTER: &str = "highpass=f=25,loudnorm=I=-14:TP=-1.5:LRA=11,lowpass=f=12000:poles=2,\
aresample=48000:filter_size=64:phase_shift=10:cutoff=0.97:ochl=mono:osf=u8:dither_method=none";

/// Picks the filter chain matching the available ffmpeg build.
pub fn detect_filter(ffmpeg: &str) -> &'static str {
    let conf = std::process::Command::new(ffmpeg).args(["-hide_banner", "-buildconf"]).output();
    match conf {
        Ok(o) if String::from_utf8_lossy(&o.stdout).contains("libsoxr") => DEFAULT_FILTER,
        Ok(_) => FALLBACK_FILTER,
        Err(e) => {
            fail!("server", "cannot run ffmpeg ({ffmpeg}): {e}");
            DEFAULT_FILTER
        }
    }
}

/// Input for ffmpeg: a cached file or the stream URL (+ HTTP headers).
pub struct Source {
    pub input: String,
    pub headers: Vec<(String, String)>,
    pub duration: Option<f64>,
    pub cached: bool,
}

/// Cached file if available, else the URL from yt-dlp (and the file is cached in the background).
pub async fn open_source(state: &Arc<AppState>, id: &str, kind: Kind, fresh: bool) -> Result<Source> {
    if let Some(cache) = &state.cache {
        if let Some((p, duration, title)) = cache.get(kind, id) {
            if let Some(t) = title {
                state.yt.remember_title(id, &t);
            }
            if !fresh {
                return Ok(Source { input: p.to_string_lossy().into_owned(), headers: vec![], duration, cached: true });
            }
            cache.remove(kind, id); // a cached file failed: drop it
        }
    }
    let si = state.yt.stream_info(id, fresh, kind == Kind::Video).await?;
    if let Some(cache) = &state.cache {
        cache.spawn_download(kind, id, si.clone());
    }
    Ok(Source { input: si.url, headers: si.headers, duration: si.duration, cached: false })
}

/// Common ffmpeg input arguments (network options only for URLs).
pub fn input_args(cmd: &mut Command, src: &Source, start: f64) {
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    if !src.cached {
        cmd.args(["-reconnect", "1", "-reconnect_streamed", "1", "-reconnect_delay_max", "5"]);
        if !src.headers.is_empty() {
            let h: String = src.headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
            cmd.arg("-headers").arg(h);
        }
    }
    if start > 0.0 {
        cmd.arg("-ss").arg(format!("{start:.3}"));
    }
    cmd.arg("-i").arg(&src.input);
}

fn spawn_ffmpeg(state: &AppState, src: &Source, start: f64, stereo: bool, keep: Option<&str>) -> Result<Child> {
    let mut cmd = Command::new(&state.cfg.ffmpeg);
    input_args(&mut cmd, src, start);
    let mut af = String::new();
    if let Some(k) = keep {
        af.push_str(&format!("aselect='{k}',asetpts=N/SR/TB,"));
    }
    if stereo {
        af.push_str(&state.cfg.audio_filter.replace("ochl=mono", "ochl=stereo"));
    } else {
        af.push_str(&state.cfg.audio_filter);
    }
    cmd.args(["-vn", "-af", &af]);
    cmd.args(["-ac", if stereo { "2" } else { "1" }, "-ar", &RATE.to_string(), "-c:a", "pcm_u8", "-f", "u8", "pipe:1"]);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    Ok(cmd.spawn()?)
}

pub async fn send_json(ws: &mut WebSocket, v: serde_json::Value) -> bool {
    ws.send(Message::Text(v.to_string().into())).await.is_ok()
}

/// Waits briefly whether ffmpeg fails right away (HTTP 403, broken file). Err = stderr.
pub async fn early_fail(c: &mut Child, cached: bool) -> Option<String> {
    tokio::time::sleep(Duration::from_millis(if cached { 40 } else { 150 })).await;
    if let Ok(Some(_)) = c.try_wait() {
        let mut err = String::new();
        if let Some(mut e) = c.stderr.take() {
            let _ = e.read_to_string(&mut err).await;
        }
        return Some(format!("ffmpeg: {}", err.lines().last().unwrap_or("").trim()));
    }
    None
}

/// What a stream producer hands to the pull loop.
pub enum Out {
    Block(Vec<u8>),
    /// text message, sent right before the next block
    Text(String),
}

/// Pull protocol: every "n" from the client is answered with the next block (text messages
/// queued before it go first); when the producer is done the client gets {"type":"eof"}.
/// {"next":"<id>"} from the client updates `next` (crossfade target).
pub async fn serve_pull(ws: &mut WebSocket, rx: &mut mpsc::Receiver<Out>, next: Option<&watch::Sender<Option<String>>>) {
    while let Some(msg) = ws.recv().await {
        match msg {
            Ok(Message::Text(t)) if t.as_str() == "n" => loop {
                match rx.recv().await {
                    Some(Out::Text(s)) => {
                        if ws.send(Message::Text(s.into())).await.is_err() {
                            return;
                        }
                    }
                    Some(Out::Block(b)) => {
                        if ws.send(Message::Binary(b.into())).await.is_err() {
                            return;
                        }
                        break;
                    }
                    None => {
                        let _ = send_json(ws, json!({"type": "eof"})).await;
                        return;
                    }
                }
            },
            Ok(Message::Text(t)) => {
                if let (Some(tx), Ok(v)) = (next, serde_json::from_str::<serde_json::Value>(t.as_str())) {
                    if let Some(n) = v.get("next").and_then(|n| n.as_str()) {
                        let id = Some(n.to_string()).filter(|x| crate::ytdlp::valid_id(x));
                        let _ = tx.send(id);
                    }
                }
            }
            Ok(Message::Close(_)) | Err(_) => break,
            _ => {}
        }
    }
}

pub struct StreamParams {
    pub id: String,
    pub start: f64,
    pub chunk: usize,
    /// 1 = mono, 2 = left + right, 3 = left + right + mono
    pub ch: usize,
    pub sb: Vec<&'static str>,
    /// crossfade length in seconds (0 = off) and the first next track
    pub xfade: f64,
    pub next: Option<String>,
}

/// Seconds of output audio for a track played from `start` with `skips` cut out.
fn out_secs(duration: Option<f64>, start: f64, skips: &[(f64, f64)]) -> Option<f64> {
    let d = duration?;
    let cut: f64 = skips.iter().map(|(a, b)| (b.min(d) - a.max(start)).max(0.0)).sum();
    Some((d - start - cut).max(0.0))
}

/// A next track, ready to be mixed in: its ffmpeg waits on the full pipe until it is read.
struct Prep {
    id: String,
    child: Child,
    duration: Option<f64>,
    skips: Vec<(f64, f64)>,
}

async fn prepare(state: Arc<AppState>, id: String, sb: Vec<&'static str>, stereo: bool) -> Option<Prep> {
    let (src, segs) = tokio::join!(open_source(&state, &id, Kind::Audio, false), state.sb.segments(&id, &sb, None));
    let src = src.ok()?;
    let mut skips = segs;
    if let Some(d) = src.duration {
        skips.retain(|(a, _)| *a < d - 1.0);
    }
    let keep = crate::sponsorblock::keep_expr(&skips, 0.0);
    let child = spawn_ffmpeg(&state, &src, 0.0, stereo, keep.as_deref()).ok()?;
    Some(Prep { id, child, duration: src.duration, skips })
}

/// Reads until `buf` is full or the stream ends; returns the bytes read.
async fn read_full(r: &mut tokio::process::ChildStdout, buf: &mut [u8]) -> usize {
    let mut filled = 0;
    while filled < buf.len() {
        match r.read(&mut buf[filled..]).await {
            Ok(0) | Err(_) => break,
            Ok(n) => filled += n,
        }
    }
    filled
}

/// Equal-power crossfade of interleaved u8 PCM (`frame` bytes per sample frame). `b` may be
/// shorter than `a`: the rest of `a` keeps fading out.
fn mix(a: &[u8], b: &[u8], frame: usize) -> Vec<u8> {
    let frames = a.len() / frame;
    let mut out = Vec::with_capacity(a.len());
    for f in 0..frames {
        let w = (f as f32 + 0.5) / frames as f32 * std::f32::consts::FRAC_PI_2;
        let (wa, wb) = (w.cos(), w.sin());
        for c in 0..frame {
            let i = f * frame + c;
            let sa = a[i] as f32 - 128.0;
            let sb = b.get(i).map_or(0.0, |v| *v as f32 - 128.0);
            out.push((sa * wa + sb * wb + 128.0).round().clamp(0.0, 255.0) as u8);
        }
    }
    out
}

struct Reader {
    state: Arc<AppState>,
    tx: mpsc::Sender<Out>,
    block: usize,
    frame: usize,
    ch: usize,
    stereo: bool,
    fade_bytes: usize,
    sb: Vec<&'static str>,
}

impl Reader {
    /// Sends PCM in blocks of the requested size (planes for stereo). false = client gone.
    async fn send(&self, data: &[u8]) -> bool {
        for part in data.chunks(self.block) {
            let part = &part[..part.len() - part.len() % self.frame];
            if part.is_empty() {
                continue;
            }
            let b = if self.stereo { planes(part, self.ch) } else { part.to_vec() };
            if self.tx.send(Out::Block(b)).await.is_err() {
                return false;
            }
        }
        true
    }

    async fn run(self, mut child: Child, mut id: String, mut total: Option<f64>, mut next: watch::Receiver<Option<String>>) {
        let rate = (RATE as usize * self.frame) as f64;
        let mut consumed = 0usize;
        // after a crossfade the old target is used up until the client names the next one
        let mut used = false;
        let wanted = |next: &mut watch::Receiver<Option<String>>, used: &mut bool| -> Option<String> {
            if *used && !next.has_changed().unwrap_or(false) {
                return None;
            }
            *used = false;
            next.borrow_and_update().clone()
        };
        loop {
            let Some(mut stdout) = child.stdout.take() else { return };
            let mut tail: Vec<u8> = Vec::new();
            let mut prep: Option<(String, tokio::task::JoinHandle<Option<Prep>>)> = None;
            let mut buf = vec![0u8; self.block];
            loop {
                let n = read_full(&mut stdout, &mut buf).await;
                if n == 0 {
                    break;
                }
                consumed += n;
                if self.fade_bytes == 0 {
                    if !self.send(&buf[..n]).await {
                        return;
                    }
                    continue;
                }
                // hold back the last `fade` seconds for the crossfade
                tail.extend_from_slice(&buf[..n]);
                if tail.len() > self.fade_bytes {
                    let mut excess = tail.len() - self.fade_bytes;
                    excess -= excess % self.frame;
                    let out: Vec<u8> = tail.drain(..excess).collect();
                    if !self.send(&out).await {
                        return;
                    }
                }
                // prepare the next track about 30 s before the end
                if let Some(t) = total {
                    if t - consumed as f64 / rate < 30.0 {
                        let want = wanted(&mut next, &mut used);
                        if prep.as_ref().map(|p| &p.0) != want.as_ref() {
                            prep = want.map(|w| {
                                let h = tokio::spawn(prepare(self.state.clone(), w.clone(), self.sb.clone(), self.stereo));
                                (w, h)
                            });
                        }
                    }
                }
            }
            if self.fade_bytes == 0 {
                return;
            }
            // end of this track: mix the held-back end with the next one
            let want = wanted(&mut next, &mut used);
            if want.is_some() && prep.as_ref().map(|p| &p.0) != want.as_ref() {
                let w = want.clone().unwrap();
                prep = Some((w.clone(), tokio::spawn(prepare(self.state.clone(), w, self.sb.clone(), self.stereo))));
            }
            let ready = match prep {
                Some((_, h)) if want.is_some() => {
                    // a cached / prepared track is there at once; never let the speaker run dry
                    tokio::time::timeout(Duration::from_millis(600), h).await.ok().and_then(|r| r.ok()).flatten()
                }
                _ => None,
            };
            let Some(mut p) = ready else {
                // no next track: fade out
                let silence = vec![128u8; tail.len()];
                let out = mix(&tail, &silence, self.frame);
                let _ = self.send(&out).await;
                return;
            };
            let Some(mut bout) = p.child.stdout.take() else { return };
            let mut head = vec![0u8; tail.len()];
            let got = tokio::time::timeout(Duration::from_secs(3), read_full(&mut bout, &mut head)).await.unwrap_or(0);
            head.truncate(got - got % self.frame);
            if head.is_empty() {
                let silence = vec![128u8; tail.len()];
                let _ = self.send(&mix(&tail, &silence, self.frame)).await;
                return;
            }
            let skips: Vec<[f64; 2]> = p.skips.iter().map(|(a, b)| [*a, *b]).collect();
            let marker = json!({"type": "next", "id": p.id, "duration": p.duration, "skips": skips});
            if self.tx.send(Out::Text(marker.to_string())).await.is_err() {
                return;
            }
            info!(
                "audio",
                "↘ crossfade {} -> {} ({:.0} s)",
                self.state.yt.title(&id),
                self.state.yt.title(&p.id),
                tail.len() as f64 / rate
            );
            if !self.send(&mix(&tail, &head, self.frame)).await {
                return;
            }
            // continue with the next track in the same stream
            p.child.stdout = Some(bout);
            child = p.child;
            id = p.id;
            total = out_secs(p.duration, 0.0, &p.skips);
            consumed = head.len();
            used = true;
        }
    }
}

/// Splits interleaved stereo into planes: [L..][R..] (+ [M..] for ch = 3).
fn planes(inter: &[u8], ch: usize) -> Vec<u8> {
    let n = inter.len() / 2;
    let mut out = vec![0u8; n * ch];
    for i in 0..n {
        let (l, r) = (inter[2 * i], inter[2 * i + 1]);
        out[i] = l;
        out[n + i] = r;
        if ch == 3 {
            out[2 * n + i] = (l as u16 + r as u16).div_ceil(2) as u8;
        }
    }
    out
}

pub async fn handle(mut ws: WebSocket, state: Arc<AppState>, p: StreamParams) {
    let _active = ActiveGuard::new(&state.active);
    let id = p.id.clone();
    let stereo = p.ch >= 2;
    // Two attempts: the second one drops a cached file / resolves the stream URL again (expired/403).
    let mut child = None;
    let mut duration = None;
    let mut skips = Vec::new();
    let mut last_err = String::new();
    let mut cached = false;
    for attempt in 0..2 {
        let (src, segs) = tokio::join!(
            open_source(&state, &id, Kind::Audio, attempt > 0),
            state.sb.segments(&id, &p.sb, None)
        );
        let src = match src {
            Ok(s) => s,
            Err(e) => {
                last_err = e.to_string();
                continue;
            }
        };
        duration = src.duration;
        skips = segs;
        if let Some(d) = duration {
            skips.retain(|(a, _)| *a < d - 1.0);
        }
        let keep = crate::sponsorblock::keep_expr(&skips, p.start);
        match spawn_ffmpeg(&state, &src, p.start, stereo, keep.as_deref()) {
            Ok(mut c) => {
                if let Some(err) = early_fail(&mut c, src.cached).await {
                    last_err = err;
                    state.yt.forget(&id);
                    continue;
                }
                cached = src.cached;
                child = Some(c);
                break;
            }
            Err(e) => {
                last_err = format!("failed to start ffmpeg: {e}");
                break;
            }
        }
    }
    let Some(child) = child else {
        fail!("audio", "{} cannot be played: {last_err}", state.yt.title(&id));
        let _ = send_json(&mut ws, json!({"type": "error", "msg": last_err})).await;
        return;
    };

    let title = state.yt.title(&id);
    let started = std::time::Instant::now();
    info!(
        "audio",
        "▶ {title} from {}{}{}{}",
        crate::log::dur(p.start),
        if stereo { " · stereo" } else { " · mono" },
        if cached { " · from cache" } else { "" },
        if skips.is_empty() { String::new() } else { format!(" · skipping {} SponsorBlock part(s)", skips.len()) }
    );
    let skips_json: Vec<[f64; 2]> = skips.iter().filter(|(_, b)| *b > p.start).map(|(a, b)| [*a, *b]).collect();
    let xfade = p.xfade.clamp(0.0, 12.0);
    let meta = json!({"type": "meta", "rate": RATE, "chunk": p.chunk, "ch": p.ch, "start": p.start,
                      "duration": duration, "skips": skips_json, "xfade": xfade});
    if !send_json(&mut ws, meta).await {
        return;
    }

    // Reader task: buffers a few blocks ahead so "n" can be answered immediately.
    let (tx, mut rx) = mpsc::channel::<Out>(6);
    let (next_tx, next_rx) = watch::channel(p.next.clone());
    let frame = if stereo { 2 } else { 1 };
    let reader = Reader {
        state: state.clone(),
        tx,
        block: p.chunk * frame,
        frame,
        ch: p.ch,
        stereo,
        fade_bytes: (xfade * RATE as f64) as usize * frame,
        sb: p.sb.clone(),
    };
    let total = out_secs(duration, p.start, &skips);
    let reader = tokio::spawn(reader.run(child, id.clone(), total, next_rx));

    serve_pull(&mut ws, &mut rx, Some(&next_tx)).await;
    reader.abort();
    info!("audio", "■ {title} stopped after {}", crate::log::dur(started.elapsed().as_secs_f64()));
}

#[cfg(test)]
mod tests {
    #[test]
    fn planes() {
        let inter = [10u8, 20, 30, 40, 0, 255];
        assert_eq!(super::planes(&inter, 2), vec![10, 30, 0, 20, 40, 255]);
        assert_eq!(super::planes(&inter, 3), vec![10, 30, 0, 20, 40, 255, 15, 35, 128]);
    }
}
