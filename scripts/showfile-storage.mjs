// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createHash, randomUUID } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { gunzipSync, gzipSync } from "node:zlib";

/** Resolve a test show's actual folder from its identity, rejecting ambiguous fixtures. */
export function libraryShowSync(dataDir, name) {
  const root = join(dataDir, "shows");
  const matches = readdirSync(root)
    .filter((folder) => folder.endsWith(".nightfall-show"))
    .map((folder) => join(root, folder))
    .filter((dir) => {
      const file = join(dir, "manifest.json");
      return (
        existsSync(file) && JSON.parse(readFileSync(file, "utf8")).name === name
      );
    });
  if (matches.length !== 1)
    throw new Error(`Expected one show named ${name}, found ${matches.length}`);
  return matches[0];
}

/** Allocate a library identity for a fixture seeded after host startup. */
export function createLibraryShowSync(dataDir, name) {
  const id = randomUUID();
  const folder = join(dataDir, "shows", `${id}.nightfall-show`);
  mkdirSync(folder);
  writeFileSync(
    join(folder, "manifest.json"),
    JSON.stringify({ format_version: 1, id, name }),
  );
  return folder;
}

/** Version of the save layout these helpers read and write. */
const CONTAINER_VERSION = 2;
/** Folder of a show that holds one folder per save. */
const REVISIONS_DIR = "revisions";
/** Folder of a show that holds the assets its saves use. */
const ASSETS_DIR = "assets";
/** Folder of a show that holds its working draft. */
export const DRAFT_DIR = "draft";
/** File of a save or a draft that holds the show data. */
const SNAPSHOT_FILE = "showfile.json.gz";

/** Resolve a logical JSON path to its stored gzip representation when present. */
export function resolveShowfileSnapshotPath(jsonPath) {
  return existsSync(`${jsonPath}.gz`) ? `${jsonPath}.gz` : jsonPath;
}

/** Read JSON interchange text from either a plain or gzip snapshot. */
export function readShowfileJsonSync(jsonPath) {
  const path = resolveShowfileSnapshotPath(jsonPath);
  const bytes = readFileSync(path);
  return (path.endsWith(".gz") ? gunzipSync(bytes) : bytes).toString("utf8");
}

/** Return the lowercase SHA-256 digest of some bytes. */
function sha256(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

/**
 * List the saves of a show, oldest first, as their folder name, folder path and manifest.
 * Folders without a readable manifest are left out, as Nightfall leaves them out.
 */
export function showfileRevisionsSync(showfileDir) {
  const revisionsDir = join(showfileDir, REVISIONS_DIR);
  if (!existsSync(revisionsDir)) return [];
  const revisions = [];
  for (const id of readdirSync(revisionsDir)) {
    const dir = join(revisionsDir, id);
    try {
      const manifest = JSON.parse(
        readFileSync(join(dir, "manifest.json"), "utf8"),
      );
      revisions.push({ id, dir, manifest });
    } catch {
      // A folder without a readable manifest is not a save.
    }
  }
  return revisions.sort(
    (left, right) =>
      left.manifest.sequence - right.manifest.sequence ||
      left.id.localeCompare(right.id),
  );
}

/** Return whether a show folder has at least one save. */
export function showfileHasSaveSync(showfileDir) {
  return showfileRevisionsSync(showfileDir).length > 0;
}

/** Read the show data of a show's newest save as JSON text. */
export function readSavedShowfileJsonSync(showfileDir) {
  const newest = showfileRevisionsSync(showfileDir).at(-1);
  if (!newest) throw new Error(`${showfileDir} has no save`);
  return gunzipSync(readFileSync(join(newest.dir, SNAPSHOT_FILE))).toString(
    "utf8",
  );
}

/** Read the show data of a show's working draft as JSON text. */
export function readDraftShowfileJsonSync(showfileDir) {
  return readShowfileJsonSync(join(showfileDir, DRAFT_DIR, "showfile.json"));
}

/**
 * Add a save holding `json` to a show folder, creating the folder when needed, and return the
 * new save's folder name. `assets` maps the names the show uses for its assets to the stored
 * files, as a save's manifest lists them.
 */
export function writeShowfileRevisionSync(showfileDir, json, assets = {}) {
  const revisionsDir = join(showfileDir, REVISIONS_DIR);
  mkdirSync(revisionsDir, { recursive: true });
  mkdirSync(join(showfileDir, ASSETS_DIR), { recursive: true });
  const snapshot = gzipSync(json);
  const newest = showfileRevisionsSync(showfileDir).at(-1);
  const metadata = JSON.parse(json).metadata ?? {};
  const timestampMs = Date.now();
  const manifest = Buffer.from(
    JSON.stringify(
      {
        container_version: CONTAINER_VERSION,
        showfile_version:
          metadata.showfile_version ?? metadata.showfileVersion ?? 0,
        nightfall_version:
          metadata.nightfall_version ?? metadata.nightfallVersion ?? "script",
        timestamp_ms: timestampMs,
        sequence: (newest?.manifest.sequence ?? 0) + 1,
        state_hash: `script-${sha256(snapshot).slice(0, 16)}`,
        snapshot_sha256: sha256(snapshot),
        snapshot_size: snapshot.length,
        assets,
      },
      null,
      2,
    ),
  );
  const time = new Date(timestampMs)
    .toISOString()
    .replace(/[-:]/gu, "")
    .replace(/\.\d+Z$/u, "Z");
  const id = `${time}-${sha256(manifest).slice(0, 8)}`;
  const dir = join(revisionsDir, id);
  mkdirSync(dir);
  writeFileSync(join(dir, SNAPSHOT_FILE), snapshot);
  writeFileSync(join(dir, "manifest.json"), manifest);
  return id;
}

/**
 * Add a save to a show folder that holds the show's newest saved data after `edit` changed it,
 * with the assets that save uses, and return the new save's folder name. `edit` receives the
 * parsed show data and changes it in place. Returns `null` for a folder without a save.
 */
export function saveEditedShowfileSync(showfileDir, edit) {
  const newest = showfileRevisionsSync(showfileDir).at(-1);
  if (!newest) return null;
  const showfile = JSON.parse(readSavedShowfileJsonSync(showfileDir));
  edit(showfile);
  return writeShowfileRevisionSync(
    showfileDir,
    `${JSON.stringify(showfile, null, 2)}\n`,
    newest.manifest.assets,
  );
}

/**
 * Remove everything from a show folder that Nightfall could open instead of the save `keepId`:
 * the other saves and the working draft. Stored assets stay.
 */
export function keepOnlyShowfileRevisionSync(showfileDir, keepId) {
  for (const { id, dir } of showfileRevisionsSync(showfileDir)) {
    if (id !== keepId) rmSync(dir, { force: true, recursive: true });
  }
  rmSync(join(showfileDir, DRAFT_DIR), { force: true, recursive: true });
}

/**
 * Return the path of the stored file behind one asset name of a show's newest save, such as
 * `timeline-audio/<id>/track.mp3`.
 */
export function savedShowfileAssetPathSync(showfileDir, name) {
  const asset =
    showfileRevisionsSync(showfileDir).at(-1)?.manifest.assets[name];
  if (!asset) throw new Error(`${showfileDir} has no saved ${name}`);
  return join(showfileDir, ASSETS_DIR, asset.file);
}
