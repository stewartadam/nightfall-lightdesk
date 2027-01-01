#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Tunes Rust builds for cloud agent containers. Both cloud hooks run it.
#
# Agents spend more time rebuilding tests than running them, so build our own
# crates unoptimized, as CI does. Dependencies stay optimized.
# Cloud sessions also have a fixed disk allowance. zlib-compressed debug sections
# more than halve the test binaries while keeping backtrace line numbers (std
# cannot read zstd). That flag is scoped to the host target so wasm32 builds keep
# their default linker flags.
# Cargo's user config applies to every later shell, unlike exported variables.
set -euo pipefail

cargo_config="${CARGO_HOME:-$HOME/.cargo}/config.toml"
mkdir -p "$(dirname "$cargo_config")"

# Adds a table unless the config already has it, because a second copy would
# make the file invalid. This also makes repeat runs safe.
add_table() {
  if ! grep -qsF "[$1]" "$cargo_config"; then
    printf '\n[%s]\n%s\n' "$1" "$2" >>"$cargo_config"
  fi
}

add_table profile.dev 'opt-level = 0'
# Ask uname for the host, since rustc may not be installed yet.
add_table "target.$(uname -m)-unknown-linux-gnu" \
  'rustflags = ["-C", "link-arg=-Wl,--compress-debug-sections=zlib"]'
