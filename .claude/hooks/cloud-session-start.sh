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
# The environment's setup script discards its output, so save a copy to read
# when something is missing.
mkdir -p "$HOME/.cache"
exec > >(tee "$HOME/.cache/nightfall-cloud-setup.log" >&2) 2>&1

bash scripts/cloud-cargo-config.sh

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

# bd comes from the pin maintainers' machines install too: a newer bd can
# migrate the shared database's schema past what older clients read.
if [ -n "${BD_SYNC_REMOTE:-}" ]; then
  dolt_version=2.7.2
  dolt_sha256=72825a65d96bf0a0967ec408ad43bc21afc9b1c899b84cb84344a35f567fb11f
  pnpm run setup:tools bd
  if ! dolt version 2>/dev/null | grep -qF "dolt version $dolt_version"; then
    install_release "https://github.com/dolthub/dolt/releases/download/v$dolt_version/dolt-linux-amd64.tar.gz" \
      "$dolt_sha256" -C /usr/local --strip-components=1 dolt-linux-amd64/bin/dolt
  fi
  # The environment's setup script can't reach private repositories yet, so the
  # first sync fails there. It must not fail the rest of the setup.
  scripts/sync-beads.sh ||
    echo "Beads issues aren't synced. Run scripts/sync-beads.sh once the session has started." >&2
fi
