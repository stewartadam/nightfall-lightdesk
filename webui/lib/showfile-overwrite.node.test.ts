// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import type { CommandResult } from "../types";
import { CommandClient } from "./command-client";
import {
  cancelShowfileOverwrite,
  confirmShowfileOverwrite,
  pendingShowfileOverwrite,
  requestShowfileOverwrite,
} from "./showfile-overwrite";

/** Build a rejection like the one the engine sends for a taken show name. */
function conflict(name: string): CommandResult {
  return {
    command_id: "first",
    outcome: {
      type: "Failed",
      data: {
        code: "showfile.overwrite_confirmation_required",
        message: "A show already uses that name.",
        details: { name, approval: "one-use" },
      },
    },
  };
}

/** Cancellation, including a session change, must settle the caller without sending a retry. */
test("only an explicit confirmation sends one overwrite and returns its result", async () => {
  const sent: object[] = [];
  const failure: CommandResult = {
    command_id: "retry",
    outcome: { type: "Failed", data: { code: "write", message: "Disk full" } },
  };
  const client = new CommandClient({
    sendCommand: () => assert.fail("Expected an awaited command"),
    sendCommandAndAwait: async (data) => {
      sent.push(data);
      return failure;
    },
  });
  const original = conflict("Tour");
  const canceled = requestShowfileOverwrite(original);
  assert.equal(pendingShowfileOverwrite.get(), "Tour");
  cancelShowfileOverwrite();
  confirmShowfileOverwrite(client);
  assert.equal(await canceled, original);
  assert.deepEqual(sent, []);
  const confirmed = requestShowfileOverwrite(original);
  confirmShowfileOverwrite(client);
  confirmShowfileOverwrite(client);
  assert.equal(await confirmed, failure);
  assert.equal(pendingShowfileOverwrite.get(), null);
  assert.deepEqual(sent, [
    {
      module: "ShowfileCommand",
      command: {
        type: "OverwriteShowfile",
        data: { name: "Tour", approval: "one-use" },
      },
    },
  ]);
});

/** Never replace a visible prompt under the operator's pointer or trust missing approval data. */
test("a second conflict cannot change what the operator confirms", async () => {
  const original = conflict("Tour");
  const first = requestShowfileOverwrite(original);
  const second = conflict("Festival");
  assert.equal(await requestShowfileOverwrite(second), second);
  assert.equal(pendingShowfileOverwrite.get(), "Tour");
  cancelShowfileOverwrite();
  assert.equal(await first, original);
  if (original.outcome.type === "Failed")
    original.outcome.data.details = { name: "Tour" };
  assert.equal(requestShowfileOverwrite(original), null);
});
