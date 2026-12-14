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
import { fileURLToPath } from "node:url";
import {
  cliSidecar,
  combinedDesktopNotices,
  desktopArtifactPlan,
  desktopDebugSymbols,
  desktopReleasePolicy,
  desktopTargets,
} from "./desktop-artifacts.mjs";

/** Branch builds, pull requests and manual runs never gain release-publication permission. */
test("only an exact version-tag push publishes a release", () => {
  for (const [event, ref] of [
    ["push", "refs/heads/main"],
    ["pull_request", "refs/pull/1/merge"],
    ["workflow_dispatch", "refs/tags/v0.1.0"],
  ]) {
    assert.equal(
      desktopReleasePolicy("0.1.0", "0.1.0", event, ref).publish,
      false,
    );
  }
  assert.deepEqual(
    desktopReleasePolicy("0.1.0", "0.1.0", "push", "refs/tags/v0.1.0"),
    { version: "0.1.0", publish: true, prerelease: false },
  );
  assert.equal(
    desktopReleasePolicy(
      "0.2.0-beta.1",
      "0.2.0-beta.1",
      "push",
      "refs/tags/v0.2.0-beta.1",
    ).prerelease,
    true,
  );
});

/** Version mismatches fail before publishing mislabeled installers. */
test("rejects mismatched or unsafe release versions", () => {
  assert.throws(
    () => desktopReleasePolicy("0.1.0", "0.2.0", "push", "refs/tags/v0.1.0"),
    /differs/,
  );
  assert.throws(
    () => desktopReleasePolicy("0.1.0", "0.1.0", "push", "refs/tags/v0.2.0"),
    /Release tag/,
  );
  assert.throws(
    () =>
      desktopReleasePolicy(
        "../installer",
        "../installer",
        "push",
        "refs/heads/main",
      ),
    /semantic version/,
  );
});

/** All platform installers get distinct filenames while Linux retains every distribution format. */
test("stages the complete matrix without filename collisions", () => {
  const names = [];
  for (const platform of desktopTargets) {
    const paths = platform.extensions.map((ext) => `/build/Nightfall${ext}`);
    const plan = desktopArtifactPlan(platform.target, "0.1.0", [
      ...paths,
      "/build/Nightfall.app",
    ]);
    assert.equal(plan.length, platform.extensions.length);
    names.push(...plan.map((artifact) => artifact.filename));
  }
  assert.equal(names.length, 5);
  assert.equal(new Set(names).size, 5);
});

/** Every release target names the debug symbols its build leaves beside the executable. */
test("locates each target's debug symbols in its release build", () => {
  const symbols = desktopTargets.map(({ target }) =>
    desktopDebugSymbols(target, "/target"),
  );
  assert.deepEqual(
    symbols.map(({ symbols }) => symbols),
    [
      "/target/aarch64-apple-darwin/release/nightfall-app.dSYM",
      "/target/x86_64-pc-windows-msvc/release/nightfall_app.pdb",
      "/target/x86_64-unknown-linux-gnu/release/nightfall-app.debug",
    ],
  );
  assert.deepEqual(
    symbols.map(({ split }) => split),
    [false, false, true],
  );
  assert.throws(() => desktopDebugSymbols("wasm32-unknown-unknown", "/target"));
});

/**
 * Every packaged target bundles the command-line tool under the name Tauri's externalBin
 * lookup expects, from the same build profile as the app, and only Linux strips its copy.
 */
test("places each target's command-line tool where Tauri bundles sidecars", () => {
  const sidecars = desktopTargets.map(({ target }) =>
    cliSidecar(target, "/target"),
  );
  assert.deepEqual(
    sidecars.map(({ executable }) => executable),
    [
      "/target/aarch64-apple-darwin/release/nightfall-cli",
      "/target/x86_64-pc-windows-msvc/release/nightfall-cli.exe",
      "/target/x86_64-unknown-linux-gnu/release/nightfall-cli",
    ],
  );
  const binaries = fileURLToPath(
    new URL("../desktop/app-tauri/binaries/", import.meta.url),
  );
  assert.deepEqual(
    sidecars.map(({ sidecar }) => sidecar),
    [
      join(binaries, "nightfall-cli-aarch64-apple-darwin"),
      join(binaries, "nightfall-cli-x86_64-pc-windows-msvc.exe"),
      join(binaries, "nightfall-cli-x86_64-unknown-linux-gnu"),
    ],
  );
  assert.deepEqual(
    sidecars.map(({ stripDebugInfo }) => stripDebugInfo),
    [false, false, true],
  );
  const debug = cliSidecar("x86_64-unknown-linux-gnu", "/target", true);
  assert.equal(
    debug.executable,
    "/target/x86_64-unknown-linux-gnu/debug/nightfall-cli",
  );
  assert.equal(debug.stripDebugInfo, false);
});

/** The packaging config bundles the tool that the sidecar build step writes. */
test("packaging config bundles the command-line tool sidecar", () => {
  const config = JSON.parse(
    readFileSync(
      new URL("../desktop/app-tauri/tauri.ci.conf.json", import.meta.url),
      "utf8",
    ),
  );
  assert.deepEqual(config.bundle.externalBin, ["binaries/nightfall-cli"]);
  assert.match(config.build.beforeBuildCommand.script, /build-cli-sidecar/);
});

/** Missing or ambiguous build outputs prevent partial installers from reaching a release. */
test("rejects incomplete and ambiguous installer sets", () => {
  assert.throws(
    () =>
      desktopArtifactPlan("x86_64-unknown-linux-gnu", "0.1.0", [
        "/build/Nightfall.deb",
        "/build/Nightfall.AppImage",
      ]),
    /rpm/,
  );
  assert.throws(
    () =>
      desktopArtifactPlan("aarch64-apple-darwin", "0.1.0", [
        "one.dmg",
        "two.dmg",
      ]),
    /found 2/,
  );
  assert.throws(
    () => desktopArtifactPlan("unknown", "0.1.0", []),
    /Unknown desktop target/,
  );
});

