// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { Calibration } from "./laser-calibration";
import { inspectLaserLayers } from "./laser-layer-scan";
import type { LaserLibrary } from "./laser-library";
import { laserPatternAt } from "./laser-reference-scan";
import { inspectLaserScan } from "./laser-scan-inspector";

export interface LaserFrame {
  /** Local virtual bindings are attached only after receipt from the desk. */
  configurations?: Record<string, Calibration>;
  /** Local estimate of the producer epoch, stamped before worker queuing. */
  epochMs?: number;
  generation: number;
  seq: number;
  published_ms: number;
  projectors: Record<string, Record<string, number>>;
}

/** Independent 500 ms virtual deadline, including time waiting to render. */
export function freshLaserFrame(frame: LaserFrame, nowMs: number) {
  const age = nowMs - ((frame.epochMs ?? NaN) + frame.published_ms);
  return age >= 0 && age < 500;
}

export interface LaserAssets {
  generation: number;
  library: LaserLibrary;
}

/** Convert a centered eight-bit offset to a symmetric ±20° deflection. */
export function deflection(level = 0.5): number {
  const step = Math.round(Math.max(0, Math.min(level, 1)) * 255);
  return ((Math.PI / 9) * (step - 128)) / (step < 128 ? 128 : 127);
}

/** Tangent of the optical half-angle shared with the aerial preview. */
export function spread(zoom = 0.5) {
  return Math.tan(((6 + 24 * Math.max(0, Math.min(zoom, 1))) * Math.PI) / 180);
}

/** Map aperture rays to the default virtual zone. Match the preview's YXZ rotation,
 * then project onto a fixed square enclosing the longest possible rotated ray.
 * This is an orthographic simulation only, with no physical calibration. */
export function projectCycle(
  samples: Float32Array,
  controls: Record<string, number>,
) {
  const slope = spread(controls.Zoom);
  const pitch = -deflection(controls.ScanY);
  const yaw = -deflection(controls.ScanX);
  const roll = -Math.PI * 2 * (controls.ScanRotation ?? 0);
  const c = Math.cos(roll),
    s = Math.sin(roll);
  const cp = Math.cos(pitch),
    sp = Math.sin(pitch),
    cy = Math.cos(yaw),
    sy = Math.sin(yaw);
  const radius = Math.sqrt(1 + 2 * spread(1) ** 2);
  for (let i = 0; i < samples.length; i += 3) {
    const x = -samples[i] * slope,
      y = samples[i + 1] * slope;
    const u = x * c - y * s,
      v = x * s + y * c;
    samples[i] = -(u * cy + (v * sp + cp) * sy) / radius;
    samples[i + 1] = (v * cp - sp) / radius;
  }
  return samples;
}

/** Reconstruct one complete motion cycle with the original segment colors for preview. */
export function projectedScan(
  frame: LaserFrame,
  uid: string,
  library: LaserLibrary,
) {
  const control = frame.projectors[uid];
  const scan =
    control.LayerMode >= 0.5
      ? inspectLaserLayers(
          library,
          library.projectors.find((p) => p.fixture_uid === uid)?.layers ?? [],
          (control.ShowTimeMs ?? frame.published_ms) / 1000,
        )
      : inspectLaserScan(laserPatternAt(control.Pattern ?? 0), 30000, 30);
  if (!scan || scan.required > scan.budget) return null;
  return { ...scan, samples: projectCycle(scan.samples, control) };
}

/** Independently reconstruct one complete monochrome motion cycle from compact state. */
export function virtualCycle(
  frame: LaserFrame,
  uid: string,
  library: LaserLibrary,
) {
  const control = frame.projectors[uid];
  if (
    !(control?.Intensity > 0) ||
    !(control.Red > 0 || control.Blue > 0 || control.Green > 0)
  )
    return new Float32Array();
  return projectedScan(frame, uid, library)?.samples ?? null;
}
