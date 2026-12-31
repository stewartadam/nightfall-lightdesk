// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { inspectLaserLayers } from "./laser-layer-scan";
import type { LaserLayer, LaserLibrary } from "./laser-library";
import { loadWasmBridge } from "./wasm-module";

const library: LaserLibrary = {
  patterns: [
    { id: "1".repeat(32), name: "Wings", shape: "fan", rotation: 0, scale: 50 },
  ],
  projectors: [],
};
const fan: LaserLayer = {
  id: "2".repeat(32),
  pattern_id: library.patterns[0].id,
  phase: 0,
  speed: 0,
  intensity: 100,
};
const second: LaserLayer = { ...fan, id: "3".repeat(32), speed: 15 };

/** Attribute both directions of blanked travel and preserve color through composition. */
test("vector layer costs account for the entire timed cycle", async () => {
  await loadWasmBridge();
  const vector: LaserLibrary = {
    ...library,
    patterns: [
      {
        ...library.patterns[0],
        shape: "vector",
        strokes: [
          [
            { x: -0.5, y: 0, rgb: 0xff0000 },
            { x: 0, y: 0.5, rgb: 0x00ff00 },
            { x: 0.5, y: 0, rgb: 0x00ff00 },
          ],
        ],
        timing: { blankBefore: 3, blankAfter: 2, cornerDwell: true },
      },
    ],
  };
  const scan = inspectLaserLayers(vector, [fan, second], 0);
  assert.ok(scan);
  assert.equal(scan.layers.length, 2);
  assert.ok(scan.layers.every((layer) => layer.travel > 0));
  assert.equal(
    scan.layers.reduce((sum, c) => sum + c.points, 0),
    scan.required,
  );
  assert.equal(
    scan.layers.reduce((sum, c) => sum + c.blanked, 0),
    scan.blanked,
  );
  assert.ok(scan.maxDwell >= 2);
  assert.equal(scan.colors?.length, scan.samples.length);
  assert.ok(scan.colors?.some((value, i) => i % 3 === 1 && value === 255));
});

/** One quarter turn per second moves only the second instance of a shared shape. */
test("independent layer clocks preserve blanking at both transitions", async () => {
  await loadWasmBridge();
  const one = inspectLaserLayers(library, [fan], 0);
  const start = inspectLaserLayers(library, [fan, second], 0);
  const later = inspectLaserLayers(library, [fan, second], 1);
  assert.ok(one && start && later);
  assert.equal(start.required, later.required);
  assert.ok(start.required > one.required * 2);
  assert.equal(
    start.required - start.blanked,
    (one.required - one.blanked) * 2,
  );
  assert.deepEqual(later.samples.slice(0, one.samples.length), one.samples);
  const lit: number[][] = [];
  for (let i = one.samples.length; i < later.samples.length; i += 3) {
    if (!later.samples[i + 2])
      lit.push([later.samples[i], later.samples[i + 1]]);
  }
  assert.ok(lit.every(([x]) => Math.abs(x) < 1e-6));
  assert.equal(lit[0][1], -0.5);
  assert.equal(lit.at(-1)?.[1], 0.5);
  assert.equal(later.samples.at(-1), 1);
  const reversed = inspectLaserLayers(library, [second, fan], 1);
  assert.ok(reversed);
  assert.equal(reversed.samples[1], -0.5);
});

/** Opposite fans keep the exact same travel cost throughout a shared rotation. */
test("fixed separation does not oscillate at point boundaries", async () => {
  await loadWasmBridge();
  const pair = [
    { ...fan, speed: 1 },
    { ...second, speed: 1, phase: 180 },
  ];
  const expected = inspectLaserLayers(library, pair, 0)?.required;
  assert.ok(expected);
  for (const angle of [1, 17, 45, 90, 137]) {
    assert.equal(
      inspectLaserLayers(library, pair, angle / 6)?.required,
      expected,
    );
  }
});

/** Layer joins must never rescue a missing reference or truncate expensive geometry. */
test("invalid and over-budget stacks produce no playable geometry", async () => {
  await loadWasmBridge();
  assert.equal(inspectLaserLayers(library, [fan, fan], 0), null);
  assert.equal(
    inspectLaserLayers(library, [{ ...fan, pattern_id: "4".repeat(32) }], 0),
    null,
  );
  assert.equal(
    inspectLaserLayers(library, [{ ...fan, intensity: 0 }], 0)?.required,
    0,
  );
  const expensive = inspectLaserLayers(
    { ...library, patterns: [{ ...library.patterns[0], shape: "tunnel" }] },
    [fan, second],
    0,
  );
  assert.ok(expensive);
  assert.ok(expensive.required > expensive.budget);
  assert.equal(expensive.samples.length, 0);
});
