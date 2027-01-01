#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Provision a Debian 13 amd64 Codex Cloud machine once per environment build.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

# Recreate the activation file on each install. Expand PATH only when sourced.
activation=$(mktemp /workspace/nightfall-cloud-env.sh.XXXXXX)
cat > "$activation" <<'NIGHTFALL_ENV'
export CARGO_HOME=/workspace/.cargo
export RUSTUP_HOME=/workspace/.rustup
export XDG_DATA_HOME=/workspace/.local/share
export XDG_CACHE_HOME=/workspace/.cache
case "$PATH" in
  /workspace/.local/bin:/workspace/.cargo/bin:*) ;;
  *) export PATH=/workspace/.local/bin:/workspace/.cargo/bin:$PATH ;;
esac
export CARGO_BUILD_JOBS=4
export NODE_USE_ENV_PROXY=1
export NIGHTFALL_TIMELINE_AUDIO_ENABLED=0
export NIGHTFALL_DATA_DIR=/workspace/nightfall-data
export PKG_CONFIG_PATH=/workspace/.sysroot/usr/lib/x86_64-linux-gnu/pkgconfig
export PKG_CONFIG_SYSROOT_DIR=/workspace/.sysroot
NIGHTFALL_ENV
mv -fT "$activation" /workspace/nightfall-cloud-env.sh
source /workspace/nightfall-cloud-env.sh
mkdir -p /workspace/.local/bin /workspace/.apt/lists/partial /workspace/.apt/archives/partial /workspace/.sysroot

corepack enable pnpm --install-directory /workspace/.local/bin
if ! test -x /workspace/.cargo/bin/rustup; then
  init=$(mktemp)
  trap 'rm -f "$init"' EXIT
  curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs -o "$init"
  sh "$init" -y --no-modify-path --default-toolchain none
fi
generated=$(mktemp /workspace/nightfall-debian.sources.XXXXXX)
cat > "$generated" <<'NIGHTFALL_FILE'
Types: deb
URIs: https://deb.debian.org/debian
Suites: trixie
Components: main
Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg
NIGHTFALL_FILE
mv -fT "$generated" /workspace/nightfall-debian.sources
# Extract only packages from this download, even when the machine has old caches.
apt=(apt-get -o Dir::Etc::sourcelist=/workspace/nightfall-debian.sources
  -o Dir::Etc::sourceparts=- -o Dir::State::lists=/workspace/.apt/lists
  -o Dir::Cache::archives=/workspace/.apt/archives)
"${apt[@]}" update
(
  packages=$(mktemp -d)
  trap 'rm -rf "$packages"' EXIT
  cd "$packages"
  "${apt[@]}" download libasound2-dev tini
  for package in *.deb; do dpkg-deb -x "$package" /workspace/.sysroot; done
)
if ! test -e /workspace/.sysroot/usr/lib/x86_64-linux-gnu/libasound.so.2.0.0; then
  ln -s /usr/lib/x86_64-linux-gnu/libasound.so.2.0.0 /workspace/.sysroot/usr/lib/x86_64-linux-gnu/libasound.so.2.0.0
fi
# Use the pinned Linux cargo-binstall release to avoid compiling tool upgrades.
if ! command -v cargo-binstall >/dev/null; then
  archive=$(mktemp)
  if curl -fsSL --proto '=https' --max-time 60 https://github.com/cargo-bins/cargo-binstall/releases/download/v1.31.0/cargo-binstall-x86_64-unknown-linux-musl.tgz -o "$archive"; then
    echo "de50c507b1af1c336d4d2f509af572a432a635d5555168d9990648a537ad4e1a  $archive" | sha256sum -c -
    tar -xzf "$archive" -C "$CARGO_HOME/bin" cargo-binstall
  fi
  rm -f "$archive"
fi
bash .codex/hooks/cloud-setup.sh
test -d node_modules
test -f .env
test -s webui/types/index.ts
