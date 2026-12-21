#!/bin/sh
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Run from experiments/wasi-storage. Work on a disposable export of the P1 prototype.
set -eu
here=$(pwd)
original=6d45278fe68b8823e94fcf6206c179ae05b2fdb1
project=$(mktemp -d "${TMPDIR:-/tmp}/nightfall-p3.XXXXXXXX")
echo "Building in $project"
git -C ../.. archive "$original" | tar -xf - -C "$project"
(
  cd "$project"
  node "$here/prepare-baseline.mjs"
  cp "$here/engine.rs" crates/browser-runtime/src/engine.rs
  export RUSTUP_TOOLCHAIN=nightly-2026-12-08
  export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
  export CARGO_TARGET_DIR="$project/target"
  cargo build --target wasm32-wasip3 -p nightfall-browser-runtime \
    --config 'profile.dev.package."*".opt-level=0' --config 'profile.dev.opt-level=0'
)
node_modules/.bin/jco transpile "$project/target/wasm32-wasip3/debug/nightfall_browser_runtime.wasm" \
  -o out/engine --name engine --async-mode jspi --async-wasi-imports \
  --no-nodejs-compat --quiet --async-exports nightfall:probe/runtime#boot nightfall:probe/runtime#command nightfall:probe/runtime#request
cp "$project/webui/public/nightfall-demo.nightfall-show/showfile.json.gz" out/engine/show.gz
cp "${CARGO_HOME:-$HOME/.cargo}"/git/checkouts/gdtf-rs-*/*c3259e4*/Generic@RGBW8@test.gdtf out/engine/probe.gdtf
cp engine.html out/
node_modules/.bin/esbuild engine-worker.js --bundle --platform=browser --format=esm --outfile=out/engine/worker.js
