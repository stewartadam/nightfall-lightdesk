// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/** Resolve the unique folder of a test show from its root manifest. */
export function libraryShowSync(dataDir: string, name: string): string;

/** Allocate a folder and identity for a test show. */
export function createLibraryShowSync(dataDir: string, name: string): string;

/** A stored assets file, as a save's manifest lists it. */
export interface ShowfileAsset {
  /** Name of the file inside the show's assets folder. */
  file: string;
  /** SHA-256 digest of the file's contents. */
  sha256: string;
}

/** One save of a show. */
export interface ShowfileRevision {
  /** Folder name of the save. */
  id: string;
  /** Path of the save's folder. */
  dir: string;
  /** Parsed manifest of the save. */
  manifest: {
    sequence: number;
    timestamp_ms: number;
    assets: Record<string, ShowfileAsset>;
    [key: string]: unknown;
  };
}

/** Folder of a show that holds its working draft. */
export const DRAFT_DIR: string;

/** Resolve a logical JSON path to its stored gzip representation when present. */
export function resolveShowfileSnapshotPath(jsonPath: string): string;

/** Read JSON interchange text from either a plain or gzip snapshot. */
export function readShowfileJsonSync(jsonPath: string): string;

/** List the saves of a show, oldest first. */
export function showfileRevisionsSync(showfileDir: string): ShowfileRevision[];

/** Return whether a show folder has at least one save. */
export function showfileHasSaveSync(showfileDir: string): boolean;

/** Read the show data of a show's newest save as JSON text. */
export function readSavedShowfileJsonSync(showfileDir: string): string;

/** Read the show data of a show's working draft as JSON text. */
export function readDraftShowfileJsonSync(showfileDir: string): string;

/** Add a save holding `json` to a show folder and return the new save's folder name. */
export function writeShowfileRevisionSync(
  showfileDir: string,
  json: string,
  assets?: Record<string, ShowfileAsset>,
): string;

/** Add a save holding the newest saved data after `edit` changed it in place. */
export function saveEditedShowfileSync(
  showfileDir: string,
  edit: (showfile: any) => void,
): string | null;

/** Remove the other saves and the working draft from a show folder. */
export function keepOnlyShowfileRevisionSync(
  showfileDir: string,
  keepId: string,
): void;

/** Return the path of the stored file behind one asset name of a show's newest save. */
export function savedShowfileAssetPathSync(
  showfileDir: string,
  name: string,
): string;
