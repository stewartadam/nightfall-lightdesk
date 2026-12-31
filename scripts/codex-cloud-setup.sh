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

cd "$(dirname "${BASH_SOURCE[0]}")/.."

# Building the WASM packages would take most of the setup time, and many tasks
# don't need them. The Playwright wrapper builds them itself.
bash scripts/setup-checkout.sh --skip-wasm

# Also puts Mesa's lavapipe beside Chromium, see scripts/cloud-chromium.sh.
pnpm run playwright:install
