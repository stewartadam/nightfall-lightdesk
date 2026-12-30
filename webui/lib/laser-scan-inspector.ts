// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { LaserReferencePattern } from "./laser-reference-scan";
import { loadedWasmBridge } from "./wasm-module";

/** Virtual cycle cost and packed [x, y, blanked] triples, empty on rejection. */
export interface LaserScanInspection {
  samples: Float32Array;
  required: number;
  budget: number;
  blanked: number;
  maxDwell: number;
  durationMs: number;
  refreshHz: number;
}

/** Evaluate an inspector draft once its clock inputs and bridge are ready. */
export function inspectLaserScan(
  pattern: LaserReferencePattern,
  pointsPerSecond: number,
  targetHz: number,
  previewExclusion = false,
): LaserScanInspection | null {
  const bridge = loadedWasmBridge();
  if (
    !bridge ||
    ![pointsPerSecond, targetHz].every(
      (value) => Number.isInteger(value) && value > 0 && value <= 0xffffffff,
    )
  )
    return null;
  const scan = bridge.inspect_laser_scan(
    pattern,
    pointsPerSecond,
    targetHz,
    previewExclusion,
  );
  try {
    return {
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
