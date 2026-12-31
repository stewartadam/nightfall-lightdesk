// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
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
  const hooks = execFileSync("git", ["rev-parse", "--git-path", "hooks"], {
    cwd,
    env,
    encoding: "utf8",
  }).trim();
  const types = [
    "pre-commit",
    "commit-msg",
    "pre-push",
    "post-merge",
    "post-rewrite",
  ];
  const flags = types.flatMap((type) => ["-t", type]);
  const hasLfs = ["pre-push", "pre-push.legacy"].some((name) => {
    const path = resolve(cwd, hooks, name);
    return (
      existsSync(path) &&
      readFileSync(path, "utf8").includes("git lfs pre-push")
    );
  });
  if (!hasLfs) {
    execFileSync(process.execPath, [prek, "uninstall", ...flags], options);
    execFileSync("git", ["lfs", "install", "--local"], options);
  }
  // Existing shims can point at an old version. A normal install refreshes
  // their binary paths and leaves the .legacy hooks in place.
  execFileSync(process.execPath, [prek, "install", ...flags], options);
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
  pnpm("run", "setup:tools");
  if (!existsSync(".env")) {
    execFileSync(process.execPath, ["scripts/setup-env.mjs"], {
      stdio: "inherit",
    });
  }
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
