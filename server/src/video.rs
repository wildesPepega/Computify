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

use axum::extract::ws::WebSocket;
use serde_json::json;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

use crate::audio::{early_fail, input_args, open_source, send_json, serve_pull, Out, Source};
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
    // a known still picture: the computer shows the cover, no video stream
    let known = state.db.video_static(&id);
    if known == Some(true) {
        info!("video", "{} is a still picture, showing the cover", state.yt.title(&id));
        let _ = send_json(&mut ws, json!({"type": "static"})).await;
        return;
    }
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
        fail!("video", "{} cannot be shown: {last_err}", state.yt.title(&id));
        let _ = send_json(&mut ws, json!({"type": "error", "msg": last_err})).await;
        return;
    };

    info!("video", "▶ {} from {} · {}x{} characters · {} fps", state.yt.title(&id), crate::log::dur(p.start), p.w, p.h, p.fps);
    let skips_json: Vec<[f64; 2]> = skips.iter().filter(|(_, b)| *b > p.start).map(|(a, b)| [*a, *b]).collect();
    let meta = json!({"type": "meta", "fps": p.fps, "w": p.w, "h": p.h, "start": p.start, "skips": skips_json});
    if !send_json(&mut ws, meta).await {
        return;
    }

    // Reader task: reads raw frames, renders them on the blocking pool, buffers a few ahead.
    let mut stdout = child.stdout.take().expect("stdout piped");
    let (tx, mut rx) = mpsc::channel::<Out>(4);
    let mut renderer = VideoRenderer::new(p.w, p.h, p.fixed, p.dither);
    // not checked yet: find out in the first 10 s whether the video is one still picture
    let mut still = (known.is_none()).then(|| StillCheck::new(p.fps));
    let st = state.clone();
    let reader = tokio::spawn(async move {
        let size = renderer.frame_bytes();
        loop {
            let mut raw = vec![0u8; size];
            if stdout.read_exact(&mut raw).await.is_err() {
                return; // eof or error -> channel closes
            }
            if let Some(decided) = still.as_mut().and_then(|c| c.push(&raw)) {
                still = None;
                st.db.set_video_static(&id, decided);
                if decided {
                    info!("video", "{} is a still picture, showing the cover", st.yt.title(&id));
                    let _ = tx.send(Out::Text(json!({"type": "static"}).to_string())).await;
                    return;
                }
            }
            let res = tokio::task::spawn_blocking(move || {
                let out = renderer.render(&raw);
                (renderer, out)
            })
            .await;
            let Ok((r, frame)) = res else { return };
            renderer = r;
            if tx.send(Out::Block(frame)).await.is_err() {
                return;
            }
        }
    });

    serve_pull(&mut ws, &mut rx, None).await;
    reader.abort();
    let _ = child.kill().await;
}

/// Decides whether a video is one still picture: frames from 1 s to 10 s of stream time are
/// compared with the first frame at or after 1 s (the first second may fade in).
pub struct StillCheck {
    fps: u32,
    n: u64,
    reference: Option<Vec<u8>>,
    done: bool,
}

impl StillCheck {
    pub fn new(fps: u32) -> StillCheck {
        StillCheck { fps: fps.max(1), n: 0, reference: None, done: false }
    }

    /// Some(true): still; Some(false): moving; None: not decided yet (and after deciding).
    pub fn push(&mut self, raw_rgb: &[u8]) -> Option<bool> {
        if self.done {
            return None;
        }
        let n = self.n;
        self.n += 1;
        let fps = u64::from(self.fps);
        if n < fps {
            return None; // first second: may fade in
        }
        let Some(reference) = &self.reference else {
            self.reference = Some(raw_rgb.to_vec());
            return None;
        };
        let len = reference.len().min(raw_rgb.len()).max(1);
        let diff: u64 = reference.iter().zip(raw_rgb).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
        if diff as f64 / len as f64 > 0.015 * 255.0 {
            self.done = true;
            return Some(false);
        }
        if n >= 10 * fps {
            self.done = true;
            return Some(true);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(v: u8) -> Vec<u8> {
        vec![v; 30 * 20 * 3]
    }

    /// pushes frames until a decision; returns (frame index, decision)
    fn run(c: &mut StillCheck, frames: impl Iterator<Item = Vec<u8>>) -> Option<(usize, bool)> {
        for (i, f) in frames.enumerate() {
            if let Some(d) = c.push(&f) {
                return Some((i, d));
            }
        }
        None
    }

    #[test]
    fn still_frames_decide_still_at_ten_seconds() {
        let mut c = StillCheck::new(10);
        let got = run(&mut c, (0..120).map(|_| frame(100)));
        assert_eq!(got, Some((100, true)));
    }

    #[test]
    fn a_changed_frame_decides_moving() {
        let mut c = StillCheck::new(10);
        let got = run(&mut c, (0..120).map(|i| frame(if i == 50 { 160 } else { 100 })));
        assert_eq!(got, Some((50, false)));
    }

    #[test]
    fn the_first_second_is_ignored() {
        let mut c = StillCheck::new(10);
        // fade in from black during the first second
        let got = run(&mut c, (0..120).map(|i| frame(if i < 10 { (i * 10) as u8 } else { 100 })));
        assert_eq!(got, Some((100, true)));
    }

    #[test]
    fn small_noise_still_counts_as_still() {
        let mut c = StillCheck::new(10);
        let got = run(&mut c, (0..120).map(|i| frame(100 + (i % 3) as u8)));
        assert_eq!(got, Some((100, true)));
    }

    #[test]
    fn decides_only_once() {
        let mut c = StillCheck::new(10);
        let _ = run(&mut c, (0..101).map(|_| frame(100)));
        assert_eq!(c.push(&frame(200)), None);
    }
}
