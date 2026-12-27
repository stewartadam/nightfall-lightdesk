// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * The adjustable look of the visualizer image. Every value is applied to a running
 * renderer through shader uniforms, so changing one never rebuilds the pipeline.
 */
export interface VisualizerLook {
  /** Display exposure in stops; each stop doubles or halves the brightness of the whole image. */
  exposureEv: number;
  /** Multiplier on how much light the haze scatters toward the camera; 0 hides beams in air. */
  haze: number;
  /** How uneven the haze is; 0 is perfectly smooth, 1 leaves clear pockets between drifting clouds. */
  hazeVariation: number;
  /** Multiplier on the glow around bright sources; 0 removes it. */
  bloom: number;
}

/** The look the visualizer's shading constants were tuned for. */
export const DEFAULT_VISUALIZER_LOOK: VisualizerLook = {
  exposureEv: 0,
  haze: 1,
  hazeVariation: 0.7,
  bloom: 1,
};

/** Bounds on each look value, shared by the settings controls and the stored-value check. */
export const VISUALIZER_LOOK_LIMITS = {
  exposureEv: { min: -3, max: 3 },
  haze: { min: 0, max: 2 },
  hazeVariation: { min: 0, max: 1 },
  bloom: { min: 0, max: 2 },
} as const satisfies Record<keyof VisualizerLook, { min: number; max: number }>;

/**
 * Returns `look` with every value inside its limits, replacing a missing or non-finite
 * value with its default so a corrupt stored setting cannot blank the image.
 */
export function sanitizeVisualizerLook(
  look: Partial<VisualizerLook> | undefined,
): VisualizerLook {
  const result = { ...DEFAULT_VISUALIZER_LOOK };
  for (const key of Object.keys(result) as (keyof VisualizerLook)[]) {
    const value = look?.[key];
    if (typeof value !== "number" || !Number.isFinite(value)) continue;
    const { min, max } = VISUALIZER_LOOK_LIMITS[key];
    result[key] = Math.max(min, Math.min(max, value));
  }
  return result;
}

/** Converts exposure stops into the linear scale the tone mapping multiplies color by. */
export function exposureScale(exposureEv: number): number {
  return 2 ** exposureEv;
}
