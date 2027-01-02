#!/usr/bin/env node
// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { readFile, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { nightfallTestDataDir } from "./nightfall-test-data-dir.mjs";
import { sharedBrowsersPath } from "./playwright-path.mjs";
import { readEnvMap, resolveMainWorktree } from "./worktree-data-dir.mjs";

/** Backend port for a checkout set up without `--port`, matching the web UI default. */
const DEFAULT_PORT = 3030;

/**
 * Chooses the backend port to write. An explicit `--port=<n>` wins. Without
 * one, the primary checkout keeps the port its own `.env` already has, and a
 * fresh clone gets DEFAULT_PORT. A secondary worktree must be given `--port`:
 * its Worktrunk hook passes one picked by `allocate-worktree-port.mjs`, so this
 * script never looks at other worktrees. Any inherited NIGHTFALL_PORT
 * environment variable is ignored, so a launcher that loaded another
 * checkout's `.env` can't hand its port on.
 */
export function resolvePort(argv, existingPort, { secondary = false } = {}) {
  const flag = argv.find((arg) => arg.startsWith("--port="));
  if (flag !== undefined) {
    const raw = flag.slice("--port=".length).trim();
    const port = Number(raw);
    if (!raw || !Number.isInteger(port) || port < 1 || port > 65_535) {
      throw new Error(`--port needs a TCP port number, got "${raw}"`);
    }
    return port;
  }
  if (secondary) {
    throw new Error(
      "A secondary worktree needs --port so it can't collide with another worktree; run `wt hook pre-start setup-env` instead",
    );
  }
  const existing = Number.parseInt(existingPort ?? "", 10);
  return Number.isFinite(existing) ? existing : DEFAULT_PORT;
}

const ASSIGNMENT_KEY = /^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=/u;

/**
 * Preserves inherited dotenv text while applying worktree-specific overrides.
 *
 * An overridden key keeps the position of its first assignment in the seed,
 * later assignments of that key are dropped, and keys absent from the seed are
 * appended, so rerunning setup never accumulates duplicate keys.
 */
export function buildEnvLines({ port, projectRoot, mainWorktree, seed = "" }) {
  const overrides = new Map([
    ["NIGHTFALL_PORT", String(port)],
    ["PLAYWRIGHT_BROWSERS_PATH", sharedBrowsersPath],
  ]);

  if (mainWorktree && mainWorktree !== projectRoot) {
    overrides.set("NIGHTFALL_DATA_DIR", nightfallTestDataDir(projectRoot));
    overrides.set(
      "NIGHTFALL_SHOWFILES_DIR",
      join(nightfallTestDataDir(projectRoot), "shows"),
    );
    overrides.set("NIGHTFALL_OUTPUT_SACN_ENABLED", "false");
    overrides.set("NIGHTFALL_OUTPUT_ARTNET", "false");
    overrides.set("NIGHTFALL_INPUT_SACN_ENABLED", "false");
    overrides.set("NIGHTFALL_INPUT_ARTNET", "false");
  }

  const written = new Set();
  const envLines = [];
  for (const line of seed ? seed.trimEnd().split(/\r?\n/u) : []) {
    const key = line.match(ASSIGNMENT_KEY)?.[1];
    if (!key || !overrides.has(key)) {
      envLines.push(line);
    } else if (!written.has(key)) {
      envLines.push(`${key}=${overrides.get(key)}`);
      written.add(key);
    }
  }
  for (const [key, value] of overrides) {
    if (!written.has(key)) envLines.push(`${key}=${value}`);
  }

  return envLines;
}

/**
 * Writes the checkout's `.env` from the main worktree's, with this checkout's
 * port and per-worktree overrides applied.
 */
async function main() {
  const scriptDir = dirname(fileURLToPath(import.meta.url));
  const projectRoot = dirname(scriptDir);
  const envFile = join(projectRoot, ".env");
  const mainWorktree = await resolveMainWorktree(projectRoot);
  let seed = "";
  try {
    seed = await readFile(join(mainWorktree || projectRoot, ".env"), "utf8");
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }

  const port = resolvePort(
    process.argv.slice(2),
    (await readEnvMap(envFile)).NIGHTFALL_PORT,
    { secondary: Boolean(mainWorktree) && mainWorktree !== projectRoot },
  );
  const envLines = buildEnvLines({ port, projectRoot, mainWorktree, seed });

  await writeFile(envFile, `${envLines.join("\n")}\n`, "utf8");
  process.stdout.write(
    `OK: Generated ${envFile} with NIGHTFALL_PORT=${port}\n`,
  );
}

if (import.meta.main) {
  main().catch((error) => {
    const message = error instanceof Error ? error.message : String(error);
    process.stderr.write(`${message}\n`);
    process.exit(1);
  });
}
