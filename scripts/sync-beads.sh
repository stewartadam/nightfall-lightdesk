#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Brings the Beads issues up to date, and clones the database named by
# BD_SYNC_REMOTE first when this checkout has none.
#
# A cloud environment's setup script runs before the container can reach
# private repositories, so its clone fails there. Agents run this again once
# the session has started.
#
# bd bootstrap in 1.4.2 only checks refs/dolt/data, and the Claude Code proxy
# only accepts pushes to Git branches, so clone the storage branch explicitly
# for embedded Beads (see ADR 10).
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

# An interrupted clone leaves a folder without this file.
database=.beads/embeddeddolt/beads
if [ -f "$database/.dolt/repo_state.json" ]; then
  exec bd sync
fi

# Other checkouts can keep their database elsewhere or under another name.
if bd where >/dev/null 2>&1 && [ ! -d "$database" ]; then
  exec bd sync
fi

if [ -z "${BD_SYNC_REMOTE:-}" ]; then
  echo "No Beads database here. Set BD_SYNC_REMOTE to clone one." >&2
  exit 1
fi

# Clone elsewhere first: bd takes even an empty .beads folder for a workspace,
# so a failed clone must leave nothing behind.
partial=$(mktemp -d)
trap 'rm -rf "$partial"' EXIT
dolt clone --ref refs/heads/beads-data "$BD_SYNC_REMOTE" "$partial/beads"
rm -rf "$database"
mkdir -p .beads/embeddeddolt
chmod 700 .beads
mv "$partial/beads" "$database"
printf '{"database":"dolt","backend":"dolt","dolt_mode":"embedded","dolt_database":"beads"}\n' >.beads/metadata.json
