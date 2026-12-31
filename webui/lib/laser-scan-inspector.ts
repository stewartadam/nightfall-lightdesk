// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { LaserTiming, LaserVertex } from "../types";
import type { LaserPattern } from "./laser-library";
import type { LaserReferencePattern } from "./laser-reference-scan";
import { loadedWasmBridge } from "./wasm-module";

export type { LaserTiming, LaserVertex } from "../types";

export const defaultTiming: LaserTiming = {
  blankBefore: 0,
  blankAfter: 0,
  cornerDwell: false,
};

/** Virtual cycle cost and packed [x, y, blanked] triples, empty on rejection. */
export interface LaserScanInspection {
  colors?: Uint8Array;
  compensation?: number;
  corners?: number;
  strokes?: number;
  samples: Float32Array;
  required: number;
  budget: number;
  blanked: number;
  maxDwell: number;
  durationMs: number;
  refreshHz: number;
}

/** Reject partial edits before integer conversion at the WASM boundary. */
function validClock(rate: number, hz: number, timing: LaserTiming) {
  return (
    [rate, hz].every((v) => Number.isInteger(v) && v > 0 && v <= 0xffffffff) &&
    [timing.blankBefore, timing.blankAfter].every(
      (v) => Number.isInteger(v) && v >= 0 && v <= 32,
    )
  );
}

/** Evaluate an inspector draft once its clock inputs and bridge are ready. */
export function inspectLaserScan(
  pattern: LaserReferencePattern,
  pointsPerSecond: number,
  targetHz: number,
  previewExclusion = false,
  timing = defaultTiming,
): LaserScanInspection | null {
  const bridge = loadedWasmBridge();
  if (!bridge || !validClock(pointsPerSecond, targetHz, timing)) return null;
  return unpack(
    bridge.inspect_laser_scan_timed(
      pattern,
      pointsPerSecond,
      targetHz,
      previewExclusion,
      timing.blankBefore,
      timing.blankAfter,
      timing.cornerDwell,
    ),
  );
}

/** Keep each stroke ordered and explicitly extinguish light at the preceding endpoint. */
export function inspectVector(
  strokes: LaserVertex[][],
  rate = 30000,
  hz = 30,
  timing = defaultTiming,
): LaserScanInspection | null {
  const bridge = loadedWasmBridge();
  if (!bridge || !validClock(rate, hz, timing) || !strokes.length) return null;
  const triples: number[] = [];
  const colors: number[] = [];
  let vertices = 0;
  for (const stroke of strokes) {
    vertices += stroke.length;
    if (stroke.length < 2 || vertices > 512) return null;
    if (triples.length) {
      triples.push(triples[triples.length - 3], triples[triples.length - 2], 1);
      colors.push(0, 0, 0);
    }
    for (const { x, y, rgb } of stroke) {
      if (
        !(Math.abs(x) <= 1 && Math.abs(y) <= 1) ||
        !Number.isInteger(rgb) ||
        rgb < 0 ||
        rgb > 0xffffff
      )
        return null;
      triples.push(x, y, 0);
      colors.push(rgb >>> 16, (rgb >>> 8) & 255, rgb & 255);
    }
  }
  try {
    return unpack(
      bridge.inspect_laser_path(
        new Float32Array(triples),
        rate,
        hz,
        timing.blankBefore,
        timing.blankAfter,
        timing.cornerDwell,
        new Uint8Array(colors),
      ),
    );
  } catch {
    return null;
  }
}

/** Use the same timed cycle for the library, virtual output and aerial preview. */
export function inspectPattern(pattern: LaserPattern, rate = 30000, hz = 30) {
  return pattern.shape === "vector"
    ? inspectVector(pattern.strokes ?? [], rate, hz, pattern.timing)
    : inspectLaserScan(pattern.shape, rate, hz, false, pattern.timing);
}

/** Transfer owned sample buffers before releasing the temporary Rust result. */
function unpack(
  scan: ReturnType<
    NonNullable<ReturnType<typeof loadedWasmBridge>>["inspect_laser_scan"]
  >,
): LaserScanInspection {
  try {
    return {
      colors: scan.take_colors(),
      compensation: scan.compensation,
      corners: scan.corners,
      strokes: scan.strokes,
      samples: scan.take_samples(),
      required: scan.required,
      budget: scan.budget,
      blanked: scan.blanked,
      maxDwell: scan.max_dwell,
      durationMs: scan.duration_ms,
      refreshHz: scan.refresh_hz,
    };
  } finally {
    scan.free();
  }
}
