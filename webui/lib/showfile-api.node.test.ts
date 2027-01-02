// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Checks that show names stay within one URL segment and that a failed lookup
 * cannot make an existing show name appear available.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { HttpProblemCode, ShowfileProblemCode } from "../types";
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

/** Generic HTTP misses and failures must never advance the creation dialog. */
test("only a showfile miss makes a name available", async (t) => {
  const headers = { "Content-Type": "application/problem+json" };
  for (const [status, code] of [
    [200, ""],
    [403, HttpProblemCode.Forbidden],
    [404, HttpProblemCode.RouteNotFound],
    [500, ShowfileProblemCode.ShowfileNotFound],
    [404, ShowfileProblemCode.ShowfileNotFound],
  ] as const) {
    t.mock.method(globalThis, "fetch", async () =>
      Response.json({ status, code, title: "Test" }, { status, headers }),
    );
    if (status === 404 && code === ShowfileProblemCode.ShowfileNotFound)
      await requireFreeShowName("Test");
    else await assert.rejects(requireFreeShowName("Test"));
    t.mock.restoreAll();
  }
});
