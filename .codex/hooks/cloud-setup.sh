#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Refresh a checkout after provisioning the machine with cloud-install.sh.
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

bash .codex/hooks/configure-signing.sh
bash scripts/cloud-cargo-config.sh

# Refresh the Node launcher on restored machines as well as fresh installs.
install -Dm755 .codex/hooks/cloud-node.sh /workspace/.local/bin/node

# Keep build artifacts out of the snapshot. The Playwright wrapper builds
# the WASM packages from the checkout under test.
pnpm run setup --skip-wasm
pnpm run playwright:install:mesa

# Install the clients even when private repository access only becomes
# available after startup. Leave the database out of the snapshot.
bash scripts/cloud-beads.sh /workspace/.local/bin
