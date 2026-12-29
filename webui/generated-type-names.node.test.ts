// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

/** Verify that the engine and the web UI share snake_case names, so a Rust type that renames
 * its fields or choices to camelCase is caught here. */
test("types generated from Rust have no camelCase names", () => {
  const source = readFileSync(
    resolve(process.env.NIGHTFALL_REPO_ROOT ?? "", "webui/types/index.ts"),
    "utf8",
  );
  const names = [
    ...source.matchAll(/^\s+"?([a-z]+[A-Z]\w*)"?\??:/gm),
    ...source.matchAll(/= "([a-z]+[A-Z]\w*)"/gm),
  ].map((match) => match[1]);
  assert.match(source, /\bshowfile_name\b/);
  assert.deepEqual(names, []);
});
