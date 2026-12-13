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

use anyhow::Result;
use axum::extract::ws::{Message, WebSocket};
use std::time::Duration;
use serde_json::json;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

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

/// Pull protocol: every "n" from the client is answered with the next block;
/// when the producer is done the client gets {"type":"eof"}.
pub async fn serve_pull(ws: &mut WebSocket, rx: &mut mpsc::Receiver<Vec<u8>>) {
    while let Some(msg) = ws.recv().await {
        match msg {
            Ok(Message::Text(t)) if t.as_str() == "n" => match rx.recv().await {
                Some(block) => {
                    if ws.send(Message::Binary(block.into())).await.is_err() {
                        break;
                    }
                }
                None => {
                    let _ = send_json(ws, json!({"type": "eof"})).await;
                    break;
                }
            },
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
    let Some(mut child) = child else {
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
    let meta = json!({"type": "meta", "rate": RATE, "chunk": p.chunk, "ch": p.ch, "start": p.start,
                      "duration": duration, "skips": skips_json});
    if !send_json(&mut ws, meta).await {
        return;
    }

    // Reader task: buffers a few blocks ahead so "n" can be answered immediately.
    let mut stdout = child.stdout.take().expect("stdout piped");
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(6);
    let (chunk, ch) = (p.chunk, p.ch);
    let frame = if stereo { 2 } else { 1 };
    let reader = tokio::spawn(async move {
        loop {
            let want = chunk * frame;
            let mut buf = vec![0u8; want];
            let mut filled = 0;
            while filled < want {
                match stdout.read(&mut buf[filled..]).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => filled += n,
                }
            }
            let last = filled < want;
            buf.truncate(filled - filled % frame);
            let block = if stereo { planes(&buf, ch) } else { buf };
            if !block.is_empty() && tx.send(block).await.is_err() {
                return;
            }
            if last {
                return; // channel closes -> eof
            }
        }
    });

    serve_pull(&mut ws, &mut rx).await;
    reader.abort();
    let _ = child.kill().await;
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
