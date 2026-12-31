// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { defaultZone, mapZone, transform, zoneError } from "./laser-zones";

/** A closed horizontal sweep with explicitly timed dark endpoints and return. */
function sweep(x = 0, y = 0) {
  const points = [x, y, 1];
  for (let i = 0; i <= 8; i++) points.push(x + i / 64, y, 0);
  points.push(x + 1 / 8, y, 1, x + 1 / 16, y, 1, x, y, 1);
  return new Float32Array(points);
}

/** Preserve the calibrated envelope and invert exactly once before skew and rotation. */
test("default mapping preserves the source and inverse calibration has positive extent", () => {
  const cycle = sweep();
  assert.deepEqual(mapZone(cycle, defaultZone()).samples, cycle);
  assert.equal(mapZone(new Float32Array(), defaultZone()).samples.length, 0);
  const zone = {
    ...defaultZone(),
    width: 0.4,
    height: 0.4,
    flipX: true,
    skew: 0.5,
    rotation: 90,
    centerY: 0.25,
  };
  const [x, y] = transform(1, 1, zone);
  assert.ok(Math.abs(x + 0.4) < 1e-8 && Math.abs(y - 0.05) < 1e-8);
  assert.equal(zoneError(zone), null);
  assert.ok(zoneError({ ...zone, centerY: 0.9 }));
  assert.ok(zoneError({ ...zone, width: 0 }));
  assert.ok(zoneError({ ...zone, height: NaN }));
  assert.ok(
    zoneError({ ...zone, masks: [{ minX: 1, maxX: -1, minY: 0, maxY: 1 }] }),
  );
});

/** A narrow exclusion between consecutive lit samples must break the visible stroke. */
test("a grazing slit adds dark transitions without lighting the gap or moving the source", () => {
  const cycle = sweep();
  const slit = { minX: 0.055, maxX: 0.056, minY: 0, maxY: 0.1 };
  const zone = { ...defaultZone(), masks: [slit, slit] };
  const { samples, masked, sourceIndices } = mapZone(cycle, zone);
  assert.equal(masked, 2);
  assert.equal(samples.length, cycle.length + 6);
  assert.deepEqual(cycle, sweep());
  assert.equal(sourceIndices.length, samples.length / 3);
  for (let i = 0; i < samples.length; i += 3) {
    assert.equal(samples[i], cycle[sourceIndices[i / 3] * 3]);
    if (samples[i] >= 3 / 64 && samples[i] <= 4 / 64)
      assert.equal(samples[i + 2], 1);
  }
  assert.deepEqual(mapZone(samples, zone).samples, samples);
  assert.equal(
    mapZone(cycle, { ...zone, masks: [{ ...slit, minY: 0.001 }] }).masked,
    0,
  );
});

/** A projector-local volume must clip its true swept silhouette at positive depth only. */
test("volume projects oblique edges without filling the entire screen-space bounding box", () => {
  const box = { minX: 1, maxX: 1.1, minY: 1, maxY: 1.1, minZ: 2, maxZ: 4 };
  const zone = { ...defaultZone(), exclusions: [box] };
  assert.ok(mapZone(sweep(0.25, 0.3), zone).masked > 0);
  assert.equal(mapZone(sweep(0.25, 0.5), zone).masked, 0);
  assert.ok(zoneError({ ...zone, exclusions: [{ ...box, minZ: 0 }] }));
  assert.ok(zoneError({ ...zone, exclusions: [{ ...box, maxZ: Infinity }] }));
});

/** A cut cannot leave a lone lit sample, nor can its dark lead-in overflow capacity. */
test("isolated fragments go dark and added timing counts against the whole cycle", () => {
  const mask = { minX: 0.02, maxX: 0.12, minY: -1, maxY: 1 };
  const zone = { ...defaultZone(), masks: [mask] };
  assert.equal(mapZone(sweep(), zone).masked, 9);
  const full = new Float32Array(3000);
  for (let i = 2; i < full.length; i += 3) full[i] = 1;
  full.set(sweep());
  assert.throws(
    () =>
      mapZone(full, {
        ...zone,
        masks: [{ ...mask, minX: 0.055, maxX: 0.056 }],
      }),
    /budget/,
  );
});

/** Even a fully masked zone rejects malformed input, excess dwell and fast return jumps. */
test("inhibition cannot hide invalid motion", () => {
  const zone = {
    ...defaultZone(),
    masks: [{ minX: -1, maxX: 1, minY: -1, maxY: 1 }],
  };
  for (const [i, value] of [
    [0, NaN],
    [2, 0],
    [5, 0.5],
    [6, 0.1],
    [33, 0.2],
  ]) {
    const cycle = sweep();
    cycle[i] = value;
    assert.throws(() => mapZone(cycle, zone));
  }
  const held = sweep();
  held[6] = held[9] = 0;
  assert.throws(() => mapZone(held, zone), /dwell/);
  assert.throws(() => mapZone(new Float32Array(2), zone), /triples/);
});
