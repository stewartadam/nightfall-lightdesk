// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Prepare a fresh checkout or refresh a cached one with the pinned tools,
 * Git hooks and generated types. Cloud snapshots skip the WASM build.
 */
import { execFileSync } from "node:child_process";
import { existsSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

/** Run the same pnpm executable that started setup, including on Windows. */
function pnpm(...args) {
  const executable = process.env.npm_execpath;
  if (/\.[cm]?js$/i.test(executable)) {
    execFileSync(process.execPath, [executable, ...args], { stdio: "inherit" });
  } else {
    execFileSync(executable, args, { stdio: "inherit" });
  }
}

/** Refresh all five hooks with the installed dependency and preserve Git LFS chaining. */
export function installHooks({ cwd = process.cwd(), env } = {}) {
  const options = { cwd, env, stdio: "inherit" };
  // Resolve after pnpm install so a cached checkout uses the new launcher.
  const prek = fileURLToPath(import.meta.resolve("@j178/prek/bin/prek.js"));
  const types = [
    "pre-commit",
    "commit-msg",
    "pre-push",
    "post-merge",
    "post-rewrite",
  ];
  const flags = types.flatMap((type) => ["-t", type]);
  // Uninstall restores the original hooks. Install Git LFS first so prek
  // chains it when it writes fresh shims with the current binary path.
  execFileSync(process.execPath, [prek, "uninstall", ...flags], options);
  try {
    execFileSync("git", ["lfs", "install", "--local"], options);
  } finally {
    execFileSync(process.execPath, [prek, "install", ...flags], options);
  }
}

/** Avoid repeated dsymutil runs on macOS while keeping user and project settings. */
export function setupKache(cwd = process.cwd(), platform = process.platform) {
  if (platform !== "darwin") return;
  try {
    writeFileSync(
      join(cwd, ".kache.toml"),
      "inherit = true\n\n[cache]\ncache_executables = false\n",
      { flag: "wx" },
    );
  } catch (error) {
    if (error.code !== "EEXIST") throw error;
  }
}

/** Fetch tracked assets even on machines without global Git LFS filters. */
export function pullAssets({ cwd, env } = {}) {
  // Without filters, pull can succeed while leaving pointers in the worktree.
  // Install hooks separately so existing prek hooks survive repeat runs.
  const options = { cwd, env, stdio: "inherit" };
  execFileSync("git", ["lfs", "install", "--local", "--skip-repo"], options);
  execFileSync("git", ["lfs", "pull"], options);
}

/** Prepare a checkout without replacing an existing developer environment. */
function setupCheckout(skipWasm) {
  pullAssets();
  execFileSync("rustup", ["toolchain", "install"], { stdio: "inherit" });
  pnpm("install", "--frozen-lockfile");
  installHooks();
  setupKache();
  pnpm("run", "setup:tools");
  if (!existsSync(".env")) pnpm("run", "setup:env");
  pnpm("run", "typeshare");
  if (!skipWasm) pnpm("run", "wasm", "--dev");
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  if (args.some((arg) => arg !== "--skip-wasm") || !process.env.npm_execpath) {
    console.error("Usage: pnpm run setup [--skip-wasm]");
    process.exit(2);
  }
  setupCheckout(args.includes("--skip-wasm"));
}
