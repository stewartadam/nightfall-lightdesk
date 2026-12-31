// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { analyze } from "./lasercube-measurements.mjs";

/** Keep synthetic observations physically separate from the status tool's network path. */
function fixture() {
  const devices = ["left", "right"].map((role, i) => ({
    role,
    serial: "01020304050" + i,
    firmware: "1.13",
    capacity: 2000,
  }));
  const inventory = {
    version: 1,
    devices: devices.map(({ role, ...identity }) => ({ role, identity })),
  };
  const run = {
    conditions: "Synthetic clock",
    devices: devices.map((d) => ({
      ...d,
      previewMatched: true,
      reconnectStayedDark: true,
      stops: ["blackout", "watchdog", "linkLoss", "blackout"].map(
        (kind, index) => ({
          kind,
          triggerMs: 1000 * index,
          darkMs: 1000 * index + 20 + index,
          queuedPoints: 300,
        }),
      ),
    })),
    markers: [
      { leftMs: 100, rightMs: 103 },
      { leftMs: 50100, rightMs: 50095 },
      { leftMs: 100100, rightMs: 100104 },
    ],
    distinctRouting: true,
    mirrorMatched: true,
    phaseMatched: true,
    isolation: true,
    groupBlackout: true,
    explicitRecovery: true,
  };
  return { inventory, run };
}

/** Preserve peak skew, signed drift and worst cancellation without certifying the setup. */
test("measured optical timing stays distinct from network round trips", () => {
  const { inventory, run } = fixture();
  const result = analyze(inventory, run);
  assert.deepEqual(result.synchronization, {
    durationMs: 100000,
    startSkewMs: 3,
    driftMs: 1,
    driftPpm: 10,
    peakAbsoluteSkewMs: 5,
  });
  assert.equal(result.units[0].timings.blackout.worstMs, 23);
  assert.deepEqual(result.issues, []);
  assert.equal(result.liveQualified, false);
  assert.ok(!JSON.stringify(result).includes("01020304050"));
});

/** Neither lost stop feedback nor invalidated bindings may be reported as a successful measurement. */
test("commissioning rejects mismatched, missing and time-reversed observations", () => {
  const { inventory, run } = fixture();
  run.devices[0].stops = [];
  run.devices[1].reconnectStayedDark = false;
  run.isolation = false;
  assert.equal(analyze(inventory, run).issues.length, 5);
  run.devices[0].firmware = "new";
  assert.throws(() => analyze(inventory, run), /mismatch/);
  const fresh = fixture().run;
  fresh.devices[0].stops[0].darkMs = null;
  assert.throws(() => analyze(inventory, fresh), /monotonic/);
  const reversed = fixture().run;
  reversed.markers.reverse();
  assert.throws(() => analyze(inventory, reversed), /advance/);
});
