// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Builds URLs for named showfiles and checks whether a new show can use a name.
 * Only a confirmed missing showfile makes the name available.
 */

import { ShowfileProblemCode } from "../types";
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

/** Keep names separate from operations on the library and the mounted show. */
export function showfileUrl(
  name: string,
  suffix: "" | "/validate" | "/revisions/draft" = "",
): string {
  return apiUrl(`/showfiles/${showfileSegment(name)}${suffix}`);
}

/** A routing miss, unavailable backend or untyped failure must block creation. */
export async function requireFreeShowName(name: string): Promise<void> {
  const response = await fetch(showfileUrl(name), { cache: "no-store" });
  if (response.status === 200) {
    throw new Error(
      `A show named "${name}" already exists. Choose a different name.`,
    );
  }
  const problem = await decodeApiProblem(response);
  if (
    problem?.status === 404 &&
    problem.code === ShowfileProblemCode.ShowfileNotFound
  )
    return;
  throw new Error(problem?.detail || "Could not check show name. Try again.");
}
