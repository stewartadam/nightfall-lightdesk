#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Provision a Debian 13 amd64 Codex Cloud machine once per environment build.
set -euo pipefail
mkdir -p /workspace/.cache
exec > >(tee /workspace/.cache/nightfall-cloud-install.log >&2) 2>&1

cd "$(dirname "${BASH_SOURCE[0]}")/../.."

# Share these settings with later shells. Quote the delimiter so each shell
# expands its own PATH and resolves the directories below when it sources the file.
cat > /workspace/nightfall-cloud-env.sh <<'NIGHTFALL_ENV'
# The Codex sandbox mounts the home directory read-only. Keep tools and
# caches under /workspace so builds can update them after the snapshot.

# Cargo stores its registry, installed commands and cloud build settings here.
export CARGO_HOME=/workspace/.cargo

# rustup needs a writable location for the toolchain pinned by the checkout.
export RUSTUP_HOME=/workspace/.rustup

# pnpm stores global tools under the data directory and saves build
# permissions under the config directory.
export XDG_DATA_HOME=/workspace/.local/share
export XDG_CONFIG_HOME=/workspace/.config

# Dolt creates .dolt under this directory on first use.
export DOLT_ROOT_PATH=/workspace

# Corepack, prek and Playwright share this cache across sessions.
export XDG_CACHE_HOME=/workspace/.cache

# Keep the Corepack shim and global tools on PATH across repeat activation.
case "$PATH" in
  /workspace/.local/bin:"$XDG_DATA_HOME/pnpm/bin:$CARGO_HOME/bin":*) ;;
  *) export PATH=/workspace/.local/bin:$XDG_DATA_HOME/pnpm/bin:$CARGO_HOME/bin:$PATH ;;
esac

# Node 24 needs this opt-in for fetch() to use the Cloud HTTP proxy.
export NODE_USE_ENV_PROXY=1

# Headless timeline playback should never send audio to a device.
export NIGHTFALL_TIMELINE_AUDIO_ENABLED=0

# Give Nightfall a writable location for shows and application data.
export NIGHTFALL_DATA_DIR=/workspace/nightfall-data

# Resolve absolute include and library paths inside our unpacked Debian packages.
export PKG_CONFIG_SYSROOT_DIR=/workspace/.sysroot

# Let pkg-config find the ALSA development metadata in that local sysroot.
export PKG_CONFIG_PATH=$PKG_CONFIG_SYSROOT_DIR/usr/lib/x86_64-linux-gnu/pkgconfig
NIGHTFALL_ENV

source /workspace/nightfall-cloud-env.sh

# Corepack normally creates its pnpm shim next to the system Node executable.
mkdir -p /workspace/.local/bin
corepack enable pnpm --install-directory /workspace/.local/bin

# Checkout setup installs the pinned toolchain. Bootstrap only rustup here.
if ! test -x "$CARGO_HOME/bin/rustup"; then
  init=$(mktemp)
  trap 'rm -f "$init"' EXIT
  curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs -o "$init"
  sh "$init" -y --no-modify-path --default-toolchain none
fi

# This image has no sudo. Use Debian's signing keys with writable APT directories.
mkdir -p /workspace/.apt/lists/partial /workspace/.apt/archives/partial "$PKG_CONFIG_SYSROOT_DIR"

cat > /workspace/nightfall-debian.sources <<'DEBIAN_SOURCES'
Types: deb
URIs: https://deb.debian.org/debian
Suites: trixie
Components: main
Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg
DEBIAN_SOURCES

apt=(
  apt-get
  -o Dir::Etc::sourcelist=/workspace/nightfall-debian.sources
  -o Dir::Etc::sourceparts=-
  -o Dir::State::lists=/workspace/.apt/lists
  -o Dir::Cache::archives=/workspace/.apt/archives
)
"${apt[@]}" update

# Native builds need ALSA headers even with playback disabled.
# Run pnpm test under tini -s because PID 1 (tail) leaves zombies behind.
# The process cleanup tests time out while those PIDs still exist.
(
  packages=$(mktemp -d)
  trap 'rm -rf "$packages"' EXIT
  cd "$packages"
  "${apt[@]}" download libasound2-dev tini
  for package in *.deb; do
    dpkg-deb -x "$package" "$PKG_CONFIG_SYSROOT_DIR"
  done
)

# The development package's relative symlink needs the image's ALSA runtime.
alsa=/usr/lib/x86_64-linux-gnu/libasound.so.2.0.0
if ! test -e "$PKG_CONFIG_SYSROOT_DIR$alsa"; then
  ln -s "$alsa" "$PKG_CONFIG_SYSROOT_DIR$alsa"
fi

# Prefer prebuilt Cargo tools. If this download fails, checkout setup can
# compile them from source. A checksum mismatch must stop installation.
if ! command -v cargo-binstall >/dev/null; then
  release=https://github.com/cargo-bins/cargo-binstall/releases/download/v1.31.0
  checksum=de50c507b1af1c336d4d2f509af572a432a635d5555168d9990648a537ad4e1a
  archive=$(mktemp)

  if curl -fsSL --proto '=https' --max-time 60 \
    "$release/cargo-binstall-x86_64-unknown-linux-musl.tgz" -o "$archive"; then
    echo "$checksum  $archive" | sha256sum -c -
    tar -xzf "$archive" -C "$CARGO_HOME/bin" cargo-binstall
  fi
  rm -f "$archive"
fi

# Run the same setup as restored sessions and check its expected outputs.
bash .codex/hooks/cloud-setup.sh
test -d node_modules
test -f .env
test -s webui/types/index.ts
