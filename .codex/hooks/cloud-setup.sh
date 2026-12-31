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

# Older images expose the toolchain only through a shell file. Keep the
# environment's exported paths when it already provides the toolchain.
if ! command -v rustup >/dev/null && [[ -f /workspace/nightfall-cloud-env.sh ]]; then
  source /workspace/nightfall-cloud-env.sh
fi

# Building the WASM packages would take most of the setup time, and many tasks
# don't need them. The Playwright wrapper builds them itself.
pnpm run setup --skip-wasm

# Also puts Mesa's lavapipe beside Chromium, see scripts/cloud-chromium.sh.
pnpm run playwright:install
