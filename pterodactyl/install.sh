#!/bin/bash
# Install script for the Pterodactyl egg "CC:Tweaked YouTube API (ccyt-server)".
# Runs in the installer container (rust:1-bookworm); server files live in /mnt/server.
set -euo pipefail

apt-get update -qq
apt-get install -y -qq --no-install-recommends git curl ca-certificates xz-utils >/dev/null

mkdir -p /mnt/server/bin
cd /mnt/server

ARCH=$(uname -m)
case "$ARCH" in
  x86_64)  YTDLP_ASSET=yt-dlp_linux;          FFMPEG_ARCH=amd64 ;;
  aarch64) YTDLP_ASSET=yt-dlp_linux_aarch64;  FFMPEG_ARCH=arm64 ;;
  *) echo "Unsupported architecture: $ARCH"; exit 1 ;;
esac

# --------------------------------------------------------------- build server
SRC=""
if [ -n "${GIT_REPO:-}" ]; then
  echo ">> Cloning ${GIT_REPO} (${GIT_BRANCH:-default branch})"
  rm -rf /tmp/ccyt-src
  if [ -n "${GIT_BRANCH:-}" ]; then
    git clone --depth 1 --branch "$GIT_BRANCH" "$GIT_REPO" /tmp/ccyt-src
  else
    git clone --depth 1 "$GIT_REPO" /tmp/ccyt-src
  fi
  SRC=/tmp/ccyt-src
elif [ -f /mnt/server/src/server/Cargo.toml ]; then
  echo ">> Using uploaded source code in /src"
  SRC=/mnt/server/src
fi

if [ -n "$SRC" ]; then
  echo ">> Building ccyt-server (cargo build --release), this takes a few minutes..."
  cd "$SRC/server"
  CARGO_TARGET_DIR=/tmp/ccyt-target cargo build --release
  cp /tmp/ccyt-target/release/ccyt-server /mnt/server/ccyt-server
  chmod +x /mnt/server/ccyt-server
  cd /mnt/server
elif [ -x /mnt/server/ccyt-server ]; then
  echo ">> No source given, using the existing /ccyt-server binary"
else
  echo "ERROR: GIT_REPO is empty, there is no source code in /src and no prebuilt /ccyt-server."
  echo "       Set the repository URL in the startup variables or upload the files via SFTP, then reinstall."
  exit 1
fi

# --------------------------------------------------------------------- yt-dlp
echo ">> Downloading yt-dlp (${YTDLP_ASSET})"
curl -fsSL -o /mnt/server/bin/yt-dlp "https://github.com/yt-dlp/yt-dlp/releases/latest/download/${YTDLP_ASSET}"
chmod +x /mnt/server/bin/yt-dlp

# --------------------------------------------------------------------- ffmpeg
echo ">> Downloading static ffmpeg (${FFMPEG_ARCH})"
rm -rf /tmp/ffmpeg-static && mkdir -p /tmp/ffmpeg-static
curl -fsSL "https://johnvansickle.com/ffmpeg/releases/ffmpeg-release-${FFMPEG_ARCH}-static.tar.xz" \
  | tar -xJ -C /tmp/ffmpeg-static --strip-components=1
cp /tmp/ffmpeg-static/ffmpeg /mnt/server/bin/ffmpeg
chmod +x /mnt/server/bin/ffmpeg

echo ">> Done."
/mnt/server/bin/ffmpeg -hide_banner -version | head -n 1 || true