/** The Actions output contract stages actual installer bytes under their published filename. */
test("stages an installer from the Tauri JSON output", () => {
  const directory = mkdtempSync(join(tmpdir(), "nightfall-desktop-artifacts-"));
  try {
    mkdirSync(join(directory, "desktop/app-tauri"), { recursive: true });
    writeFileSync(
      join(directory, "desktop/app-tauri/tauri.conf.json"),
      JSON.stringify({ version: "0.1.0" }),
    );
    const installer = join(directory, "Nightfall.dmg");
    writeFileSync(installer, "installer bytes");
    mkdirSync(join(directory, "webui/dist/notices"), { recursive: true });
    writeFileSync(
      join(directory, "webui/dist/notices/THIRD-PARTY-NOTICES.json"),
      JSON.stringify({ distribution: "Desktop — aarch64-apple-darwin" }),
    );
    writeFileSync(
      join(directory, "webui/dist/notices/THIRD-PARTY-NOTICES.txt"),
      "license bytes",
    );
    execFileSync(
      process.execPath,
      [
        fileURLToPath(new URL("./desktop-artifacts.mjs", import.meta.url)),
        "stage",
      ],
      {
        cwd: directory,
        env: {
          ...process.env,
          DESKTOP_TARGET: "aarch64-apple-darwin",
          TAURI_ARTIFACT_PATHS: JSON.stringify([installer]),
        },
      },
    );
    assert.equal(
      readFileSync(
        join(
          directory,
          "desktop-artifacts/nightfall-v0.1.0-aarch64-apple-darwin.dmg",
        ),
        "utf8",
      ),
      "installer bytes",
    );
    assert.equal(
      JSON.parse(
        readFileSync(
          join(
            directory,
            "desktop-artifacts/notices-aarch64-apple-darwin.json",
          ),
          "utf8",
        ),
      ).distribution,
      "Desktop — aarch64-apple-darwin",
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

/** Produce a complete matrix fixture with one shared package and a platform-specific text variant. */
function noticeDocuments() {
  return desktopTargets.map(({ target }, index) => ({
    schemaVersion: 1,
    distribution: `Desktop — ${target}`,
    entries: [
      {
        name: "example",
        version: "1.0.0",
        license: "MIT",
        source: "https://example.com",
        text: index === 2 ? "Linux attribution" : "Shared attribution",
      },
    ],
  }));
}

/** Aggregation preserves legal variants while collapsing shared entries deterministically. */
test("combines platform inventories without dropping distinct notices", () => {
  const documents = noticeDocuments();
  const combined = combinedDesktopNotices(documents);
  assert.equal(combined.entries.length, 2);
  const shared = combined.entries.find(({ text }) =>
    text.includes("Shared attribution"),
  );
  assert.match(shared.text, /aarch64-apple-darwin/);
  assert.match(shared.text, /x86_64-pc-windows-msvc/);
  assert.doesNotMatch(shared.text, /x86_64-unknown-linux-gnu/);
  assert.deepEqual(combinedDesktopNotices(documents.toReversed()), combined);
  documents[2].entries.push({ ...documents[0].entries[0], version: "2.0.0" });
  documents[2].entries.push({
    ...documents[0].entries[0],
    source: "https://other.example.com",
  });
  documents[2].entries.push({
    ...documents[0].entries[0],
    license: "BSD-3-Clause",
  });
  assert.equal(combinedDesktopNotices(documents).entries.length, 5);
});

/** Partial or malformed inventories must fail instead of publishing incomplete release notices. */
test("requires a complete valid desktop notice matrix", () => {
  assert.throws(
    () => combinedDesktopNotices(noticeDocuments().slice(1)),
    /Missing notice targets/,
  );
  const documents = noticeDocuments();
  assert.throws(
    () => combinedDesktopNotices([...documents, documents[0]]),
    /duplicate notice target/,
  );
  documents[0].schemaVersion = 2;
  assert.throws(
    () => combinedDesktopNotices(documents),
    /Invalid notice inventory/,
  );
  documents[0].schemaVersion = 1;
  documents[0].entries[0].text = "";
  assert.throws(
    () => combinedDesktopNotices(documents),
    /Incomplete notice entry/,
  );
});

/** The aggregation CLI writes a distinctly named release asset containing every platform's notices. */
test("writes a single combined release notice", () => {
  const directory = mkdtempSync(join(tmpdir(), "nightfall-combined-notices-"));
  try {
    mkdirSync(join(directory, "desktop/app-tauri"), { recursive: true });
    writeFileSync(
      join(directory, "desktop/app-tauri/tauri.conf.json"),
      JSON.stringify({ version: "0.1.0" }),
    );
    mkdirSync(join(directory, "desktop-notices"));
    for (const document of noticeDocuments()) {
      const target = document.distribution.replace("Desktop — ", "");
      writeFileSync(
        join(directory, "desktop-notices", `notices-${target}.json`),
        JSON.stringify(document),
      );
    }
    execFileSync(
      process.execPath,
      [
        fileURLToPath(new URL("./desktop-artifacts.mjs", import.meta.url)),
        "combine-notices",
      ],
      { cwd: directory },
    );
    const text = readFileSync(
      join(directory, "release-notices/THIRD-PARTY-NOTICES-v0.1.0.txt"),
      "utf8",
    );
    assert.match(text, /Shared attribution/);
    assert.match(text, /Linux attribution/);
    for (const { target } of desktopTargets) assert.ok(text.includes(target));
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
