// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Build show library URLs from stable identifiers and check the availability
 * of a proposed display name before submitting a create command.
 */

import { apiUrl, decodeApiProblem } from "./api";

/** Reject dot segments before the browser can resolve them against the library URL. */
export function showfileSegment(name: string): string {
  const segment = name.trim();
  if (
    !segment ||
    segment === "." ||
    segment === ".." ||
    /[\\/]/.test(segment) ||
    segment.includes("\0")
  ) {
    throw new Error("Choose a valid show name.");
  }
  return encodeURIComponent(segment);
}

/** Address the same show across renames and case changes. */
export function showfileUrl(
  id: string,
  suffix: "" | "/validate" | "/revisions/draft" = "",
): string {
  return apiUrl(`/showfiles/${showfileSegment(id)}${suffix}`);
}

/** Only an explicit availability result permits creating a show. */
export async function requireFreeShowName(name: string): Promise<void> {
  const response = await fetch(apiUrl("/showfiles/availability"), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name }),
  });
  const fallback = "Could not check show name. Try again.";
  if (!response.ok)
    throw new Error((await decodeApiProblem(response))?.detail || fallback);
  const result = await response.json();
  if (result?.available !== true) throw new Error(result?.reason || fallback);
}
