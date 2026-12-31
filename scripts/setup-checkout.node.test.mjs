// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { installHooks, pullAssets, setupKache } from "./setup-checkout.mjs";

/** Isolate hook installation from the repository running the test. */
function checkout(t) {
  const cwd = mkdtempSync(join(tmpdir(), "nightfall-checkout-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const env = { ...process.env };
  for (const key of Object.keys(env)) {
    if (key.startsWith("GIT_")) delete env[key];
  }
  env.GIT_CONFIG_GLOBAL = join(cwd, "empty-config");
  env.GIT_CONFIG_NOSYSTEM = "1";
  /** Keep the fixture independent of the caller's repository and signing settings. */
  const git = (args, input) => execFileSync("git", args, { cwd, env, input });
  git(["init", "--quiet"]);
  return { cwd, env, git };
}

/** A first pull must replace pointers even when Git LFS has never installed its filters. */
test("checkout materializes cached LFS assets without replacing existing hooks", (t) => {
  const { cwd, env, git } = checkout(t);
  writeFileSync(join(cwd, ".gitattributes"), "*.bin filter=lfs -text\n");
  const asset = join(cwd, "sample.bin");
  writeFileSync(asset, git(["lfs", "clean", "sample.bin"], "sample data"));
  git(["add", ".gitattributes", "sample.bin"]);
  git([
    "-c",
    "user.name=Test",
    "-c",
    "user.email=test@example.org",
    "commit",
    "-s",
    "-m",
    "fixture",
  ]);
  const hooks = join(cwd, ".git", "hooks");
  mkdirSync(hooks, { recursive: true });
  const hook = join(hooks, "pre-push");
  writeFileSync(hook, "existing hook");
  assert.match(readFileSync(asset, "utf8"), /^version https:/);
  pullAssets({ cwd, env });
  assert.equal(readFileSync(asset, "utf8"), "sample data");
  assert.equal(readFileSync(hook, "utf8"), "existing hook");
});

/** Simulate a cached checkout after pnpm has removed an older prek binary. */
test("repeat setup refreshes all five stale hooks and keeps both Git LFS chains", (t) => {
  const { cwd, env, git } = checkout(t);
  writeFileSync(join(cwd, ".pre-commit-config.yaml"), "repos: []\n");
  git(["lfs", "install", "--local"]);
  const hooks = join(cwd, ".git", "hooks");
  /** Read the actual installed shim or chained hook for comparison. */
  const read = (name) => readFileSync(join(hooks, name), "utf8");
  const push = read("pre-push");
  const merge = read("post-merge");
  installHooks({ cwd, env });
  const originals = new Map();
  for (const name of [
    "pre-commit",
    "commit-msg",
    "pre-push",
    "post-merge",
    "post-rewrite",
  ]) {
    const shim = read(name);
    assert.match(shim, /^PREK=/m);
    originals.set(name, shim);
    writeFileSync(
      join(hooks, name),
      shim.replace(/^PREK=.*$/m, 'PREK="missing/prek@0.5.10/prek"'),
    );
  }
  installHooks({ cwd, env });
  for (const [name, shim] of originals) assert.equal(read(name), shim, name);
  assert.equal(read("pre-push.legacy"), push);
  assert.equal(read("post-merge.legacy"), merge);
});

/** Keep the macOS workaround local and never replace a contributor's config. */
test("kache defaults apply only to new macOS project configs", (t) => {
  const { cwd } = checkout(t);
  const config = join(cwd, ".kache.toml");
  setupKache(cwd, "linux");
  assert.throws(() => readFileSync(config), { code: "ENOENT" });
  setupKache(cwd, "darwin");
  assert.equal(
    readFileSync(config, "utf8"),
    "inherit = true\n\n[cache]\ncache_executables = false\n",
  );
  writeFileSync(config, "[cache]\nlocal_only = true\n");
  setupKache(cwd, "darwin");
  assert.equal(readFileSync(config, "utf8"), "[cache]\nlocal_only = true\n");
});
