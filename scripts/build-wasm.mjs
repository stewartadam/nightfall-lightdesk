// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { gzipSync } from "node:zlib";

/**
 * How each package builds: `wasm-pack` packages carry wasm-bindgen glue, and `wasi`
 * packages are plain `wasm32-wasip1` modules that a WASI host in the page instantiates.
 * wasm-pack output directories are relative to the crate; WASI ones to the repository.
 */
export const WASM_PACKAGES = {
  bridge: {
    kind: "wasm-pack",
    crate: "crates/wasm-bridge",
    outDir: "../../webui/assets/wasm",
  },
  demo: {
    kind: "wasi",
    cargoPackage: "nightfall-browser-runtime",
    artifact: "nightfall_browser_runtime.wasm",
    outDir: "webui/assets/browser-runtime",
  },
};

/** Rust target for the WASI packages. */
export const WASI_TARGET = "wasm32-wasip1";

/** Returns the usage text listing the packages and options. */
function usage() {
  return `usage: node scripts/build-wasm.mjs <${Object.keys(WASM_PACKAGES).join("|")}>... [--dev]

Builds each named WebAssembly package. Release builds are the default; --dev
builds unoptimized packages with debug assertions.`;
}

/**
 * Parses package names and the --dev flag, rejecting anything else so a typo
 * fails instead of silently building nothing.
 * @param {string[]} argv
 * @returns {{ packages: string[], dev: boolean }}
 */
export function parseBuildWasmArgs(argv) {
  const packages = [];
  let dev = false;
  for (const arg of argv) {
    if (arg === "--dev") {
      dev = true;
    } else if (Object.hasOwn(WASM_PACKAGES, arg)) {
      if (!packages.includes(arg)) packages.push(arg);
    } else {
      throw new Error(`Unknown argument ${arg}\n\n${usage()}`);
    }
  }
  if (packages.length === 0) throw new Error(usage());
  return { packages, dev };
}

/**
 * Returns the wasm-pack arguments that build one package.
 * @param {string} name
 * @param {boolean} dev
 */
export function wasmPackArgs(name, dev) {
  const { crate, outDir } = WASM_PACKAGES[name];
  return [
    "build",
    ...(dev ? ["--dev"] : []),
    "--target",
    "web",
    "--out-dir",
    outDir,
    crate,
  ];
}

/**
 * Returns the cargo arguments that build one WASI package. Release builds strip symbols,
 * which wasm-pack would otherwise do for wasm-bindgen packages.
 * @param {string} name
 * @param {boolean} dev
 */
export function wasiCargoArgs(name, dev) {
  const { cargoPackage } = WASM_PACKAGES[name];
  return [
    "build",
    "-p",
    cargoPackage,
    "--target",
    WASI_TARGET,
    ...(dev ? [] : ["--release", "--config", "profile.release.strip=true"]),
  ];
}

/** Returns cargo's target directory, honoring CARGO_TARGET_DIR and cargo config. */
function cargoTargetDirectory() {
  const result = spawnSync(
    "cargo",
    ["metadata", "--format-version", "1", "--no-deps"],
    { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  if (result.status !== 0) {
    throw new Error(`cargo metadata failed: ${result.stderr}`);
  }
  return JSON.parse(result.stdout).target_directory;
}

/**
 * Runs one build command with inherited output and exits on failure.
 * @param {string} command
 * @param {string[]} args
 */
function run(command, args) {
  const result = spawnSync(command, args, {
    stdio: "inherit",
    shell: process.platform === "win32",
  });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

/**
 * Builds one WASI package with cargo and writes its gzipped module into the web assets.
 * @param {string} name
 * @param {boolean} dev
 */
function buildWasiPackage(name, dev) {
  const { artifact, outDir } = WASM_PACKAGES[name];
  run("cargo", wasiCargoArgs(name, dev));
  const built = join(
    cargoTargetDirectory(),
    WASI_TARGET,
    dev ? "debug" : "release",
    artifact,
  );
  mkdirSync(outDir, { recursive: true });
  // The page unpacks the module itself, which keeps it well under static hosts' per-file
  // limits. Dev builds favor speed over size.
  const compressed = gzipSync(readFileSync(built), { level: dev ? 1 : 9 });
  writeFileSync(join(outDir, `${artifact}.gz`), compressed);
}

/** Builds the requested packages in order and exits with the first failure. */
function main() {
  let parsed;
  try {
    parsed = parseBuildWasmArgs(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`${error.message}\n`);
    process.exit(2);
  }
  for (const name of parsed.packages) {
    if (WASM_PACKAGES[name].kind === "wasi") {
      buildWasiPackage(name, parsed.dev);
    } else {
      run("wasm-pack", wasmPackArgs(name, parsed.dev));
    }
  }
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  main();
}
