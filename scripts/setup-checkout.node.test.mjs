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
import { pullAssets } from "./setup-checkout.mjs";

/** A first pull must replace pointers even when Git LFS has never installed its filters. */
test("checkout materializes cached LFS assets without replacing existing hooks", (t) => {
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
