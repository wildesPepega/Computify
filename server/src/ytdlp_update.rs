//! Keeps a yt-dlp "onedir" build (yt-dlp_linux.zip) installed and up to date.
//!
//! Why not the single-file yt-dlp_linux binary: it is a PyInstaller onefile build that
//! unpacks ~100 MB into $TMPDIR on *every* call. In Pterodactyl containers /tmp is a small
//! tmpfs, so parallel calls (audio + video) fail with "[PYI-..:ERROR] Failed to extract entry".
//! The onedir build runs directly from disk and starts faster. It cannot update itself
//! (`yt-dlp -U`), so the server does that: download, extract next to it, swap atomically.

use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub fn exe_name() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "yt-dlp_linux_aarch64"
    } else {
        "yt-dlp_linux"
    }
}

pub fn exe_path(dir: &Path) -> PathBuf {
    dir.join(exe_name())
}

/// Latest release tag of a GitHub repo ("owner/name"), read from the redirect of
/// /releases/latest (no API rate limit).
pub async fn github_latest_tag(repo: &str) -> Result<String> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .user_agent("ccyt-server")
        .build()?;
    let resp = client.head(format!("https://github.com/{repo}/releases/latest")).send().await?;
    let loc = resp
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| anyhow!("no redirect from /releases/latest"))?;
    let tag = loc.rsplit('/').next().unwrap_or("").to_string();
    if tag.is_empty() || !tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
        bail!("unexpected release redirect: {loc}");
    }
    Ok(tag)
}

/// Installs or updates yt-dlp in `dir`. Returns the installed tag if something changed.
pub async fn ensure(dir: &Path) -> Result<Option<String>> {
    let current = std::fs::read_to_string(dir.join(".version")).unwrap_or_default();
    let latest = github_latest_tag("yt-dlp/yt-dlp").await.context("checking the latest yt-dlp release")?;
    if current.trim() == latest && exe_path(dir).exists() {
        return Ok(None);
    }

    let url = format!("https://github.com/yt-dlp/yt-dlp/releases/download/{latest}/{}.zip", exe_name());
    eprintln!("[yt-dlp] downloading {latest} ...");
    let client = reqwest::Client::builder().timeout(Duration::from_secs(600)).user_agent("ccyt-server").build()?;
    let resp = client.get(&url).send().await?.error_for_status()?;
    let bytes = resp.bytes().await?;

    let dir = dir.to_path_buf();
    let tag = latest.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let new = dir.with_extension("new");
        let old = dir.with_extension("old");
        let _ = std::fs::remove_dir_all(&new);
        let _ = std::fs::remove_dir_all(&old);
        std::fs::create_dir_all(&new)?;
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).context("invalid yt-dlp zip")?;
        zip.extract(&new).context("extracting yt-dlp")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(new.join(exe_name()), std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::write(new.join(".version"), &tag)?;
        if dir.exists() {
            std::fs::rename(&dir, &old)?;
        }
        std::fs::rename(&new, &dir)?;
        let _ = std::fs::remove_dir_all(&old);
        Ok(())
    })
    .await??;
    eprintln!("[yt-dlp] installed {latest}");
    Ok(Some(latest))
}

/// Checks for a new yt-dlp every 12 hours.
pub fn spawn_auto_update(dir: PathBuf) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(12 * 3600)).await;
            if let Err(e) = ensure(&dir).await {
                eprintln!("[yt-dlp] update failed: {e:#}");
            }
        }
    });
}
