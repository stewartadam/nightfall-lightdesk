#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Prepares a Codex Cloud container. Call it from the Codex environment's setup
# script, after that script has installed the native packages listed in
# CONTRIBUTING.md.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."

# Save a copy of the output to read when something is missing. The home
# directory is read-only in Codex Cloud. Setup continues if the log can't be
# written.
mkdir -p /workspace/.cache || true
exec > >(tee /workspace/.cache/nightfall-cloud-setup.log >&2) 2>&1

if ! command -v rustup >/dev/null; then
  echo "Codex Cloud must provide rustup on PATH. Checkout setup stopped." >&2
  exit 1
fi

bash scripts/cloud-cargo-config.sh

# Keep build artifacts out of the snapshot. The Playwright wrapper builds
# the WASM packages from the checkout under test.
pnpm run setup --skip-wasm
pnpm run playwright:install:mesa
