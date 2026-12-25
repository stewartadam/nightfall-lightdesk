// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { gzipSync } from "node:zlib";

/**
 * wasm-pack crate and output directory (relative to the crate) per package. `gzipModule`
 * names a module the page fetches gzipped and unpacks itself, which keeps the demo engine
 * well under static hosts' per-file size limits.
 */
export const WASM_PACKAGES = {
  bridge: { crate: "crates/wasm-bridge", outDir: "../../webui/assets/wasm" },
  demo: {
    crate: "crates/browser-runtime",
    outDir: "../../webui/assets/browser-runtime",
    gzipModule: "nightfall_browser_runtime_bg.wasm",
  },
};

/** Returns the usage text listing the packages and options. */
function usage() {
  return `usage: node scripts/build-wasm.mjs <${Object.keys(WASM_PACKAGES).join("|")}>... [--dev]

Builds each named WebAssembly package with wasm-pack. Release builds are the
default; --dev builds unoptimized packages with debug assertions.`;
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

/** Keep the P1 reactor separate from wasm-pack's default demo package. */
export function wasiCargoArgs(dev) {
  return [
    "build",
    "--locked",
    "--target",
    "wasm32-wasip1",
    "-p",
    "nightfall-browser-runtime",
    ...(dev ? [] : ["--release", "--config", "profile.release.strip=true"]),
  ];
}

/** Optimize the linked reactor before applying the same transport compression as wasm-pack. */
function buildWasiDemo(dev) {
  execFileSync("cargo", wasiCargoArgs(dev), { stdio: "inherit" });
  const metadata = execFileSync(
    "cargo",
    ["metadata", "--no-deps", "--format-version=1"],
    {
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    },
  );
  const artifact = join(
    JSON.parse(metadata).target_directory,
    "wasm32-wasip1",
    dev ? "debug" : "release",
    "nightfall_browser_runtime.wasm",
  );
  const outDir = "webui/assets/browser-runtime-wasi";
  mkdirSync(outDir, { recursive: true });
  const bytes = dev
    ? readFileSync(artifact)
    : execFileSync("wasm-opt", [artifact, "-O", "-o", "-"], {
        maxBuffer: 256 * 1024 * 1024,
      });
  writeFileSync(
    join(outDir, "nightfall_browser_runtime_bg.wasm.gz"),
    gzipSync(bytes, { level: dev ? 1 : 9 }),
  );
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
    if (name === "demo" && process.env.NIGHTFALL_DEMO_WASI === "1") {
      buildWasiDemo(parsed.dev);
      continue;
    }
    const result = spawnSync("wasm-pack", wasmPackArgs(name, parsed.dev), {
      stdio: "inherit",
      shell: process.platform === "win32",
    });
    if (result.error?.code === "ENOENT") {
      process.stderr.write(
        "wasm-pack is not installed. Run `pnpm run setup:tools wasm-pack`.\n",
      );
      process.exit(1);
    }
    if (result.error) throw result.error;
    if (result.status !== 0) process.exit(result.status ?? 1);
    gzipPackageModule(name, parsed.dev);
  }
}

/**
 * Replaces a package's module with a gzipped copy when the package asks for one. Dev
 * builds favor speed over size.
 * @param {string} name
 * @param {boolean} dev
 */
function gzipPackageModule(name, dev) {
  const { crate, outDir, gzipModule } = WASM_PACKAGES[name];
  if (!gzipModule) return;
  const module = join(crate, outDir, gzipModule);
  const compressed = gzipSync(readFileSync(module), { level: dev ? 1 : 9 });
  writeFileSync(`${module}.gz`, compressed);
  rmSync(module);
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  main();
}
