// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import {
  advanceHaze,
  createHazeMedium,
  disposeHazeMedium,
  HAZE_NOISE_SIZE,
  hazeNoiseData,
} from "./haze-medium";

/** Uneven haze must not make the stage hazier or clearer on average, only redistribute it. */
test("haze density noise averages one half and uses the full range", () => {
  const data = hazeNoiseData();
  assert.equal(data.length, HAZE_NOISE_SIZE ** 3);
  const mean = data.reduce((sum, value) => sum + value, 0) / data.length / 255;
  assert.ok(Math.abs(mean - 0.5) < 0.01, `mean ${mean}`);
  const extremes = data.reduce(
    (range, value) => [Math.min(range[0], value), Math.max(range[1], value)],
    [255, 0],
  );
  assert.ok(extremes[0] === 0 || extremes[1] === 255);
  assert.ok(extremes[1] - extremes[0] > 180, `range ${extremes}`);
});

/** The volume repeats across the stage, so its opposite faces must join without a visible seam. */
test("haze density noise wraps without a seam", () => {
  const size = HAZE_NOISE_SIZE;
  const data = hazeNoiseData();
  /** Reads one texel of the volume. */
  const at = (x: number, y: number, z: number) =>
    data[x + size * (y + size * z)];
  let interior = 0;
  let seam = 0;
  for (let a = 0; a < size; a++) {
    for (let b = 0; b < size; b++) {
      interior += Math.abs(at(8, a, b) - at(9, a, b));
      seam += Math.abs(at(size - 1, a, b) - at(0, a, b));
    }
  }
  assert.ok(seam < interior * 2, `seam ${seam} vs interior ${interior}`);
});

/** Two renderers, such as a panel and its popout, must show the same haze shapes. */
test("haze density noise is deterministic", () => {
  assert.deepEqual(hazeNoiseData(8), hazeNoiseData(8));
});

/** Drift wraps at one repeat so hours of uptime never erode sampling precision. */
test("haze drift moves with time and stays within one repeat", () => {
  const medium = createHazeMedium();
  advanceHaze(medium, 10);
  const early = medium.drift.value.clone();
  assert.ok(early.length() > 0);
  advanceHaze(medium, 36_000);
  assert.ok(medium.drift.value.length() < 20);
  assert.notDeepEqual(medium.drift.value.toArray(), early.toArray());
  disposeHazeMedium(medium);
});
