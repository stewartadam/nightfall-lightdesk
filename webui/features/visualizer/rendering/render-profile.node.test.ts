// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import {
  EMITTER_RADIANCE,
  UNBLOOMED_EMITTER_RADIANCE,
} from "./emitter-radiance";
import { PREVIEW_RENDER_PROFILE, SCENE_RENDER_PROFILE } from "./render-profile";

/** Masks and prism splits are only sampled by the ray-marched volume, so the cone profile must not request them. */
test("only volumetric beams project gobos and prisms", () => {
  for (const profile of [SCENE_RENDER_PROFILE, PREVIEW_RENDER_PROFILE]) {
    const volumetric = profile.beamStyle.kind === "volumetric";
    assert.equal(profile.gobos, volumetric);
    assert.equal(profile.prismFacets, volumetric);
  }
});

/** The preview has no bloom pass, so faces driven at full HDR radiance would clip unless their exposure drops to the unbloomed level. */
test("emitter display gain compensates for the preview's missing bloom pass", () => {
  assert.equal(
    EMITTER_RADIANCE * SCENE_RENDER_PROFILE.emitterDisplayGain,
    EMITTER_RADIANCE,
  );
  assert.equal(
    EMITTER_RADIANCE * PREVIEW_RENDER_PROFILE.emitterDisplayGain,
    UNBLOOMED_EMITTER_RADIANCE,
  );
});
