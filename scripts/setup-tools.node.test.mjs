// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import { test } from "node:test";
import { readCargoTools } from "./cargo-tools.mjs";
import { readOptionalTools } from "./optional-tools.mjs";
import { installPlan, probeVersion } from "./setup-tools.mjs";

/** Checks that the checked-in manifest pins every tool CI and the docs refer to. */
test("the manifest pins every Cargo tool with an exact version", () => {
  assert.deepEqual(Object.keys(readCargoTools()).sort(), [
    "cargo-about",
    "cargo-hakari",
    "cargo-nextest",
    "cargo-shear",
    "mdbook",
    "typeshare-cli",
    "wasm-pack",
    "worktrunk",
  ]);
  assert.throws(() => readCargoTools('{"mdbook": "0.5"}'), /exact version/);
});

/** Checks that versions come from the binary on PATH, and a missing tool reads as absent. */
test("installed versions come from the tool's own --version output", () => {
  /** Answer version probes as fixed command output. */
  const run = (command, args) =>
    ({
      "mdbook --version": { status: 0, stdout: "mdbook v0.5.4\n" },
      "wt --version": { status: 0, stdout: "wt v0.86.0\n" },
      "cargo nextest --version": {
        status: 0,
        stdout: "cargo-nextest 0.9.146 (abc 2026-01-01)\nrelease: 0.9.146\n",
      },
    })[`${command} ${args.join(" ")}`] ?? { status: 1, stdout: "" };
  assert.equal(probeVersion("mdbook", run), "0.5.4");
  assert.equal(probeVersion("worktrunk", run), "0.86.0");
  assert.equal(probeVersion("cargo-nextest", run), "0.9.146");
  assert.equal(probeVersion("typeshare-cli", run), undefined);
});

/**
 * Checks that only missing or mismatched tools are installed, with binstall when available, that
 * source builds enable the features a tool's binary needs, and that naming an unpinned tool fails
 * instead of installing nothing.
 */
test("the install plan covers only tools off their pin", () => {
  const tools = { mdbook: "0.5.4", "typeshare-cli": "1.13.3" };
  const installed = new Map([
    ["mdbook", "0.4.49"],
    ["typeshare-cli", "1.13.3"],
  ]);
  assert.deepEqual(installPlan(tools, installed), [
    {
      name: "mdbook",
      command: "cargo",
      args: ["install", "--force", "--locked", "mdbook", "--version", "0.5.4"],
    },
  ]);
  assert.deepEqual(
    installPlan(tools, new Map(), { binstall: true, only: ["typeshare-cli"] }),
    [
      {
        name: "typeshare-cli",
        command: "cargo",
        args: [
          "binstall",
          "--no-confirm",
          "--force",
          "--locked",
          "typeshare-cli@1.13.3",
        ],
      },
    ],
  );
  assert.deepEqual(
    installPlan({ "cargo-about": "0.9.3" }, new Map())[0].args.slice(-2),
    ["--features", "cli"],
  );
  assert.throws(
    () => installPlan(tools, installed, { only: ["cargo-udeps"] }),
    /Not pinned/,
  );
});

/**
 * Checks that pnpm installs bd at its pin with permission to fetch the binary only
 * when requested, and that a pin without a known package is rejected.
 */
test("optional tools install only when named", () => {
  const tools = { mdbook: "0.5.4" };
  const optional = { bd: "1.4.2" };
  const installed = new Map([["mdbook", "0.5.4"]]);
  assert.deepEqual(installPlan(tools, installed, { optional }), []);
  assert.deepEqual(installPlan(tools, installed, { optional, only: ["bd"] }), [
    {
      name: "bd",
      command: "pnpm",
      args: ["add", "--global", "--allow-build=@beads/bd", "@beads/bd@1.4.2"],
    },
  ]);
  assert.deepEqual(
    installPlan(tools, new Map([["bd", "1.4.2"]]), { optional, only: ["bd"] }),
    [],
  );
  assert.deepEqual(Object.keys(readOptionalTools()), ["bd"]);
  assert.throws(() => readOptionalTools('{"dolt": "2.7.2"}'), /No npm package/);
  assert.throws(() => readOptionalTools('{"bd": "1.4"}'), /exact version/);
});

/** Checks that bd reports its version through its `version` subcommand. */
test("the bd version comes from its version subcommand", () => {
  /** Answer the bd version probe as fixed command output. */
  const run = (command, args) =>
    `${command} ${args.join(" ")}` === "bd version"
      ? { status: 0, stdout: "bd version 1.4.2 (581c4b783)\n" }
      : { status: 1, stdout: "" };
  assert.equal(probeVersion("bd", run), "1.4.2");
});
