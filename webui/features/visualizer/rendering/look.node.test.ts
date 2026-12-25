// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import {
  DEFAULT_VISUALIZER_LOOK,
  exposureScale,
  sanitizeVisualizerLook,
  VISUALIZER_LOOK_LIMITS,
} from "./look";

/** A stored look from an older or corrupt settings object must never reach the shaders as NaN or out of range. */
test("sanitizing a look clamps values and defaults missing or invalid ones", () => {
  assert.deepEqual(sanitizeVisualizerLook(undefined), DEFAULT_VISUALIZER_LOOK);
  assert.deepEqual(
    sanitizeVisualizerLook({
      exposureEv: 99,
      haze: -4,
      hazeVariation: 7,
      bloom: Number.NaN,
    }),
    {
      exposureEv: VISUALIZER_LOOK_LIMITS.exposureEv.max,
      haze: VISUALIZER_LOOK_LIMITS.haze.min,
      hazeVariation: VISUALIZER_LOOK_LIMITS.hazeVariation.max,
      bloom: DEFAULT_VISUALIZER_LOOK.bloom,
    },
  );
  assert.deepEqual(
    sanitizeVisualizerLook("corrupt" as unknown as undefined),
    DEFAULT_VISUALIZER_LOOK,
  );
});

/** Sanitizing must copy, so editing a look can never change the shared default. */
test("sanitizing a look returns a fresh object", () => {
  assert.notEqual(
    sanitizeVisualizerLook(DEFAULT_VISUALIZER_LOOK),
    DEFAULT_VISUALIZER_LOOK,
  );
});

/** Exposure is in photographic stops: zero leaves the image alone and each stop doubles it. */
test("exposure stops double the linear scale", () => {
  assert.equal(exposureScale(0), 1);
  assert.equal(exposureScale(1), 2);
  assert.equal(exposureScale(-2), 0.25);
});
