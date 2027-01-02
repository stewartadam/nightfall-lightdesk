// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import {
  clonePlaywrightDataDir,
  nightfallDataDirForTestProcess,
  playwrightSeedDataAvailable,
  preparePlaywrightDataDir,
  sanitizePlaywrightShowfile,
} from "./nightfall-test-data-dir.mjs";
import {
  createLibraryShowSync,
  libraryShowSync,
  readSavedShowfileJsonSync,
  showfileRevisionsSync,
  writeShowfileRevisionSync,
} from "./showfile-storage.mjs";
import { defaultNightfallDataDir } from "./worktree-data-dir.mjs";

/** Repository seed showfile the run seed falls back to when the source lacks seed showfiles. */
const REPOSITORY_SEED_SHOWFILE = new URL(
  "../crates/app-runtime/tests/data/procedural-showfile-parse-data.json",
  import.meta.url,
);

/** Asserts both seed showfiles in a run data root hold the repository seed showfile. */
function assertRepositorySeedShowfiles(runDataDir) {
  const expected = readFileSync(REPOSITORY_SEED_SHOWFILE, "utf8");
  for (const name of [
    "shows/default.nightfall-show",
    "shows/sample.nightfall-show",
  ]) {
    assert.equal(readSavedShowfileJsonSync(join(runDataDir, name)), expected);
  }
}

/** Show data of a seed show that still enables every physical transport. */
const SEED_SHOW_JSON = JSON.stringify({
  settings: {
    network_input_enabled: true,
    network_output_enabled: true,
    usb_output_enabled: true,
  },
});

