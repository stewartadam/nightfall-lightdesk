#!/bin/sh
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Build the revision store test without the older full engine.
set -eu
cd "$(dirname "$0")/history"
cargo build --locked --target wasm32-wasip3
target=$(cargo metadata --locked --format-version 1 --no-deps | node -p "JSON.parse(require('fs').readFileSync(0,'utf8')).target_directory")
../node_modules/.bin/jco transpile "$target/wasm32-wasip3/debug/history-probe.wasm" \
  -o guest --name guest --async-mode jspi --async-wasi-imports --async-wasi-exports \
  --base64-cutoff 100000000 --quiet
../node_modules/.bin/esbuild run.js --bundle --platform=browser --format=esm --outfile=worker.js
