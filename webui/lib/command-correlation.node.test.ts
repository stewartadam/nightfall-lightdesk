// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";

import {
  registerPendingCurrentShowfileName,
  settleCommandCorrelation,
} from "./command-correlation";

/** A confirmed save changes the remembered name only once the retry succeeds. */
test("an approved overwrite tracks the actual destination name", () => {
  registerPendingCurrentShowfileName("abc123", {
    module: "ShowfileCommand",
    command: {
      type: "OverwriteShowfile",
      data: { name: "Tour", approval: "one-use" },
    },
  });
  assert.deepEqual(settleCommandCorrelation("abc123").resultMetadata, {
    name: "Tour",
  });
  assert.equal(settleCommandCorrelation("abc123").resultMetadata, undefined);
});

/** Verify that loading an earlier save makes its show current once the command succeeds. */
test("a revision load records the show it makes current", () => {
  registerPendingCurrentShowfileName("c0ffee", {
    module: "ShowfileCommand",
    command: {
      type: "LoadShowfileRevision",
      data: {
        showfile_name: "tour",
        revision_name: "tour-20260520-010203.nightfall-show",
      },
    },
  });
  assert.deepEqual(settleCommandCorrelation("c0ffee").resultMetadata, {
    name: "tour",
  });
});
