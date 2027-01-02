// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/** Checks URL encoding and the explicit answer required to create a show. */

import assert from "node:assert/strict";
import test from "node:test";
import { API_BASE } from "./api-path";
import { requireFreeShowName, showfileUrl } from "./showfile-api";

/** A show name always occupies one segment, even when it looks like an operation. */
test("show paths encode identifiers once and reject navigation", () => {
  for (const name of [
    "current",
    "trash",
    "deleted",
    "convert",
    "validate",
    "Été ?#%2F",
  ]) {
    assert.equal(
      new URL(showfileUrl(name, "/validate")).pathname,
      `${API_BASE}/showfiles/${encodeURIComponent(name)}/validate`,
    );
  }
  for (const name of ["", " . ", "..", "a/b", "a\\b", "a\0b"]) {
    assert.throws(() => showfileUrl(name));
  }
});

/** A missing route and an explicit collision must both block creation. */
test("only an explicit availability response permits creation", async (t) => {
  for (const [status, body] of [
    [200, {}],
    [200, { available: false, reason: "Taken" }],
    [404, { available: true }],
    [200, { available: true }],
  ] as const) {
    t.mock.method(
      globalThis,
      "fetch",
      async (url: string, init: RequestInit) => {
        assert.equal(
          new URL(url).pathname,
          `${API_BASE}/showfiles/availability`,
        );
        assert.equal(init.method, "POST");
        assert.deepEqual(JSON.parse(String(init.body)), {
          name: "Summer Tour",
        });
        return Response.json(body, { status });
      },
    );
    if (status === 200 && "available" in body && body.available)
      await requireFreeShowName("Summer Tour");
    else await assert.rejects(requireFreeShowName("Summer Tour"));
    t.mock.restoreAll();
  }
});
