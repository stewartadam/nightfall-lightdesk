// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * The visualizer's HDR-to-display transform.
 *
 * Stock ACES Filmic mixes each primary into the other channels before compressing every
 * channel on its own, so a bright pure green turns yellow-green and a pure red turns orange.
 * Khronos PBR Neutral keeps hue but subtracts the smallest channel from dark colors, which
 * crushes the dim, slightly blue stage into black-blue and darkens midtones.
 *
 * This transform applies the ACES Filmic curve to a color's brightest channel and scales all
 * three channels by the same factor. Greys, and so lit surfaces and the stage background,
 * map exactly as ACES Filmic maps them, while a saturated source keeps its channel ratios.
 * Light far past the curve's shoulder blends slightly toward white so very hot emitter faces
 * still read as overexposed without changing hue.
 */

import { Fn, float, max, mix, vec3 } from "three/tsl";
import {
  CustomToneMapping,
  type Node,
  type ToneMapping,
  type WebGPURenderer,
} from "three/webgpu";

/** Scale that ACES Filmic applies before its curve, so a scene's midtones match it. */
const ACES_EXPOSURE_SCALE = 1 / 0.6;

/**
 * Strength of the blend toward white for light beyond what the curve can show. Low enough
 * that a full-intensity emitter face keeps a clear tint of its color.
 */
const HIGHLIGHT_DESATURATION = 0.02;

/** Smallest peak used as a divisor, so black stays black instead of dividing by zero. */
const MIN_PEAK = 1e-6;

/** Tone mapping constant the visualizer's renderers use; resolves to {@link huePreservingToneMapping}. */
export const VISUALIZER_TONE_MAPPING: ToneMapping = CustomToneMapping;

/**
 * Stephen Hill's fit of the ACES RRT and ODT curves, applied to one scalar value. On a grey
 * input it reproduces three.js's ACES Filmic output, whose input and output matrices both
 * preserve greys.
 */
const acesCurve = Fn(([value]: [Node<"float">]) => {
  const a = value.mul(value.add(0.0245786)).sub(0.000090537);
  const b = value.mul(value.mul(0.983729).add(0.432951)).add(0.238081);
  return a.div(b).clamp(0, 1);
});

/**
 * Maps linear HDR color to display range with the ACES Filmic curve on the brightest
 * channel, preserving the ratio between channels, then blends light beyond the curve's range
 * toward white of the same brightness.
 */
export const huePreservingToneMapping = Fn(
  ([color, exposure]: [Node<"vec3">, Node<"float">]) => {
    const scaled = color.mul(exposure).mul(ACES_EXPOSURE_SCALE).max(0);
    const peak = max(scaled.r, max(scaled.g, scaled.b));
    const mappedPeak = acesCurve(peak);
    const mapped = scaled.mul(mappedPeak.div(peak.max(MIN_PEAK)));
    const excess = peak.sub(mappedPeak).max(0);
    const whiteness = float(1).sub(
      float(1).div(excess.mul(HIGHLIGHT_DESATURATION).add(1)),
    );
    return mix(mapped, vec3(mappedPeak), whiteness);
  },
);

/**
 * Registers {@link huePreservingToneMapping} as the renderer's custom tone mapping and
 * selects it. Call once per renderer before its first render.
 */
export function applyVisualizerToneMapping(renderer: WebGPURenderer): void {
  renderer.library.addToneMapping(
    (color, exposure) =>
      huePreservingToneMapping(
        color as Node<"vec3">,
        exposure as Node<"float">,
      ),
    CustomToneMapping,
  );
  renderer.toneMapping = VISUALIZER_TONE_MAPPING;
}
