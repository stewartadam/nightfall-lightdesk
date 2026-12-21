// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import { test } from "node:test";
import { defaults, edit, plan, type Review, restore } from "./model";

const review: Review = {
  session: "rig",
  groups: [],
  scenery: [],
  fixtures: ["a", "b", "c", "d"].map((uid, id) => ({
    uid,
    name: uid,
    id,
    category: "Wash",
    profile: "wash",
    patch: [],
    issue: null,
  })),
  profiles: { wash: { name: "Wash", original: false, error: null } },
};

/** Overlapping group clicks change individual UIDs and allow later exceptions. */
test("a bulk selection is one edit", () => {
  const rows = review.fixtures;
  const first = edit(rows, [], ["a", "b", "c"], true);
  const both = edit(rows, first, ["b", "c", "d"], true);
  assert.equal(both, null);
  const exception = edit(rows, both, ["b"], false);
  assert.deepEqual(exception, ["a", "c", "d"]);
  assert.deepEqual(edit(rows, exception, ["a", "b", "c"], false), ["d"]);
});

/** Disabling a category leaves the subset intact and omits its resources. */
test("restore a partial rig without including new or deleted fixtures", () => {
  const settings = defaults();
  settings.selected.fixtures = ["a", "deleted"];
  settings.enabled.fixtures = false;
  settings.generate = false;
  const restored = restore(JSON.stringify(settings), review);
  assert.deepEqual(plan(review, restored).profiles, []);
  restored.enabled.fixtures = true;
  const active = plan(review, restored);
  assert.deepEqual(active.request.fixtures, ["a"]);
  assert.deepEqual(active.request.omit, ["wash"]);
  restored.overrides.wash = true;
  assert.deepEqual(plan(review, restored).request.omit, []);
  assert.equal(
    plan(review, restore("broken", review)).request.fixtures.length,
    4,
  );
});
