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

ARCH=$(uname -m)
case "$ARCH" in
  x86_64)  ASSET=ccyt-server-x86_64-linux;   YTDLP_ASSET=yt-dlp_linux;          FFMPEG_ARCH=amd64 ;;
  aarch64) ASSET=ccyt-server-aarch64-linux;  YTDLP_ASSET=yt-dlp_linux_aarch64;  FFMPEG_ARCH=arm64 ;;
  *) echo "Unsupported architecture: $ARCH"; exit 1 ;;
esac

GIT_REPO="${GIT_REPO:-https://github.com/wildesPepega/cctyt.git}"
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
  curl -fsSL -o "$WORK/$ASSET" "$BASE/$ASSET"
  curl -fsSL -o "$WORK/$ASSET.sha256" "$BASE/$ASSET.sha256"
  (cd "$WORK" && sha256sum -c "$ASSET.sha256")
  cp "$WORK/$ASSET" /mnt/server/ccyt-server
fi
chmod +x /mnt/server/ccyt-server

# --------------------------------------------------------------------- yt-dlp
echo ">> Downloading yt-dlp (${YTDLP_ASSET})"
curl -fsSL -o /mnt/server/bin/yt-dlp "https://github.com/yt-dlp/yt-dlp/releases/latest/download/${YTDLP_ASSET}"
chmod +x /mnt/server/bin/yt-dlp

# --------------------------------------------------------------------- ffmpeg
echo ">> Downloading static ffmpeg (${FFMPEG_ARCH})"
mkdir -p "$WORK/ffmpeg"
curl -fsSL -o "$WORK/ffmpeg.tar.xz" "https://johnvansickle.com/ffmpeg/releases/ffmpeg-release-${FFMPEG_ARCH}-static.tar.xz"
tar -xJf "$WORK/ffmpeg.tar.xz" -C "$WORK/ffmpeg" --strip-components=1
cp "$WORK/ffmpeg/ffmpeg" /mnt/server/bin/ffmpeg
chmod +x /mnt/server/bin/ffmpeg

echo ">> Done."
/mnt/server/bin/ffmpeg -hide_banner -version | head -n 1 || true
