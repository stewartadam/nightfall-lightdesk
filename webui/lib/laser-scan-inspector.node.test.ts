// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import {
  defaultTiming,
  inspectLaserScan,
  inspectVector,
} from "./laser-scan-inspector";
import { loadWasmBridge } from "./wasm-module";

/** The bridge must neither wrap timing values nor join adjacent colored strokes. */
test("blank travel between two differently colored strokes stays dark", async () => {
  await loadWasmBridge();
  const paths = [
    [
      { x: -1, y: 0, rgb: 0xff0000 },
      { x: -0.25, y: 0, rgb: 0xff0000 },
    ],
    [
      { x: 0.25, y: 0, rgb: 0x0000ff },
      { x: 1, y: 0, rgb: 0x0000ff },
    ],
  ];
  const scan = inspectVector(paths, 30000, 30, {
    ...defaultTiming,
    blankBefore: 2,
    blankAfter: 3,
  });
  assert.ok(scan?.colors);
  assert.equal(scan.strokes, 2);
  assert.equal(scan.compensation, 10);
  for (let i = 0; i < scan.samples.length; i += 3) {
    const x: number = scan.samples[i];
    const dark: boolean = scan.samples[i + 2] === 1;
    if (Math.abs(x) < 0.25) assert.ok(dark);
    assert.deepEqual(
      [...scan.colors.slice(i, i + 3)],
      dark ? [0, 0, 0] : x < 0 ? [255, 0, 0] : [0, 0, 255],
    );
  }
  for (const blankAfter of [-1, 1.5, 33, NaN]) {
    assert.equal(
      inspectVector(paths, 30000, 30, { ...defaultTiming, blankAfter }),
      null,
    );
  }
});

/** Exercise the production WASM boundary including ownership and blanking. */
test("the inspector preserves the entire return move or rejects the cycle", async () => {
  await loadWasmBridge();
  for (const pattern of [
    "fan",
    "line",
    "wave",
    "circle",
    "tunnel",
    "disconnected",
  ] as const) {
    const scan = inspectLaserScan(pattern, 30000, 30);
    assert.ok(scan);
    assert.equal(scan.budget, 1000);
    assert.ok(scan.required > 0);
    assert.ok(scan.samples instanceof Float32Array);
    assert.equal(scan.samples.length, scan.required * 3);
    assert.equal(scan.samples[2], 1);
    assert.deepEqual(scan.samples.slice(-3), scan.samples.slice(0, 3));
    assert.equal(
      scan.samples.filter((v, i) => i % 3 === 2 && v === 1).length,
      scan.blanked,
    );
    assert.ok(scan.maxDwell >= 1);
    assert.equal(scan.refreshHz, 30000 / scan.required);
    assert.ok(Math.abs(scan.durationMs - scan.required / 30) < 1e-9);

    const rejected = inspectLaserScan(pattern, (scan.required - 1) * 30, 30);
    assert.ok(rejected);
    assert.equal(rejected.required, scan.required);
    assert.equal(rejected.budget, scan.required - 1);
    assert.equal(rejected.samples.length, 0);
  }
});

/** Masking precedes the budget calculation and preserves a blank center. */
test("a vertical strip splits the fan and fully masks the line", async () => {
  await loadWasmBridge();
  const fan = inspectLaserScan("fan", 30000, 30, true);
  assert.ok(fan?.samples.length);
  for (let i = 3; i < fan.samples.length; i += 3) {
    if (fan.samples[i - 1] || fan.samples[i + 2]) continue;
    const a: number = fan.samples[i - 3];
    const b: number = fan.samples[i];
    assert.ok(Math.min(a, b) > 0.2 || Math.max(a, b) < -0.2);
  }
  assert.equal(inspectLaserScan("line", 30000, 30, true)?.required, 0);
});

/** Reject invalid edits before integer conversion in wasm-bindgen. */
test("draft rate inputs cannot wrap or truncate", async () => {
  await loadWasmBridge();
  for (const rate of [0, -1, 30.5, 2 ** 32, Number.NaN, Infinity]) {
    assert.equal(inspectLaserScan("fan", rate, 30), null);
    assert.equal(inspectLaserScan("fan", 30000, rate), null);
  }
});
