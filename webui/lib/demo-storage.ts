// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { getBackendUrl } from "./api";
import { saveBlobAs } from "./download-blob";

/** What the browser demo keeps in browser storage, as its engine reports it. */
export interface DemoStorageSummary {
  shows: number;
  fixture_files: number;
  bytes: number;
}

/** File name of the archive of everything the demo stores. */
const ARCHIVE_FILE_NAME = "nightfall-demo-files.zip";

/** Reads the error text of a failed demo storage request, or `fallback` when it has none. */
async function failureMessage(
  response: Response,
  fallback: string,
): Promise<string> {
  return (await response.text().catch(() => "")) || fallback;
}

/** Asks the demo engine how many shows and fixture files it stores, and their size. */
export async function fetchDemoStorageSummary(): Promise<DemoStorageSummary> {
  const response = await fetch(`${getBackendUrl()}/api/demo/storage`);
  if (!response.ok) {
    throw new Error(
      await failureMessage(response, "Could not read the demo's storage."),
    );
  }
  return (await response.json()) as DemoStorageSummary;
}

/**
 * Downloads every file the demo stores as one ZIP, laid out like the desktop app's data
 * folder.
 */
export async function downloadDemoStorage(): Promise<void> {
  const response = await fetch(`${getBackendUrl()}/api/demo/storage.zip`);
  if (!response.ok) {
    throw new Error(
      await failureMessage(response, "Could not download the demo's files."),
    );
  }
  saveBlobAs(await response.blob(), ARCHIVE_FILE_NAME);
}

/**
 * Describes `summary` in one phrase, such as "3 shows and 2 fixture files (4.1 MB)", leaving
 * out kinds the demo stores none of.
 */
export function describeDemoStorage(summary: DemoStorageSummary): string {
  const count = (value: number, noun: string) =>
    `${value} ${noun}${value === 1 ? "" : "s"}`;
  const parts = [
    summary.shows > 0 ? count(summary.shows, "show") : null,
    summary.fixture_files > 0
      ? count(summary.fixture_files, "fixture file")
      : null,
  ].filter((part): part is string => part !== null);
  const size = `${(summary.bytes / 1_000_000).toFixed(1)} MB`;
  return `${parts.length > 0 ? parts.join(" and ") : "files"} (${size})`;
}
