// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import {
  crossfade,
  generateDrawing,
  generators,
  maxVertices,
  prepareMorph,
  vertexCount,
} from "./vector-geometry";
import { readIlda, readSvg } from "./vector-import";

/** All supported generator settings produce editable normalized geometry at both limits. */
test("vector generators fit the source budget and never author stationary beams", () => {
  for (const shape of generators)
    for (const count of [3, 12]) {
      const drawing = generateDrawing(shape, count, 0x112233);
      assert.ok(vertexCount(drawing) <= maxVertices);
      for (const line of drawing) {
        assert.ok(line.length >= 2);
        assert.notDeepEqual(line[0], line[1]);
        for (const p of line)
          assert.ok(
            Math.abs(p.x) <= 1 && Math.abs(p.y) <= 1 && p.rgb === 0x112233,
          );
      }
      if (shape === "Beam array") assert.equal(drawing.length, count);
      if (shape === "Polygon")
        assert.deepEqual(drawing[0][0], drawing[0].at(-1));
    }
  assert.throws(() => generateDrawing("Polygon", NaN, 0));
});

/** All overlap strokes remain separate so processing adds the corresponding dark travel. */
test("crossfade preserves both stroke orders and tints channels independently", () => {
  const a = generateDrawing("Beam array", 3, 0xff0000);
  const b = generateDrawing("Arc", 3, 0x00ff00);
  assert.equal(crossfade(a, b, 0), a);
  assert.equal(crossfade(a, b, 1), b);
  const overlap = crossfade(a, b, 0.5);
  assert.equal(overlap.length, 4);
  assert.deepEqual(overlap[1][0], { ...a[1][0], rgb: 0x800000 });
  assert.deepEqual(overlap[3][0], { ...b[0][0], rgb: 0x008000 });
});

/** The corner in the incoming path must survive correspondence with a two-point line. */
test("morph resamples by arc length and rejects incompatible paths", () => {
  const a = [
    [
      { x: -1, y: 0, rgb: 0xff0000 },
      { x: 1, y: 0, rgb: 0xff0000 },
    ],
  ];
  const b = [
    [
      { x: -1, y: 0, rgb: 0xff },
      { x: 0, y: 1, rgb: 0xff },
      { x: 1, y: 0, rgb: 0xff },
    ],
  ];
  const interpolate = prepareMorph(a, b);
  assert.ok(interpolate);
  assert.deepEqual(interpolate(0.5)[0][1], { x: 0, y: 0.5, rgb: 0x800080 });
  assert.deepEqual(interpolate(1), b);
  assert.equal(prepareMorph(a, [b[0].slice().reverse()]), null);
  assert.equal(prepareMorph(a, [...b, ...b]), null);
  assert.equal(prepareMorph(a, generateDrawing("Polygon", 3, 0)), null);
  const poly = generateDrawing("Polygon", 5, 0);
  assert.equal(prepareMorph(poly, [poly[0].slice().reverse()]), null);
  b[0][1].rgb = 0;
  assert.equal(prepareMorph(a, b), null);
});

/** A true-color frame with two blue and red strokes separated by a dark record. */
function makeFrame() {
  const bytes = new ArrayBuffer(32 + 8 * 5 + 32);
  const view = new DataView(bytes);
  view.setUint32(0, 0x494c4441);
  view.setUint8(7, 5);
  view.setUint16(24, 5);
  for (let i = 0; i < 5; i++) {
    const at = 32 + 8 * i;
    view.setInt16(at, 8192 * (i - 2));
    view.setInt16(at + 2, -16384);
    view.setUint8(at + 4, i === 2 ? 64 : i === 4 ? 128 : 0);
    view.setUint8(at + (i > 2 ? 7 : 5), 255);
  }
  view.setUint32(72, 0x494c4441);
  return bytes;
}

/** Preserve explicit blanking boundaries, order, and ILDA's blue-green-red byte layout. */
test("ILDA import decodes 2D true-color strokes and refuses malformed or extra frames", () => {
  const bytes = makeFrame();
  const drawing = readIlda(bytes);
  assert.deepEqual(
    drawing.map((line) => line.length),
    [2, 2],
  );
  assert.deepEqual(drawing[0][0], { x: -0.5, y: -0.5, rgb: 0xff });
  assert.deepEqual(drawing[1][1], { x: 0.5, y: -0.5, rgb: 0xff0000 });
  assert.throws(() => readIlda(bytes.slice(0, 71)));
  const view = new DataView(bytes);
  view.setUint16(72 + 24, 1);
  assert.throws(() => readIlda(bytes));
  view.setUint8(7, 1);
  assert.throws(() => readIlda(bytes), /format 5/);
});

/** The SVG loader never sees entity declarations or external stylesheets. */
test("SVG import rejects external XML declarations before parsing", async () => {
  await assert.rejects(readSvg("<!DOCTYPE svg><svg/>"), /external/);
  await assert.rejects(
    readSvg('<?xml-stylesheet type="text/css"?><svg/>'),
    /external/,
  );
});
