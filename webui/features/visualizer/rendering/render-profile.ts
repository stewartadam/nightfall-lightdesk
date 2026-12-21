// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * How emitters are drawn by the two renderers that show fixtures: the visualizer, whose
 * post-processing pipeline ray-marches haze and blooms, and the fixture preview, which
 * draws straight to its canvas with no pipeline.
 */

import {
  EMITTER_RADIANCE,
  UNBLOOMED_EMITTER_RADIANCE,
} from "./emitter-radiance";

/** How the shared emitter batch draws each aperture. */
export type BeamStyle =
  /** Ray-marched single scattering through haze; the only style that projects gobos, prisms and shadows. */
  | { readonly kind: "volumetric" }
  /** Additive cone surfaces shaded to approximate scattering without ray marching or a fog pass. */
  | { readonly kind: "shaded-cone"; readonly segments: number };

/** Every emitter capability that differs between the visualizer and the fixture preview. */
export interface RenderProfile {
  readonly beamStyle: BeamStyle;
  /** Gobo wheel media is decoded and projected into beams and onto surfaces. */
  readonly gobos: boolean;
  /** Prism wheels split apertures into their declared facets instead of a single beam. */
  readonly prismFacets: boolean;
  /** Scale on luminous faces driven at EMITTER_RADIANCE, keeping unbloomed faces from clipping. */
  readonly emitterDisplayGain: number;
}

/** The visualizer: volumetric beams whose HDR faces spread into the pipeline's bloom. */
export const SCENE_RENDER_PROFILE: RenderProfile = {
  beamStyle: { kind: "volumetric" },
  gobos: true,
  prismFacets: true,
  emitterDisplayGain: 1,
};

/**
 * The fixture preview: shaded cones drawn in the preview scene itself, which need no
 * atmospheric pass, and luminous faces at the unbloomed exposure so they do not clip.
 */
export const PREVIEW_RENDER_PROFILE: RenderProfile = {
  // Shaded surfaces reveal faceting, so the cone spends enough segments to read as round.
  beamStyle: { kind: "shaded-cone", segments: 48 },
  gobos: false,
  prismFacets: false,
  emitterDisplayGain: UNBLOOMED_EMITTER_RADIANCE / EMITTER_RADIANCE,
};
