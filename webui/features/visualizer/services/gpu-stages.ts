// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { GpuStageTimes } from "../../../state/appStores";

/**
 * Finds the stage a timed pass belongs to. Labels are the output texture names
 * set by the visualizer, or the texture, scene and kernel names three gives the
 * passes of its own effects. A label no stage claims counts as `other`, so the
 * stages still add up to all timed work.
 */
export function gpuStageOf(label: string): keyof GpuStageTimes {
  if (label === "optical-shadow") return "shadows";
  if (label === "scene" || label === "Update Clustered Lights") return "scene";
  if (label === "atmosphere") return "volumetric";
  if (label.startsWith("Unreal Bloom / ")) return "bloom";
  if (label.startsWith("Outline / ")) return "outlines";
  // The tone-mapped image with its outlines, then the antialiased copy to the canvas.
  if (label === "output" || label === "Render Pipeline") return "output";
  return "other";
}

/** Returns a record with no time in any stage. */
function emptyStages(): GpuStageTimes {
  return {
    shadows: 0,
    scene: 0,
    volumetric: 0,
    bloom: 0,
    outlines: 0,
    output: 0,
    other: 0,
  };
}

/**
 * Averages each stage's GPU time over the given samples of per-pass times. A
 * stage that did not run in a sample cost that frame nothing, so it counts as
 * zero there. Returns `undefined` without samples, because unmeasured work is
 * not free.
 */
export function averageGpuStages(
  samples: readonly Record<string, number>[],
): GpuStageTimes | undefined {
  if (samples.length === 0) return undefined;
  const stages = emptyStages();
  for (const passes of samples)
    for (const [label, milliseconds] of Object.entries(passes))
      stages[gpuStageOf(label)] += milliseconds / samples.length;
  return stages;
}
