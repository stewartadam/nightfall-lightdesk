// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { LaserLayer, LaserLibrary } from "./laser-library";
import {
  inspectPattern,
  type LaserScanInspection,
} from "./laser-scan-inspector";

/** Virtual scan timing shared by the Designer and Visualizer. */
const POINT_RATE = 30_000;
const REFRESH = 30;

/** Charge each return to the source layer, including the last-to-first seam. */
export interface LayerCost {
  id: string;
  points: number;
  travel: number;
  blanked: number;
  dwell: number;
}

/** Preserve every sample of the optimized shape. Uniform scaling only shortens moves. */
function transform(samples: Float32Array, scale: number, angle: number) {
  const radians = ((angle % 360) * Math.PI) / 180;
  const c = Math.cos(radians) * scale;
  const s = Math.sin(radians) * scale;
  for (let i = 0; i < samples.length; i += 3) {
    const x = samples[i];
    const y = samples[i + 1];
    samples[i] = c * x - s * y;
    samples[i + 1] = s * x + c * y;
  }
}

/** Compose complete local cycles in drawing order. Reserve enough blanked travel
 * between independently rotating layers for every phase, including the loop seam.
 * The coordinates describe virtual geometry only, before any device mapping.
 */
export function inspectLaserLayers(
  library: LaserLibrary,
  layers: LaserLayer[],
  seconds: number,
): (LaserScanInspection & { layers: LayerCost[] }) | null {
  if (!Number.isFinite(seconds) || layers.length > 8) return null;
  const scans: {
    id: string;
    scan: LaserScanInspection;
    speed: number;
    gain: number;
    radius: number;
    angle: number;
  }[] = [];
  const ids = new Set<string>();
  for (const layer of layers) {
    const pattern = library.patterns.find((p) => p.id === layer.pattern_id);
    if (!pattern || ids.has(layer.id)) return null;
    ids.add(layer.id);
    if (!layer.intensity) continue;
    const scan = inspectPattern(pattern, POINT_RATE, 1);
    if (!scan?.samples.length) return null;
    // Use unrounded relative phase for timing. Float32 display coordinates
    // can move a constant-length jump across a sample boundary mid-rotation.
    const [startX, startY] = scan.samples;
    const radius = (Math.hypot(startX, startY) * pattern.scale) / 100;
    const angle =
      Math.atan2(startY, startX) +
      ((pattern.rotation + layer.phase) * Math.PI) / 180;
    transform(
      scan.samples,
      pattern.scale / 100,
      pattern.rotation + layer.phase + layer.speed * 6 * seconds,
    );
    scans.push({
      id: layer.id,
      scan,
      speed: layer.speed,
      radius,
      angle,
      gain: layer.intensity / 100,
    });
  }

  let blanked = 0;
  let maxDwell = 0;
  const points: number[] = [];
  const colors: number[] = [];
  const costs: LayerCost[] = [];
  for (const [i, current] of scans.entries()) {
    const { scan, gain } = current;
    for (let j = 0; j < scan.samples.length; j += 3) {
      points.push(scan.samples[j], scan.samples[j + 1], scan.samples[j + 2]);
      const level = scan.samples[j + 2] ? 0 : 255;
      colors.push(
        Math.round((scan.colors?.[j] ?? level) * gain),
        Math.round((scan.colors?.[j + 1] ?? level) * gain),
        Math.round((scan.colors?.[j + 2] ?? level) * gain),
      );
    }
    blanked += scan.blanked;
    maxDwell = Math.max(maxDwell, scan.maxDwell);
    const next = scans[(i + 1) % scans.length];
    const [x, y] = scan.samples;
    const [u, v] = next.scan.samples;
    // Closed cycles end blanked at their first sample. Equal velocities
    // preserve separation, while different velocities can reach opposition.
    const distance =
      current.speed === next.speed
        ? Math.hypot(
            current.radius - next.radius * Math.cos(next.angle - current.angle),
            next.radius * Math.sin(next.angle - current.angle),
          )
        : current.radius + next.radius;
    const intervals = Math.ceil(distance * 16);
    const travel = Math.max(0, intervals - 1);
    costs.push({
      id: current.id,
      points: scan.required + travel,
      travel,
      blanked: scan.blanked + travel,
      dwell: scan.maxDwell,
    });
    for (let step = 1; step < intervals; step++) {
      const fraction = step / intervals;
      points.push(x + (u - x) * fraction, y + (v - y) * fraction, 1);
      colors.push(0, 0, 0);
      blanked++;
    }
  }
  const required = points.length / 3;
  const budget = Math.floor(POINT_RATE / REFRESH);
  return {
    samples: required <= budget ? new Float32Array(points) : new Float32Array(),
    colors: required <= budget ? new Uint8Array(colors) : new Uint8Array(),
    layers: costs,
    required,
    budget,
    blanked,
    maxDwell,
    durationMs: (required * 1000) / POINT_RATE,
    refreshHz: required ? POINT_RATE / required : 0,
  };
}
