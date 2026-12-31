#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Prepares a Claude Code cloud container. pnpm run setup does the
# setup every machine needs. This script adds what only the cloud image needs.
#
# Project threads and sessions with several repositories don't run a
# repository's hooks, so the cloud environment's setup script calls this file
# too. The SessionStart hook covers the remaining cloud sessions and exits
# immediately on local machines. Running it again only redoes missing steps.
set -euo pipefail

if [ "${CLAUDE_CODE_REMOTE:-}" != "true" ]; then
  exit 0
fi

cd "$(dirname "${BASH_SOURCE[0]}")/../.."

# SessionStart stdout is injected into the model context; keep install logs out.
exec >&2

# Cloud sessions have a fixed disk allowance that one test build nearly halves.
# Incremental caches (~5 GB per build, growing with every edit) are not worth it
# in a short-lived container, and zlib-compressed debug sections roughly halve
# each test binary while keeping backtrace line numbers (std cannot read zstd).
# Scoped to the host target so wasm32 builds keep their default linker flags.
# Cargo's user config applies to every later shell, unlike exported variables.
cargo_config="${CARGO_HOME:-$HOME/.cargo}/config.toml"
if [ ! -f "$cargo_config" ]; then
  cat >"$cargo_config" <<'EOF'
[build]
incremental = false

[target.x86_64-unknown-linux-gnu]
rustflags = ["-C", "link-arg=-Wl,--compress-debug-sections=zlib"]
EOF
fi

# Native backend builds link alsa-sys; ANGLE loads Mesa's EGL and GLES
# libraries for the llvmpipe launch flags in scripts/cloud-chromium.sh.
apt_packages=(libasound2-dev libegl1 libegl-mesa0 libgles2)
if ! dpkg -s "${apt_packages[@]}" >/dev/null 2>&1; then
  apt-get update -qq
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "${apt_packages[@]}"
fi

# Extracts files from a release archive only if its SHA-256 matches the pin, so
# a replaced download never runs. Extra arguments go to tar.
install_release() {
  local url=$1 sha256=$2 archive
  shift 2
  archive=$(mktemp)
  curl -fsSL -o "$archive" "$url"
  echo "$sha256  $archive" | sha256sum --check --strict
  tar xzf "$archive" "$@"
  rm "$archive"
}

# setup:tools downloads release binaries with cargo-binstall instead of
# compiling each tool, which keeps setup short enough for the environment cache.
# Update each checksum together with its version.
binstall_version=1.31.0
binstall_sha256=de50c507b1af1c336d4d2f509af572a432a635d5555168d9990648a537ad4e1a
if [ "$(cargo binstall -V 2>/dev/null)" != "$binstall_version" ]; then
  install_release "https://github.com/cargo-bins/cargo-binstall/releases/download/v$binstall_version/cargo-binstall-x86_64-unknown-linux-musl.tgz" \
    "$binstall_sha256" -C "${CARGO_HOME:-$HOME/.cargo}/bin" cargo-binstall
fi

# pnpm switches to the packageManager version without running that wrapper's
# install script, leaving a shebang-less placeholder at its `pnpm` bin. Shells
# retry it, but the shell emulator behind nested `pnpm run` gets ENOEXEC.
pnpm_bin=$(pnpm exec sh -c 'command -v pnpm')
if ! head -c 4 "$pnpm_bin" | grep -q 'ELF'; then
  (cd "$(dirname "$pnpm_bin")/../node_modules/pnpm" && node install.js)
fi

# Keep build artifacts out of the snapshot. Refresh dependencies against the
# current lockfile and let the Playwright wrapper build WASM when needed.
pnpm run setup --skip-wasm

# The image points sessions at its own browser directory and turns downloads
# off. Setup scripts run before those variables are set, so name the directory
# here and add the revisions our pinned Playwright expects. The wrapper also
# sets up Mesa's lavapipe for Chromium.
export PLAYWRIGHT_BROWSERS_PATH="${PLAYWRIGHT_BROWSERS_PATH:-/opt/pw-browsers}"
env -u PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD pnpm run playwright:install:mesa

# Beads issues live in a Dolt database on a maintainer-only remote, named by
# the cloud environment's BEADS_SYNC_REMOTE variable so it stays out of this
# repository. The data sits under a claude/ branch ref rather than Dolt's
# default refs/dolt/data because cloud sessions may only push branches. bd
# bootstrap in 1.4.2 cannot select a git ref, so Dolt clones the database into the
# layout bd's embedded mode expects; its pull/push then reuse the clone's ref.
# A failed clone only costs issue tracking, so it must not fail the session.
# bd comes from the pin maintainers' machines install too: a newer bd can
# migrate the shared database's schema past what older clients read.
if [ -n "${BEADS_SYNC_REMOTE:-}" ]; then
  dolt_version=2.7.2
  dolt_sha256=72825a65d96bf0a0967ec408ad43bc21afc9b1c899b84cb84344a35f567fb11f
  pnpm run setup:tools bd
  if ! dolt version 2>/dev/null | grep -qF "dolt version $dolt_version"; then
    install_release "https://github.com/dolthub/dolt/releases/download/v$dolt_version/dolt-linux-amd64.tar.gz" \
      "$dolt_sha256" -C /usr/local --strip-components=1 dolt-linux-amd64/bin/dolt
  fi
  # A container that already holds a clone pulls what changed since instead.
  if [ ! -d .beads/embeddeddolt/beads ]; then
    mkdir -p .beads/embeddeddolt
    chmod 700 .beads
    printf '{"database":"dolt","backend":"dolt","dolt_mode":"embedded","dolt_database":"beads"}\n' >.beads/metadata.json
    printf 'sync.remote: "%s"\n' "$BEADS_SYNC_REMOTE" >.beads/config.yaml
    dolt clone --ref refs/heads/claude/beads-data "$BEADS_SYNC_REMOTE" .beads/embeddeddolt/beads ||
      echo "beads clone failed; bd issues are unavailable this session" >&2
  else
    bd sync || echo "bd sync failed; beads issues may be stale" >&2
  fi
fi
