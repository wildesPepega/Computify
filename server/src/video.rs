//! Video streaming for monitors: yt-dlp (360p video-only) -> ffmpeg (fps + scale to sub-pixels)
//! -> VideoRenderer (16-colour palette + teletext cells) -> WebSocket (pull protocol).
//!
//! Protocol (WebSocket /api/video?id=..&start=..&w=..&h=..&fps=10&fixed=..&bg=f&dither=0.5&sb=..):
//!   Server -> Text   {"type":"meta","fps":10,"w":..,"h":..,"start":s,"skips":[[a,b]..]}
//!   Client -> Text   "n"                       (request next frame)
//!   Server -> Binary frame: 48 bytes palette (16 x RGB), then per row
//!                    w bytes text (128..159), w bytes fg hex, w bytes bg hex
//!   Server -> Text   {"type":"eof"} | {"type":"error","msg":".."}
//! Frame k belongs to played time k / fps after `start`, with the SponsorBlock `skips` cut out
//! exactly like in the audio stream; the client maps both to the same clock.

use axum::extract::ws::{Message, WebSocket};
use serde_json::json;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

use crate::audio::{early_fail, input_args, open_source, send_json, Source};
use crate::cache::Kind;
use crate::self_update::ActiveGuard;
use tokio::sync::mpsc;

use crate::ccimage::VideoRenderer;
use crate::AppState;

/// CC:Tweaked's default websocket message limit is 128 KiB
pub const MAX_FRAME_BYTES: usize = 128 * 1024 - 256;

pub struct VideoParams {
    pub id: String,
    pub start: f64,
    pub w: usize,
    pub h: usize,
    pub fps: u32,
    pub fixed: [Option<u32>; 16],
    pub bg: u32,
    pub dither: f32,
    pub sb: Vec<&'static str>,
}

fn spawn_ffmpeg(state: &AppState, src: &Source, p: &VideoParams, keep: Option<&str>) -> std::io::Result<Child> {
    let (pw, ph) = (p.w * 2, p.h * 3);
    let mut cmd = Command::new(&state.cfg.ffmpeg);
    input_args(&mut cmd, src, p.start);
    // constant frame rate first, then cut the skip segments (same timeline as the audio)
    let cut = keep.map(|k| format!("select='{k}',setpts=N/{}/TB,", p.fps)).unwrap_or_default();
    // keep aspect ratio, letterbox with the UI background colour
    let vf = format!(
        "fps={fps},{cut}scale={pw}:{ph}:force_original_aspect_ratio=decrease:flags=lanczos,\
         pad={pw}:{ph}:(ow-iw)/2:(oh-ih)/2:color=0x{bg:06x},format=rgb24",
        fps = p.fps,
        bg = p.bg
    );
    cmd.args(["-an", "-sn", "-threads", "2", "-vf", &vf, "-f", "rawvideo", "pipe:1"]);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    cmd.spawn()
}

pub async fn handle(mut ws: WebSocket, state: Arc<AppState>, p: VideoParams) {
    let _active = ActiveGuard::new(&state.active);
    let id = p.id.clone();
    let mut child = None;
    let mut last_err = String::new();
    let mut skips = Vec::new();
    for attempt in 0..2 {
        let (src, segs) = tokio::join!(
            open_source(&state, &id, Kind::Video, attempt > 0),
            state.sb.segments(&id, &p.sb, None)
        );
        let src = match src {
            Ok(s) => s,
            Err(e) => {
                last_err = e.to_string();
                continue;
            }
        };
        skips = segs;
        let keep = crate::sponsorblock::keep_expr(&skips, p.start);
        match spawn_ffmpeg(&state, &src, &p, keep.as_deref()) {
            Ok(mut c) => {
                if let Some(err) = early_fail(&mut c, src.cached).await {
                    last_err = err;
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
        eprintln!("[video {id}] error: {last_err}");
        let _ = send_json(&mut ws, json!({"type": "error", "msg": last_err})).await;
        return;
    };

    eprintln!("[video {id}] start at {:.1}s, {}x{} cells, {} fps", p.start, p.w, p.h, p.fps);
    let skips_json: Vec<[f64; 2]> = skips.iter().filter(|(_, b)| *b > p.start).map(|(a, b)| [*a, *b]).collect();
    let meta = json!({"type": "meta", "fps": p.fps, "w": p.w, "h": p.h, "start": p.start, "skips": skips_json});
    if !send_json(&mut ws, meta).await {
        return;
    }

    // Reader task: reads raw frames, renders them on the blocking pool, buffers a few ahead.
    let mut stdout = child.stdout.take().expect("stdout piped");
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(4);
    let mut renderer = VideoRenderer::new(p.w, p.h, p.fixed, p.dither);
    let reader = tokio::spawn(async move {
        let size = renderer.frame_bytes();
        loop {
            let mut raw = vec![0u8; size];
            if stdout.read_exact(&mut raw).await.is_err() {
                return; // eof or error -> channel closes
            }
            let res = tokio::task::spawn_blocking(move || {
                let out = renderer.render(&raw);
                (renderer, out)
            })
            .await;
            let Ok((r, frame)) = res else { return };
            renderer = r;
            if tx.send(frame).await.is_err() {
                return;
            }
        }
    });

    while let Some(msg) = ws.recv().await {
        match msg {
            Ok(Message::Text(t)) if t.as_str() == "n" => match rx.recv().await {
                Some(frame) => {
                    if ws.send(Message::Binary(frame.into())).await.is_err() {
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
    eprintln!("[video {id}] finished");
}
