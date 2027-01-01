#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Install the clients without opening the private issue database. A newer
# bd can migrate its schema past what other contributors' clients can read.
set -euo pipefail
bin_dir=${1:?Pass the directory for the Dolt executable}

# The postinstall script prints temporary signed download URLs at info level.
PNPM_CONFIG_LOGLEVEL=warn pnpm run setup:tools bd

version=2.7.2
sha256=72825a65d96bf0a0967ec408ad43bc21afc9b1c899b84cb84344a35f567fb11f
if dolt version 2>/dev/null | grep -Fx "dolt version $version"; then
  exit 0
fi

archive=$(mktemp)
trap 'rm -f "$archive"' EXIT
curl -fsSL --proto '=https' --retry 2 \
  "https://github.com/dolthub/dolt/releases/download/v$version/dolt-linux-amd64.tar.gz" \
  -o "$archive"
echo "$sha256  $archive" | sha256sum --check --strict
tar -xzf "$archive" -C "$bin_dir" --strip-components=2 dolt-linux-amd64/bin/dolt
dolt version | grep -Fx "dolt version $version"
