// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  parseBuildWasmArgs,
  wasiCargoArgs,
  wasmPackArgs,
} from "./build-wasm.mjs";

/** Packages build in the order given, once each, with --dev accepted anywhere. */
test("parses packages in order and the dev flag", () => {
  assert.deepEqual(parseBuildWasmArgs(["bridge", "--dev", "demo", "bridge"]), {
    packages: ["bridge", "demo"],
    dev: true,
  });
  assert.deepEqual(parseBuildWasmArgs(["demo"]), {
    packages: ["demo"],
    dev: false,
  });
});

/** A typo or a bare --dev must fail rather than silently build nothing. */
test("rejects unknown arguments and an empty package list", () => {
  assert.throws(
    () => parseBuildWasmArgs(["brdige"]),
    /Unknown argument brdige/,
  );
  assert.throws(() => parseBuildWasmArgs(["--dev"]), /usage:/);
});

/** Release builds omit --dev; the bridge writes to its own web asset directory. */
test("builds wasm-pack arguments per profile", () => {
  assert.deepEqual(wasmPackArgs("bridge", false), [
    "build",
    "--target",
    "web",
    "--out-dir",
    "../../webui/assets/wasm",
    "crates/wasm-bridge",
  ]);
  assert.deepEqual(wasmPackArgs("bridge", true), [
    "build",
    "--dev",
    "--target",
    "web",
    "--out-dir",
    "../../webui/assets/wasm",
    "crates/wasm-bridge",
  ]);
});

/** The demo engine builds for WASI, stripping symbols only in release builds. */
test("builds WASI cargo arguments per profile", () => {
  assert.deepEqual(wasiCargoArgs("demo", true), [
    "build",
    "-p",
    "nightfall-browser-runtime",
    "--target",
    "wasm32-wasip1",
  ]);
  assert.deepEqual(wasiCargoArgs("demo", false), [
    "build",
    "-p",
    "nightfall-browser-runtime",
    "--target",
    "wasm32-wasip1",
    "--release",
    "--config",
    "profile.release.strip=true",
  ]);
});
