// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { spawn } from "node:child_process";

// Bounds the fetch that looks for a remote branch, so an unreachable origin only delays creation.
const FETCH_TIMEOUT_MS = 30_000;

/**
 * @typedef {object} ProcessResult
 * @property {number} code Exit code, or 1 when the process ended on a signal.
 * @property {string} stdout
 * @property {string} stderr
 */

/**
 * @typedef {(command: string, args: string[], options: { cwd: string, timeoutMs?: number }) => Promise<ProcessResult>} ProcessRunner
 */

/**
 * @typedef {object} CreateWorktreeResult
 * @property {boolean} ok
 * @property {"created" | "existing" | undefined} action On success, whether a worktree
 *   was added or the branch already had one.
 * @property {"invalid" | "failed" | undefined} reason Why creation was refused.
 * @property {string} message One-line summary suited to a toast.
 * @property {string | undefined} branch Branch checked out in the worktree.
 * @property {string | undefined} path Worktree directory.
 * @property {string[]} details Output lines behind a failure.
 */

/**
 * Runs a command to completion without a shell and collects its output instead of
 * rejecting on a non-zero exit, so callers can classify refusals from the output.
 * A command still running after `timeoutMs` is terminated and reported as failed.
 *
 * @type {ProcessRunner}
 */
function runProcess(command, args, { cwd, timeoutMs }) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, {
      cwd,
      env: { ...process.env },
      stdio: ["ignore", "pipe", "pipe"],
      timeout: timeoutMs,
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => {
      stdout += String(chunk);
    });
    child.stderr.on("data", (chunk) => {
      stderr += String(chunk);
    });
    child.once("error", reject);
    child.once("close", (code, signal) => {
      const stopped =
        signal && timeoutMs
          ? `\n${command} did not finish within ${timeoutMs / 1000}s`
          : "";
      resolve({ code: code ?? 1, stdout, stderr: `${stderr}${stopped}` });
    });
  });
}

/** Returns the platform-specific Worktrunk executable name. */
function worktreeCommand() {
  return process.platform === "win32" ? "wt.exe" : "wt";
}

/** Runs Git in the given checkout and reports whether it exited successfully. */
async function gitSucceeds(run, root, args) {
  return (await run("git", ["-C", root, ...args], { cwd: root })).code === 0;
}

/**
 * Resolves origin's default branch (such as `origin/develop`) as the base for new
 * branches, or null when `origin/HEAD` is unset so Worktrunk uses its own default.
 */
async function remoteDefaultBranch(run, root) {
  const result = await run(
    "git",
    [
      "-C",
      root,
      "symbolic-ref",
      "--quiet",
      "--short",
      "refs/remotes/origin/HEAD",
    ],
    { cwd: root },
  );
  return result.code === 0 ? result.stdout.trim() || null : null;
}

/**
 * Reports whether the branch exists locally or on origin. Worktrunk checks out either
 * without `--create` (tracking origin's copy), while `--create` would refuse a local
 * branch and fork a remote one from the base instead. A branch missing locally is
 * fetched from origin first, so one pushed since the last fetch is found too; a failed
 * fetch (no such branch, or origin unreachable) just leaves the name as new.
 */
async function branchExists(run, root, branch) {
  const exists = (ref) =>
    gitSucceeds(run, root, ["show-ref", "--verify", "--quiet", ref]);
  if (await exists(`refs/heads/${branch}`)) return true;
  await run(
    "git",
    [
      "-C",
      root,
      "fetch",
      "--quiet",
      "--no-tags",
      "origin",
      `refs/heads/${branch}:refs/remotes/origin/${branch}`,
    ],
    { cwd: root, timeoutMs: FETCH_TIMEOUT_MS },
  );
  return exists(`refs/remotes/origin/${branch}`);
}

/**
 * Reads the summary Worktrunk prints with `--format json`: the last top-level JSON
 * object on stdout, or null when there is none. Worktrunk 0.82 pretty-prints it across
 * several lines while older releases print one line, so an object is taken to open on
 * a line starting with `{` and close on that same line or a later one starting with
 * `}`. Candidates are tried from the end, so later output wins and any lines printed
 * after the summary are ignored.
 */
export function parseSwitchOutput(stdout) {
  const lines = stdout.split("\n");
  for (let start = lines.length - 1; start >= 0; start -= 1) {
    if (!lines[start].startsWith("{")) continue;
    for (let end = start; end < lines.length; end += 1) {
      if (end > start && !lines[end].startsWith("}")) continue;
      try {
        return JSON.parse(lines.slice(start, end + 1).join("\n"));
      } catch {
        // Not a complete object yet; try the next closing line.
      }
    }
  }
  return null;
}

/** Builds the result for a Worktrunk run that failed, led by its last error line. */
function failed(result) {
  const lines = [result.stdout, result.stderr]
    .join("\n")
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);
  const errorLine = lines.findLast((line) => line.startsWith("✗"));
  return {
    ok: false,
    reason: "failed",
    message:
      errorLine?.replace(/^✗\s*/u, "") ??
      lines.at(-1) ??
      `wt switch exited with code ${result.code}`,
    details: lines,
  };
}

/**
 * Creates a worktree for a branch through `wt switch`, so Worktrunk's project hooks
 * (`.env`, dependencies, typeshare, then data seeding and builds in the background)
 * run exactly as they do for a worktree made in a terminal. Worktrunk picks the path
 * from its template.
 *
 * A branch that exists locally or on origin is checked out; any other name becomes
 * a new branch from origin's default branch. A branch that already has a worktree
 * resolves to that worktree with action "existing". Worktrunk validates the name,
 * and its refusals come back as results rather than errors.
 *
 * @param {object} options
 * @param {string} options.branch Branch to check out or create.
 * @param {string} options.root Checkout that runs Worktrunk.
 * @param {ProcessRunner} [options.run]
 * @returns {Promise<CreateWorktreeResult>}
 */
export async function createWorktree({ branch, root, run = runProcess }) {
  const name = branch.trim();
  // Worktrunk reads a leading dash as an option, and `--` would start --execute arguments.
  if (!name || name.startsWith("-")) {
    return {
      ok: false,
      reason: "invalid",
      message: name ? `Invalid branch name ${name}` : "Enter a branch name",
      details: [],
    };
  }

  const args = ["switch", "--yes", "--no-cd", "--format", "json"];
  if (!(await branchExists(run, root, name))) {
    args.push("--create");
    const base = await remoteDefaultBranch(run, root);
    if (base) args.push("--base", base);
  }
  args.push(name);

  let result;
  try {
    // No timeout: stopping `wt` mid-hook would orphan `pnpm install` and leave the
    // worktree half set up.
    result = await run(worktreeCommand(), args, { cwd: root });
  } catch (error) {
    return failed({
      code: 1,
      stdout: "",
      stderr: String(error?.message ?? error),
    });
  }
  const summary = result.code === 0 ? parseSwitchOutput(result.stdout) : null;
  if (!summary?.path) return failed(result);

  const existing = summary.action === "existing";
  return {
    ok: true,
    action: existing ? "existing" : "created",
    message: existing
      ? `${summary.branch ?? name} already has a worktree`
      : `Created ${summary.branch ?? name}`,
    branch: summary.branch ?? name,
    path: summary.path,
    details: [],
  };
}
