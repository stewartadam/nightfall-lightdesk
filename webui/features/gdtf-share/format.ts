// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { GdtfShareFixture } from "../../types";

/** Formats a byte count in whole kilobytes, at least 1, for download progress. */
export function kilobytes(bytes: number): string {
  return `${Math.max(1, Math.round(bytes / 1024)).toLocaleString()} KB`;
}

/** Formats a Unix time as a short local date, such as when a list or revision changed. */
export function formatDate(seconds: number): string {
  return new Date(seconds * 1000).toLocaleDateString(undefined, {
    dateStyle: "medium",
  });
}

/** The uploader fields of a GDTF Share revision. */
type Uploader = Pick<GdtfShareFixture, "manufacturer_upload" | "creator">;

/**
 * Names who uploaded a revision in a few words, for a table cell or badge: "Manufacturer" for
 * the manufacturer's own uploads, otherwise the uploader's GDTF Share username.
 */
export function uploaderName(fixture: Uploader): string {
  if (fixture.manufacturer_upload) return "Manufacturer";
  return fixture.creator || "Unknown user";
}

/**
 * Describes who uploaded a revision in a sentence fragment, for tooltips: whether it came from
 * the manufacturer or a GDTF Share user, and that account's username when GDTF Share gives one.
 */
export function uploaderDescription(fixture: Uploader): string {
  const account = fixture.creator ? ` (${fixture.creator})` : "";
  return fixture.manufacturer_upload
    ? `Uploaded by the manufacturer${account}`
    : `Uploaded by a GDTF Share user${account}`;
}
