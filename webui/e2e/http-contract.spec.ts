// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Compares the documented HTTP routes and methods with the running engine
 * and checks how it reports unsupported requests.
 */

import { readFileSync } from "node:fs";
import { API_BASE } from "../lib/api-path";
import { HttpProblemCode } from "../types";
import { expect, test } from "./playwright-fixtures";

/** Ask Axum for each documented route's methods without running a destructive operation. */
test("the HTTP contract matches the active engine routes", async ({
  backendSlot,
  request,
}) => {
  const host = `http://127.0.0.1:${backendSlot.backendPort}`;
  const guide = readFileSync(
    "docs/internal/src/architecture/client-protocol.md",
    "utf8",
  );
  const rows = guide.matchAll(
    /^\| (GET|POST|DELETE) \| `(\/[^ `]+)` \| (?:Public|Local|Peer|Paired) \|/gm,
  );
  const seen = new Set<string>();
  for (const [, method, pattern] of rows) {
    expect(seen.has(pattern), pattern).toBe(false);
    seen.add(pattern);
    const path = pattern.replaceAll(/\{[^}]+\}/g, "1");
    const result = await request.put(host + API_BASE + path);
    expect(result.status(), pattern).toBe(405);
    expect(
      result
        .headers()
        .allow.split(/,\s*/)
        .filter((verb) => verb !== "HEAD"),
      pattern,
    ).toEqual([method]);
    expect((await result.json()).code, pattern).toBe(
      HttpProblemCode.MethodNotAllowed,
    );
    expect((await request.put(`${host}/api${path}`)).status(), pattern).toBe(
      404,
    );
  }
  expect(seen.size).toBe(40);
  // Other original patterns had a different spelling or collapsed into a shared resource.
  // PUT distinguishes an absent route from a registered alias without mutating a show.
  for (const oldPath of [
    "/showfiles/validate-new-name",
    "/showfiles/validate",
    "/showfiles/1/draft",
    "/showfiles/convert",
    "/showfiles/trash/restore",
    "/showfiles/current/export",
    "/showfiles/current/board-images",
    "/showfiles/current/timeline-audio/1",
    "/showfiles/current/showfile.json",
    "/mesh/1/1",
    "/gdtf-wheel/1/1",
    "/object-model/1",
    "/gdtf-share/updates",
    "/mvr-import",
    "/mvr-export/review",
    "/mvr-export",
    "/beat-detection/model",
    "/beat-detection/model/cache",
    "/telemetry/client-error",
    "/pairing",
    "/pairing/pin",
    "/public/backup/status",
    "/public/backup/step-down",
    "/public/backup/leave",
    "/backup/pair-key",
    "/showfiles/current/revision",
    "/backup/live-state",
    "/backup/commands",
  ]) {
    expect((await request.put(`${host}/api${oldPath}`)).status(), oldPath).toBe(
      404,
    );
  }
});