/** UUID seed folders keep the same identities across sanitized and per-test clones. */
test("Playwright copies migrated shows and their default selection", () => {
  const root = mkdtempSync(join(tmpdir(), "nightfall-seed-id-"));
  try {
    mkdirSync(join(root, "shows"));
    const seed = readFileSync(REPOSITORY_SEED_SHOWFILE, "utf8");
    for (const name of ["default", "sample", "other"])
      writeShowfileRevisionSync(createLibraryShowSync(root, name), seed);
    const { id } = JSON.parse(
      readFileSync(
        join(libraryShowSync(root, "default"), "manifest.json"),
        "utf8",
      ),
    );
    writeFileSync(
      join(root, "shows", "library.json"),
      JSON.stringify({ format_version: 1, default: id }),
    );
    const { runDataDir } = preparePlaywrightDataDir(root);
    try {
      assert.equal(playwrightSeedDataAvailable(runDataDir), true);
      assert.equal(
        libraryShowSync(runDataDir, "default"),
        join(runDataDir, "shows", `${id}.nightfall-show`),
      );
      assert.throws(() => libraryShowSync(runDataDir, "other"));
    } finally {
      rmSync(runDataDir, { recursive: true, force: true });
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

/** Writes a small file beneath the requested seed directory. */
function writeSeedFile(root, relativeDirectory, filename = "seed.txt") {
  const directory = join(root, relativeDirectory);
  mkdirSync(directory, { recursive: true });
  writeFileSync(join(directory, filename), relativeDirectory, "utf8");
}

/** Saves a seed show that still enables every physical transport. */
function writeSeedShow(root, relativeDirectory) {
  return writeShowfileRevisionSync(
    join(root, relativeDirectory),
    SEED_SHOW_JSON,
  );
}

/** Reads the transport settings from the newest save of one copied test showfile. */
function readShowfileSettings(runDataDir, showfileName) {
  return JSON.parse(readSavedShowfileJsonSync(join(runDataDir, showfileName)))
    .settings;
}

/** Verifies a save written by the scripts has the folder name and manifest Nightfall expects. */
test("script-written saves follow the show folder layout", () => {
  const show = mkdtempSync(join(tmpdir(), "nightfall-show-layout-"));
  try {
    const first = writeShowfileRevisionSync(show, '{"cues":[]}');
    const second = writeShowfileRevisionSync(show, '{"cues":[1]}');
    const revisions = showfileRevisionsSync(show);
    assert.deepEqual(
      revisions.map((revision) => revision.id),
      [first, second],
    );
    for (const { id, manifest } of revisions) {
      assert.match(id, /^\d{8}T\d{6}Z-[0-9a-f]{8}$/u);
      assert.equal(manifest.container_version, 2);
      assert.match(manifest.snapshot_sha256, /^[0-9a-f]{64}$/u);
    }
    assert.deepEqual(
      revisions.map((revision) => revision.manifest.sequence),
      [1, 2],
    );
    assert.equal(readSavedShowfileJsonSync(show), '{"cues":[1]}');
    assert.equal(existsSync(join(show, "assets")), true);
  } finally {
    rmSync(show, { force: true, recursive: true });
  }
});

/** Verifies a sanitized seed show keeps its assets and can only open with transports off. */
test("sanitized seed shows keep one save with transports off", () => {
  const show = mkdtempSync(join(tmpdir(), "nightfall-seed-show-"));
  try {
    const assets = {
      "timeline-audio/a/track.mp3": {
        file: "audio/track-0a1b2c3d.mp3",
        sha256: "0",
      },
    };
    writeShowfileRevisionSync(show, SEED_SHOW_JSON);
    writeShowfileRevisionSync(show, SEED_SHOW_JSON, assets);
    writeSeedFile(show, "draft", "showfile.json");
    const stored = join(show, "assets", "timeline-audio", "track-0a1b2c3d.mp3");
    mkdirSync(dirname(stored), { recursive: true });
    writeFileSync(stored, "audio");

    sanitizePlaywrightShowfile(show);

    const revisions = showfileRevisionsSync(show);
    assert.equal(revisions.length, 1);
    assert.deepEqual(revisions[0].manifest.assets, assets);
    assert.deepEqual(readShowfileSettings(show, "."), {
      network_input_enabled: false,
      network_output_enabled: false,
      usb_output_enabled: false,
    });
    assert.equal(existsSync(join(show, "draft")), false);
    assert.equal(readFileSync(stored, "utf8"), "audio");
  } finally {
    rmSync(show, { force: true, recursive: true });
  }
});

/** Verifies test clones stay isolated from their sanitized run seed. */
test("Playwright test data clones preserve the run seed", () => {
  const fixtureRoot = mkdtempSync(join(tmpdir(), "nightfall-seed-test-"));
  let runSeedDataDir;
  let testDataDir;
  try {
    writeSeedShow(fixtureRoot, "shows/default.nightfall-show");
    writeSeedShow(fixtureRoot, "shows/sample.nightfall-show");
    ({ runDataDir: runSeedDataDir } = preparePlaywrightDataDir(fixtureRoot));
    ({ runDataDir: testDataDir } = clonePlaywrightDataDir(runSeedDataDir));

    const defaultShow = "shows/default.nightfall-show";
    assert.deepEqual(
      readShowfileSettings(testDataDir, "shows/default.nightfall-show"),
      {
        network_input_enabled: false,
        network_output_enabled: false,
        usb_output_enabled: false,
      },
    );
    writeShowfileRevisionSync(join(testDataDir, defaultShow), '{"mutated":1}');
    assert.equal(
      showfileRevisionsSync(join(runSeedDataDir, defaultShow)).length,
      1,
    );
  } finally {
    if (testDataDir) rmSync(testDataDir, { force: true, recursive: true });
    if (runSeedDataDir) {
      rmSync(runSeedDataDir, { force: true, recursive: true });
    }
    rmSync(fixtureRoot, { force: true, recursive: true });
  }
});

/** Verifies an exported data directory overrides worktree dotenv configuration. */
test("exported Nightfall data directory overrides worktree dotenv", async () => {
  const worktreeRoot = mkdtempSync(join(tmpdir(), "nightfall-worktree-test-"));
  try {
    writeFileSync(
      join(worktreeRoot, ".env"),
      "NIGHTFALL_DATA_DIR=dotenv-data\n",
      "utf8",
    );

    assert.equal(
      await nightfallDataDirForTestProcess(worktreeRoot, {
        NIGHTFALL_DATA_DIR: "exported-data",
      }),
      join(worktreeRoot, "exported-data"),
    );
  } finally {
    rmSync(worktreeRoot, { force: true, recursive: true });
  }
});

/** Verifies worktree dotenv configuration supplies the Playwright seed root. */
test("worktree dotenv supplies the Nightfall data directory", async () => {
  const worktreeRoot = mkdtempSync(join(tmpdir(), "nightfall-worktree-test-"));
  try {
    writeFileSync(
      join(worktreeRoot, ".env"),
      "NIGHTFALL_DATA_DIR=dotenv-data\n",
      "utf8",
    );

    assert.equal(
      await nightfallDataDirForTestProcess(worktreeRoot, {}),
      join(worktreeRoot, "dotenv-data"),
    );
  } finally {
    rmSync(worktreeRoot, { force: true, recursive: true });
  }
});

/** Verifies missing configuration falls back to the platform application root. */
test("missing data directory configuration uses the platform root", async () => {
  const worktreeRoot = mkdtempSync(join(tmpdir(), "nightfall-worktree-test-"));
  try {
    const env = { HOME: worktreeRoot, USERPROFILE: worktreeRoot };
    assert.equal(
      await nightfallDataDirForTestProcess(worktreeRoot, env),
      defaultNightfallDataDir(env),
    );
  } finally {
    rmSync(worktreeRoot, { force: true, recursive: true });
  }
});

/** Verifies Playwright copies stable seed entries without transient run state. */
test("Playwright data roots contain only stable seed entries", () => {
  const fixtureRoot = mkdtempSync(join(tmpdir(), "nightfall-seed-test-"));
  let runDataDir;
  try {
    writeSeedShow(fixtureRoot, "shows/default.nightfall-show");
    writeSeedShow(fixtureRoot, "shows/sample.nightfall-show");
    writeSeedFile(fixtureRoot, "fixtures");
    writeSeedFile(fixtureRoot, "fx-modules");
    writeSeedFile(fixtureRoot, "objects");
    writeSeedFile(fixtureRoot, "shows/default.nightfall-show/draft");
    writeSeedFile(fixtureRoot, "shows/trash/default-123");
    writeSeedShow(fixtureRoot, "shows/test-created.nightfall-show");

    assert.equal(playwrightSeedDataAvailable(fixtureRoot), true);
    ({ runDataDir } = preparePlaywrightDataDir(fixtureRoot));

    assert.equal(
      existsSync(join(runDataDir, "shows/default.nightfall-show")),
      true,
    );
    assert.equal(
      existsSync(join(runDataDir, "shows/sample.nightfall-show")),
      true,
    );
    assert.equal(existsSync(join(runDataDir, "fixtures")), true);
    assert.equal(existsSync(join(runDataDir, "fx-modules")), true);
    assert.equal(existsSync(join(runDataDir, "objects")), true);
    assert.deepEqual(
      readShowfileSettings(runDataDir, "shows/default.nightfall-show"),
      {
        network_input_enabled: false,
        network_output_enabled: false,
        usb_output_enabled: false,
      },
    );
    assert.deepEqual(
      readShowfileSettings(runDataDir, "shows/sample.nightfall-show"),
      {
        network_input_enabled: false,
        network_output_enabled: false,
        usb_output_enabled: false,
      },
    );
    assert.equal(
      existsSync(join(runDataDir, "shows/default.nightfall-show/draft")),
      false,
    );
    assert.equal(existsSync(join(runDataDir, "shows/trash")), false);
    assert.equal(
      existsSync(join(runDataDir, "shows/test-created.nightfall-show")),
      false,
    );
  } finally {
    if (runDataDir) rmSync(runDataDir, { force: true, recursive: true });
    rmSync(fixtureRoot, { force: true, recursive: true });
  }
});

/** Verifies a source without saved showfiles gets the repository seed showfile instead. */
test("missing Playwright seed falls back to the repository showfile", () => {
  const fixtureRoot = mkdtempSync(join(tmpdir(), "nightfall-seed-test-"));
  let runDataDir;
  try {
    const missingSeedRoot = join(fixtureRoot, "missing");
    assert.equal(playwrightSeedDataAvailable(missingSeedRoot), false);

    const prepared = preparePlaywrightDataDir(missingSeedRoot, fixtureRoot);
    runDataDir = prepared.runDataDir;

    assert.equal(prepared.seedDataAvailable, true);
    assertRepositorySeedShowfiles(runDataDir);
  } finally {
    if (runDataDir) rmSync(runDataDir, { force: true, recursive: true });
    rmSync(fixtureRoot, { force: true, recursive: true });
  }
});

/** Verifies an incomplete source is replaced by the repository seed rather than copied. */
test("incomplete Playwright seed falls back to the repository showfile", () => {
  const fixtureRoot = mkdtempSync(join(tmpdir(), "nightfall-seed-test-"));
  let runDataDir;
  try {
    writeSeedShow(fixtureRoot, "shows/default.nightfall-show");
    mkdirSync(join(fixtureRoot, "shows/sample.nightfall-show"));
    assert.equal(playwrightSeedDataAvailable(fixtureRoot), false);

    const prepared = preparePlaywrightDataDir(fixtureRoot, fixtureRoot);
    runDataDir = prepared.runDataDir;

    assert.equal(prepared.seedDataAvailable, true);
    assertRepositorySeedShowfiles(runDataDir);
  } finally {
    if (runDataDir) rmSync(runDataDir, { force: true, recursive: true });
    rmSync(fixtureRoot, { force: true, recursive: true });
  }
});

/** Verifies an empty test seed stays empty so the backend bootstraps sample data. */
test("empty Playwright test seeds clone to an empty root", () => {
  const fixtureRoot = mkdtempSync(join(tmpdir(), "nightfall-seed-test-"));
  let testDataDir;
  try {
    const cloned = clonePlaywrightDataDir(fixtureRoot, fixtureRoot);
    testDataDir = cloned.runDataDir;

    assert.equal(cloned.seedDataAvailable, false);
    assert.equal(playwrightSeedDataAvailable(testDataDir), false);
  } finally {
    if (testDataDir) rmSync(testDataDir, { force: true, recursive: true });
    rmSync(fixtureRoot, { force: true, recursive: true });
  }
});
