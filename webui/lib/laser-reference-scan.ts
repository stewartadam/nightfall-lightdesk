// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { loadedWasmBridge } from "./wasm-module";

/** Inclusive upper bounds of the virtual fixture's named Pattern function sets. */
const patternRanges = [
  [25, "fan"],
  [76, "line"],
  [114, "wave"],
  [152, "circle"],
  [216, "tunnel"],
  [255, "disconnected"],
] as const;

/** Fixed virtual paths shared with the native scan processor. */
export type LaserReferencePattern = (typeof patternRanges)[number][1];

/** Match the fixture's discrete eight-bit selector after normalized cue evaluation. */
export function laserPatternAt(level: number): LaserReferencePattern {
  const value = Math.round(level * 255);
  for (const [upper, pattern] of patternRanges) {
    if (value <= upper) return pattern;
  }
  return "disconnected";
}

/**
 * Returns a complete cycle as [x, y, blanked] triples, or null while the
 * visualizer loads the bridge. Cache the result per pattern for rendering.
 * Both endpoint blanking flags must be zero to draw a segment.
 */
export function laserReferenceScan(
  pattern: LaserReferencePattern,
): Float32Array | null {
  return loadedWasmBridge()?.laser_reference_scan(pattern) ?? null;
}
