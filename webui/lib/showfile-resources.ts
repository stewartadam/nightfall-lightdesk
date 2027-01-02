// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSignal } from "solid-js";
import type { MediaTicket } from "../types";
import { apiUrl, decodeApiProblem, getBackendUrl } from "./api";

/** Look up delivery URLs without interpreting the bundle identities stored in the show. */
export const [objectModels, setObjectModels] = createSignal<
  Record<string, string>
>({});

/** Resolve only model URLs from the current engine inventory. */
export function objectModelUrl(reference: string): string | undefined {
  const path = objectModels()[reference];
  return typeof path === "string"
    ? new URL(path, getBackendUrl()).href
    : undefined;
}

/** The engine publishes a complete URL map for the current show. */
export const [showMedia, setShowMedia] = createSignal<Record<string, string>>(
  {},
);

/** Upload validated content without granting access until the owning feature attaches it. */
export async function uploadMedia(file: File): Promise<MediaTicket> {
  const body = new FormData();
  body.append("file", file, file.name);
  const response = await fetch(apiUrl("/showfiles/current/assets"), {
    method: "POST",
    body,
  });
  if (!response.ok) {
    const problem = await decodeApiProblem(response);
    throw new Error(problem?.detail ?? "Could not upload media");
  }
  const { asset_id, upload_id } = await response.json();
  return { asset_id, upload_id };
}

let activeShowfileUrl: string | null = null;

/** Configure the URL of the showfile that owns runtime-relative resources. */
export function configureActiveShowfileUrl(showfileUrl: string | null): void {
  setShowMedia({});
  setObjectModels({});
  activeShowfileUrl = showfileUrl;
}

/** Resolve a safe relative resource path against its owning showfile URL. */
export function resolveShowfileResourceUrl(
  resourcePath: string,
  revision?: string | number,
  showfileUrl: string | null = activeShowfileUrl,
): string {
  const normalizedPath = resourcePath.trim().replace(/\\/g, "/");
  if (!normalizedPath) return "";
  if (!showfileUrl) {
    const path = showMedia()[normalizedPath];
    return path ? new URL(path, getBackendUrl()).href : "";
  }

  const pathSegments = normalizedPath.split("/");
  if (
    normalizedPath.startsWith("/") ||
    pathSegments.some(
      (segment) => segment === "" || segment === "." || segment === "..",
    ) ||
    /^[a-z][a-z\d+.-]*:/i.test(normalizedPath)
  ) {
    throw new Error(`Invalid showfile resource path: ${resourcePath}`);
  }

  const showfile = new URL(showfileUrl);
  const resourceRoot = new URL(".", showfile);
  const resourceUrl = new URL(normalizedPath, showfile);
  if (
    resourceUrl.origin !== resourceRoot.origin ||
    !resourceUrl.pathname.startsWith(resourceRoot.pathname)
  ) {
    throw new Error(`Invalid showfile resource path: ${resourcePath}`);
  }
  if (revision !== undefined) {
    resourceUrl.searchParams.set("rev", `${revision}`);
  }
  return resourceUrl.href;
}
