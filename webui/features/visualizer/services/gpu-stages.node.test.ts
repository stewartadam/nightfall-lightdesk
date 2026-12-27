// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { averageGpuStages } from "./gpu-stages";

/** Each pass lands in one stage, and an unknown pass stays visible instead of disappearing from the total. */
test("GPU passes group into stages that keep the whole frame's time", () => {
  assert.deepEqual(
    averageGpuStages([
      {
        "optical-shadow": 1,
        scene: 4,
        "Update Clustered Lights": 0.5,
        atmosphere: 2,
        "Unreal Bloom / Bright": 0.25,
        "Unreal Bloom / Horizontal 0": 0.5,
        "Unreal Bloom / Vertical 4": 0.25,
        "Outline / Edge Detection": 0.125,
        output: 0.5,
        "Render Pipeline": 0.25,
        "new effect": 3,
      },
    ]),
    {
      shadows: 1,
      scene: 4.5,
      volumetric: 2,
      bloom: 1,
      outlines: 0.125,
      output: 0.75,
      other: 3,
    },
  );
});

/** Shadow maps refresh in only some frames, so their average is spread over all sampled frames. */
test("GPU stage averages count a skipped stage as zero and need a sample", () => {
  const stages = averageGpuStages([
    { scene: 2, "optical-shadow": 3 },
    { scene: 4 },
    { scene: 6 },
  ]);
  assert.equal(stages?.scene, 4);
  assert.equal(stages?.shadows, 1);
  assert.equal(averageGpuStages([]), undefined);
});
