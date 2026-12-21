#!/bin/sh
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

set -eu
mkdir -p out
for i in 3 1; do
  target="wasm32-wasip$i"
  rustc --edition=2024 -O --target "$target" --sysroot "${SYSROOT:-$(rustc --print sysroot)}" probe.rs -o "out/p$i.wasm"
done
rustc --edition=2024 -O --cfg fixed --target wasm32-wasip3 --sysroot "${SYSROOT:-$(rustc --print sysroot)}" probe.rs -o out/fixed.wasm
rustc --edition=2024 -O --target wasm32-wasip3 --sysroot "${SYSROOT:-$(rustc --print sysroot)}" minimal.rs -o out/minimal.wasm
for kind in p3 fixed minimal; do
  node_modules/.bin/jco transpile "out/$kind.wasm" -o "out/$kind" --name guest --async-mode jspi --async-wasi-imports --async-wasi-exports --base64-cutoff 10000000 --quiet
done
cp index.html out/
node_modules/.bin/esbuild worker.js --bundle --platform=browser --format=esm --outfile=out/worker.js
