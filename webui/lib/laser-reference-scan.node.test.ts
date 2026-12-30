// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { laserPatternAt, laserReferenceScan } from "./laser-reference-scan";
import { loadWasmBridge } from "./wasm-module";

/** Match the virtual RGB profile at both ends of each selector range. */
test("virtual laser shape selection follows its named sets", () => {
  for (const [name, from, to] of [
    ["fan", 0, 25],
    ["line", 26, 76],
    ["wave", 77, 114],
    ["circle", 115, 152],
    ["tunnel", 153, 216],
    ["disconnected", 217, 255],
  ] as const) {
    assert.equal(laserPatternAt(from / 255), name);
    assert.equal(laserPatternAt(to / 255), name);
  }
});

/** Verifies native sample order and explicit blanked moves survive WASM packing. */
test("virtual scans preserve orientation, closure and blanking", async () => {
  await loadWasmBridge();
  const fan = laserReferenceScan("fan");
  assert.ok(fan instanceof Float32Array);
  assert.equal(fan.length, 3 * 67);
  assert.deepEqual([...fan.slice(0, 6)], [-1, 0, 1, -1, 0, 0]);
  assert.deepEqual([...fan.slice(33 * 3, 35 * 3)], [1, 0, 0, 1, 0, 1]);

  const circle = laserReferenceScan("circle");
  assert.ok(circle);
  assert.equal(circle.length, 3 * 67);
  assert.deepEqual([...circle.slice(-6)], [1, 0, 0, 1, 0, 1]);
  assert.ok(Math.abs(circle[17 * 3]) < 1e-6);
  assert.equal(circle[17 * 3 + 1], 1);

  const split = laserReferenceScan("disconnected");
  assert.ok(split);
  assert.equal(split.length, 3 * 69);
  for (let i = 13; i <= 23; i++) {
    assert.equal(split[i * 3 + 2], i === 13 || i === 23 ? 0 : 1);
  }
});
