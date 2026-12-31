#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Prepares a checkout for development: `pnpm run setup:checkout`. Contributors
# and both cloud setups (.claude/hooks/cloud-session-start.sh and
# scripts/codex-cloud-setup.sh) run it, so a step every machine needs belongs
# here. It is safe to run again: finished steps are skipped or quick, and an
# existing .env is kept.
#
# --skip-wasm leaves out the WASM packages, which take most of the time.
set -euo pipefail

skip_wasm=false
for arg in "$@"; do
  case "$arg" in
    --skip-wasm) skip_wasm=true ;;
    *)
      echo "usage: pnpm run setup:checkout [--skip-wasm]" >&2
      exit 2
      ;;
  esac
done

cd "$(dirname "${BASH_SOURCE[0]}")/.."

git lfs pull

# Install the rust-toolchain.toml toolchain (with cargo, components and
# targets) once, before parallel cargo calls can race rustup's auto-install.
rustup toolchain install

pnpm install --frozen-lockfile

# prek chains the hooks it finds, so Git LFS must install its hooks first. Git
# LFS refuses to replace prek's hooks, so take those out when it has none yet.
hook_types=(-t pre-commit -t commit-msg -t pre-push -t post-merge -t post-rewrite)
hooks_dir=$(git rev-parse --git-path hooks)
if ! grep -qs "git lfs" "$hooks_dir/pre-push" "$hooks_dir/pre-push.legacy"; then
  pnpm exec prek uninstall "${hook_types[@]}"
  git lfs install --local
fi
pnpm exec prek install "${hook_types[@]}"

pnpm run setup:tools

if [ ! -f .env ]; then
  node scripts/setup-env.mjs
fi

# Generated files the typecheck and web UI read.
pnpm run typeshare
if [ "$skip_wasm" = false ]; then
  pnpm run wasm --dev
fi
