#!/bin/sh
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Run from experiments/wasi-storage. Work on a disposable export of the P1 prototype.
set -eu
profile=debug
if [ "${1:-}" = --release ]; then
  profile=release
  shift
fi
wasi=wasip3
case "$*" in
  "") revised=false ;;
  --revised) revised=true ;;
  "--revised --p1") revised=true; wasi=wasip1 ;;
  *) echo "Usage: sh build-engine.sh [--release] [--revised [--p1]]" >&2; exit 2 ;;
esac
if [ "${WASI_APP:-0}" = 1 ]; then
  [ "$wasi" = wasip1 ] && [ "${WASI_MATCHED:-0}" = 1 ] || exit 2
elif [ "$wasi" = wasip1 ] && [ ! -f out/engine/engine.js ]; then
  echo "Build the revised P3 engine with the same profile first" >&2
  exit 2
fi
here=$(pwd)
original=6d45278fe68b8823e94fcf6206c179ae05b2fdb1
gdtf=c3259e4
develop=7c698d068db345d5ac6cbfce878b83e4b1a1c636
project=$(mktemp -d "${TMPDIR:-/tmp}/nightfall-$wasi.XXXXXXXX")
echo "Building in $project"
if [ "${WASI_MATCHED:-0}" = 1 ]; then
  [ "$profile" = release ] && [ "$revised" = true ] || exit 2
  gdtf=7467fa6
  # Use the prototype's WASI dependencies in conflicting manifests. Preserve
  # develop's dependency versions and restore its extracted GDTF crate below.
  tree=$(git -C ../.. merge-tree --write-tree -Xtheirs "$develop" "$original")
  git -C ../.. archive "$tree" -o "$project/source.tar" crates Cargo.toml webui/public/nightfall-demo.nightfall-show
  git -C ../.. archive "$develop" -o "$project/base.tar" Cargo.lock crates/workspace-hack/Cargo.toml rust-toolchain.toml .cargo desktop
else
  git -C ../.. archive "$original" -o "$project/source.tar"
fi
tar -xf "$project/source.tar" -C "$project"
if [ -f "$project/base.tar" ]; then
  tar -xf "$project/base.tar" -C "$project"
fi
demo=webui/public/nightfall-demo.nightfall-show/showfile.json.gz
if ! gzip -t "$project/$demo" 2>/dev/null; then
  git -C ../.. lfs smudge "$demo" < "$project/$demo" > "$project/show.gz"
  gzip -t "$project/show.gz"
  mv "$project/show.gz" "$project/$demo"
fi
(
  cd "$project"
  node "$here/prepare-baseline.mjs" "$@"
  node "$here/profile-engine.mjs" "$@"
  cp "$here/engine.rs" crates/browser-runtime/src/engine.rs
  cp "$here/command.rs" crates/browser-runtime/src/probe_command.rs
  export RUSTUP_TOOLCHAIN=nightly-2026-12-08
  export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
  if [ "$profile" = release ]; then
    cargo build --target "wasm32-$wasi" -p nightfall-browser-runtime --release
  else
    cargo build --target "wasm32-$wasi" -p nightfall-browser-runtime \
      --config 'profile.dev.package."*".opt-level=0' --config 'profile.dev.opt-level=0'
  fi
)
target=$(cd "$project" && cargo metadata --format-version 1 --no-deps | node -p "JSON.parse(require('fs').readFileSync(0,'utf8')).target_directory")
wasm="$target/wasm32-$wasi/$profile/nightfall_browser_runtime.wasm"
if [ "${WASI_APP:-0}" = 1 ]; then
  mkdir -p out/engine
  wasm-opt "$wasm" -O -o out/engine/app-p1.wasm
  gzip -9 -c out/engine/app-p1.wasm > out/engine/app-p1.wasm.gz
  exit 0
fi
if [ "$wasi" = wasip1 ]; then
  cp "$wasm" out/engine/p1.wasm
else
  node_modules/.bin/jco transpile "$wasm" \
    -o out/engine --name engine --async-mode jspi --async-wasi-imports \
    --no-nodejs-compat --quiet --async-exports nightfall:probe/runtime#boot nightfall:probe/runtime#command nightfall:probe/runtime#request nightfall:probe/runtime#tick nightfall:probe/runtime#drain
fi
if [ "${WASI_MATCHED:-0}" = 1 ]; then
  module=out/engine/engine.core.wasm
  if [ "$wasi" = wasip1 ]; then module=out/engine/p1.wasm; fi
  wasm-opt "$module" -O -o "$module.opt"
  mv "$module.opt" "$module"
fi
cp "$project/webui/public/nightfall-demo.nightfall-show/showfile.json.gz" out/engine/show.gz
cp "${CARGO_HOME:-$HOME/.cargo}"/git/checkouts/gdtf-rs-*/"$gdtf"/Generic@RGBW8@test.gdtf out/engine/probe.gdtf
cp engine.html out/
node_modules/.bin/esbuild engine-worker.js --bundle --platform=browser --format=esm \
  --define:import.meta.revised="$revised" --define:import.meta.profile="\"$profile\"" \
  --outfile=out/engine/worker.js
