//! Server auto-update from the GitHub releases of this project.
//!
//! On start (before the port is bound) and every 6 hours: if a newer release exists, the
//! binary for this architecture is downloaded, checked against its .sha256 file, swapped in
//! atomically and the process re-executes itself (same PID, so Pterodactyl keeps it running).
//! A periodic update waits until no audio/video stream is active.

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::ytdlp_update::github_latest_tag;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Path of the binary, taken before any swap: afterwards Linux reports "<path> (deleted)".
static EXE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

fn exe_path() -> Result<PathBuf> {
    if let Some(p) = EXE.get() {
        return Ok(p.clone());
    }
    let p = std::env::current_exe().context("current_exe")?;
    Ok(EXE.get_or_init(|| p).clone())
}

fn asset() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "ccyt-server-aarch64-linux"
    } else {
        "ccyt-server-x86_64-linux"
    }
}

fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let mut it = s.trim_start_matches('v').split('.').map(|p| p.parse::<u64>().ok());
    Some((it.next()??, it.next()??, it.next()??))
}

/// Returns the new tag if a newer release was installed (the caller must re-exec).
async fn install_newer(repo: &str) -> Result<Option<String>> {
    let tag = github_latest_tag(repo).await?;
    let (Some(latest), Some(current)) = (parse_version(&tag), parse_version(VERSION)) else {
        bail!("cannot compare versions ({tag} / {VERSION})");
    };
    if latest <= current {
        return Ok(None);
    }
    info!("update", "installing ccyt-server {tag} (running {VERSION}) ...");
    let base = format!("https://github.com/{repo}/releases/download/{tag}/{}", asset());
    let client = reqwest::Client::builder().timeout(Duration::from_secs(300)).user_agent("ccyt-server").build()?;
    let sum = client.get(format!("{base}.sha256")).send().await?.error_for_status()?.text().await?;
    let want = sum.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    let bin = client.get(&base).send().await?.error_for_status()?.bytes().await?;
    let got: String = Sha256::digest(&bin).iter().map(|b| format!("{b:02x}")).collect();
    if want.len() != 64 || got != want {
        bail!("checksum mismatch");
    }
    let exe = exe_path()?;
    let new = exe.with_extension("new");
    std::fs::write(&new, &bin)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&new, &exe).context("replacing the binary")?;
    Ok(Some(tag))
}

/// Replaces the running process with the (new) binary.
fn reexec() -> ! {
    let exe = exe_path().unwrap_or_else(|_| PathBuf::from("./ccyt-server"));
    info!("update", "restarting with the new version");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = std::process::Command::new(&exe).args(std::env::args_os().skip(1)).exec();
        fail!("update", "restart failed: {err}");
    }
    std::process::exit(0); // the panel restarts or the user starts it again
}

/// Called once before the server starts.
pub async fn on_start(repo: &str) {
    let _ = exe_path();
    match install_newer(repo).await {
        Ok(Some(_)) => reexec(),
        Ok(None) => good!("update", "ccyt-server {VERSION} is up to date"),
        Err(e) => warn!("update", "update check failed: {e:#}"),
    }
}

/// Periodic check; restarts only while no stream is active.
pub fn spawn_periodic(repo: String, active: Arc<AtomicUsize>) {
    let _ = exe_path();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
            match install_newer(&repo).await {
                Ok(Some(tag)) => {
                    good!("update", "{tag} installed, restarting as soon as nothing is playing");
                    while active.load(Ordering::SeqCst) > 0 {
                        tokio::time::sleep(Duration::from_secs(15)).await;
                    }
                    reexec();
                }
                Ok(None) => {}
                Err(e) => warn!("update", "update check failed: {e:#}"),
            }
        }
    });
}

/// Counts active streams while alive (see AppState::active).
pub struct ActiveGuard(Arc<AtomicUsize>);

impl ActiveGuard {
    pub fn new(c: &Arc<AtomicUsize>) -> Self {
        c.fetch_add(1, Ordering::SeqCst);
        Self(c.clone())
    }
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
