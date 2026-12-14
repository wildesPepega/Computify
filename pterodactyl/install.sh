#!/bin/bash
# Install script for the Pterodactyl egg "CC:Tweaked YouTube API (ccyt-server)".
# Runs in the installer container (debian:bookworm-slim); server files live in /mnt/server.
#
# Default: download the prebuilt static binary from the GitHub release.
# BUILD_FROM_SOURCE=1: build with cargo instead (needs ~1.5 GB RAM and ~1 GB disk temporarily).
#
# Note: Wings mounts /tmp of the installer as a small tmpfs (100 MB by default),
# so every temporary file goes to /mnt/server/.install-tmp instead.
set -euo pipefail

apt-get update -qq
apt-get install -y -qq --no-install-recommends curl ca-certificates xz-utils git >/dev/null

mkdir -p /mnt/server/bin
WORK=/mnt/server/.install-tmp
rm -rf "$WORK" && mkdir -p "$WORK"
export TMPDIR="$WORK"
trap 'rm -rf "$WORK"' EXIT
cd /mnt/server

# curl with retries; aborts a stalled transfer (< 50 KB/s for 60 s) instead of hanging forever
dl() {
  curl -fSL --retry 3 --retry-delay 3 --connect-timeout 20 \
       --speed-limit 51200 --speed-time 60 -s -o "$1" "$2"
}

ARCH=$(uname -m)
case "$ARCH" in
  x86_64)  ASSET=ccyt-server-x86_64-linux;   FFMPEG_ARCH=amd64; BTBN=linux64 ;;
  aarch64) ASSET=ccyt-server-aarch64-linux;  FFMPEG_ARCH=arm64; BTBN=linuxarm64 ;;
  *) echo "Unsupported architecture: $ARCH"; exit 1 ;;
esac

GIT_REPO="${GIT_REPO:-https://github.com/wildesPepega/Computify.git}"
VERSION="${CCYT_VERSION:-latest}"

# ------------------------------------------------------------- ccyt-server
if [ "${BUILD_FROM_SOURCE:-0}" = "1" ]; then
  echo ">> Building from source: ${GIT_REPO} (${GIT_BRANCH:-default branch})"
  git clone --depth 1 ${GIT_BRANCH:+--branch "$GIT_BRANCH"} "$GIT_REPO" "$WORK/src"
  echo ">> Installing Rust toolchain"
  export RUSTUP_HOME="$WORK/rustup" CARGO_HOME="$WORK/cargo"
  curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path >/dev/null
  apt-get install -y -qq --no-install-recommends build-essential >/dev/null
  echo ">> cargo build --release (this takes a few minutes)"
  cd "$WORK/src/server"
  CARGO_TARGET_DIR="$WORK/target" "$CARGO_HOME/bin/cargo" build --release --locked
  cp "$WORK/target/release/ccyt-server" /mnt/server/ccyt-server
  cd /mnt/server
else
  # owner/repo from the Git URL, e.g. https://github.com/owner/repo.git -> owner/repo
  SLUG=$(echo "$GIT_REPO" | sed -E 's#^(https?://)?github\.com/##; s#\.git$##; s#/$##')
  if [ "$VERSION" = "latest" ]; then
    BASE="https://github.com/${SLUG}/releases/latest/download"
  else
    BASE="https://github.com/${SLUG}/releases/download/${VERSION}"
  fi
  echo ">> Downloading prebuilt ${ASSET} (${VERSION}) from ${SLUG}"
  dl "$WORK/$ASSET" "$BASE/$ASSET"
  dl "$WORK/$ASSET.sha256" "$BASE/$ASSET.sha256"
  (cd "$WORK" && sha256sum -c "$ASSET.sha256")
  cp "$WORK/$ASSET" /mnt/server/ccyt-server
fi
chmod +x /mnt/server/ccyt-server

# --------------------------------------------------------------------- yt-dlp
# ccyt-server installs and updates the yt-dlp onedir build itself (bin/yt-dlp-dir) on start.
# The old single-file build unpacked itself into the small /tmp tmpfs on every call and failed
# with "[PYI-..:ERROR] Failed to extract entry", so remove it.
rm -f /mnt/server/bin/yt-dlp

# --------------------------------------------------------------------- ffmpeg
# Primary: BtbN builds via the GitHub CDN (fast, includes libsoxr, needs only glibc >= 2.28).
# Fallback: johnvansickle.com static builds (slow mirror).
FFMPEG_SOURCES=(
  "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-${BTBN}-gpl.tar.xz"
  "https://johnvansickle.com/ffmpeg/releases/ffmpeg-release-${FFMPEG_ARCH}-static.tar.xz"
)
FFMPEG_OK=0
for url in "${FFMPEG_SOURCES[@]}"; do
  echo ">> Downloading ffmpeg: $url"
  rm -rf "$WORK/ffmpeg" "$WORK/ffmpeg.tar.xz" && mkdir -p "$WORK/ffmpeg"
  if dl "$WORK/ffmpeg.tar.xz" "$url"; then
    echo "   $(du -h "$WORK/ffmpeg.tar.xz" | cut -f1) downloaded, extracting ffmpeg..."
    # extract only the ffmpeg binary (layout differs: */bin/ffmpeg or */ffmpeg)
    if tar -xJf "$WORK/ffmpeg.tar.xz" -C "$WORK/ffmpeg" --wildcards --no-anchored '*/ffmpeg'; then
      BIN=$(find "$WORK/ffmpeg" -type f -name ffmpeg | head -n 1)
      if [ -n "$BIN" ]; then
        cp "$BIN" /mnt/server/bin/ffmpeg
        FFMPEG_OK=1
        break
      fi
    fi
  fi
  echo "   failed, trying next source"
done
rm -rf "$WORK/ffmpeg" "$WORK/ffmpeg.tar.xz"
if [ "$FFMPEG_OK" != "1" ]; then
  echo "ERROR: could not download ffmpeg from any source."
  exit 1
fi
chmod +x /mnt/server/bin/ffmpeg

echo ">> Done."
/mnt/server/bin/ffmpeg -hide_banner -version | head -n 1 || true
