//! Audio streaming: yt-dlp URL -> ffmpeg -> 48 kHz mono 8-bit PCM -> WebSocket (pull protocol).
//!
//! Why PCM instead of DFPWM: `speaker.playAudio` encodes to DFPWM internally.
//! If the server sent DFPWM, the audio would be lossy-encoded twice
//! (DFPWM -> Lua decoder with low-pass -> DFPWM). With PCM there is exactly one encode.
//!
//! Protocol (WebSocket /api/stream?id=..&start=..&chunk=..):
//!   Server -> Text   {"type":"meta","rate":48000,"chunk":N,"start":s,"duration":d}
//!   Client -> Text   "n"                       (request next block)
//!   Server -> Binary N Bytes u8-PCM             (sample = byte - 128)
//!   Server -> Text   {"type":"eof"} | {"type":"error","msg":".."}

use anyhow::Result;
use axum::extract::ws::{Message, WebSocket};
use serde_json::json;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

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
            eprintln!("WARNING: cannot run ffmpeg ({ffmpeg}): {e}");
            DEFAULT_FILTER
        }
    }
}

fn spawn_ffmpeg(state: &AppState, url: &str, headers: &[(String, String)], start: f64) -> Result<Child> {
    let mut cmd = Command::new(&state.cfg.ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    cmd.args(["-reconnect", "1", "-reconnect_streamed", "1", "-reconnect_delay_max", "5"]);
    if !headers.is_empty() {
        let h: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
        cmd.arg("-headers").arg(h);
    }
    if start > 0.0 {
        cmd.arg("-ss").arg(format!("{start:.3}"));
    }
    cmd.arg("-i").arg(url);
    cmd.args(["-vn", "-af", &state.cfg.audio_filter]);
    cmd.args(["-ac", "1", "-ar", &RATE.to_string(), "-c:a", "pcm_u8", "-f", "u8", "pipe:1"]);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    Ok(cmd.spawn()?)
}

async fn send_json(ws: &mut WebSocket, v: serde_json::Value) -> bool {
    ws.send(Message::Text(v.to_string().into())).await.is_ok()
}

pub async fn handle(mut ws: WebSocket, state: Arc<AppState>, id: String, start: f64, chunk: usize) {
    // Two attempts: the second one resolves the stream URL again (expired/403).
    let mut child = None;
    let mut duration = None;
    let mut last_err = String::new();
    for attempt in 0..2 {
        let si = match state.yt.stream_info(&id, attempt > 0, false).await {
            Ok(si) => si,
            Err(e) => {
                last_err = e.to_string();
                continue;
            }
        };
        duration = si.duration;
        match spawn_ffmpeg(&state, &si.url, &si.headers, start) {
            Ok(mut c) => {
                // briefly check whether ffmpeg fails immediately (e.g. HTTP 403)
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                if let Ok(Some(_)) = c.try_wait() {
                    let mut err = String::new();
                    if let Some(mut e) = c.stderr.take() {
                        let _ = e.read_to_string(&mut err).await;
                    }
                    last_err = format!("ffmpeg: {}", err.lines().last().unwrap_or("").trim());
                    state.yt.forget(&id);
                    continue;
                }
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
        eprintln!("[stream {id}] error: {last_err}");
        let _ = send_json(&mut ws, json!({"type": "error", "msg": last_err})).await;
        return;
    };

    eprintln!("[stream {id}] start at {start:.1}s");
    let meta = json!({"type": "meta", "rate": RATE, "chunk": chunk, "start": start, "duration": duration});
    if !send_json(&mut ws, meta).await {
        return;
    }

    // Reader task: buffers a few blocks ahead so "n" can be answered immediately.
    let mut stdout = child.stdout.take().expect("stdout piped");
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(6);
    let reader = tokio::spawn(async move {
        loop {
            let mut buf = vec![0u8; chunk];
            let mut filled = 0;
            while filled < chunk {
                match stdout.read(&mut buf[filled..]).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => filled += n,
                }
            }
            buf.truncate(filled);
            let last = filled < chunk;
            if !buf.is_empty() && tx.send(buf).await.is_err() {
                return;
            }
            if last {
                return; // channel closes -> eof
            }
        }
    });

    while let Some(msg) = ws.recv().await {
        match msg {
            Ok(Message::Text(t)) if t.as_str() == "n" => match rx.recv().await {
                Some(block) => {
                    if ws.send(Message::Binary(block.into())).await.is_err() {
                        break;
                    }
                }
                None => {
                    let _ = send_json(&mut ws, json!({"type": "eof"})).await;
                    break;
                }
            },
            Ok(Message::Close(_)) | Err(_) => break,
            _ => {}
        }
    }
    reader.abort();
    let _ = child.kill().await;
    eprintln!("[stream {id}] finished");
}
