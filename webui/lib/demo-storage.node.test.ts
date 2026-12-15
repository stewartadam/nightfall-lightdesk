// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { describeDemoStorage } from "./demo-storage";

/** Verifies the storage phrase counts each kind, singular or plural, and leaves out empty kinds. */
test("describeDemoStorage names only the kinds the demo stores", () => {
  assert.equal(
    describeDemoStorage({ shows: 3, fixture_files: 1, bytes: 4_100_000 }),
    "3 shows and 1 fixture file (4.1 MB)",
  );
  assert.equal(
    describeDemoStorage({ shows: 1, fixture_files: 0, bytes: 250_000 }),
    "1 show (0.3 MB)",
  );
  assert.equal(
    describeDemoStorage({ shows: 0, fixture_files: 0, bytes: 0 }),
    "files (0.0 MB)",
  );
});
