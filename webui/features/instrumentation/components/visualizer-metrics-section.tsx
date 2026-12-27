// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { For, Show } from "solid-js";
import { Collapsible } from "../../../components/ui/collapsible";
import type { GpuStageTimes, VisualizerStats } from "../../../state/appStores";
import { formatNumber, getFpsTone, UI_TARGET_FPS } from "../model/metrics";
import { MetricCard, MetricValue, PipelineStep } from "./metric-sections";

/** Stages of a visualizer frame in the order the GPU runs them. */
const GPU_STAGES: readonly { key: keyof GpuStageTimes; label: string }[] = [
  { key: "shadows", label: "Shadows" },
  { key: "scene", label: "Scene" },
  { key: "volumetric", label: "Volumetric" },
  { key: "bloom", label: "Bloom" },
  { key: "outlines", label: "Outlines" },
  { key: "output", label: "Output" },
];

interface VisualizerMetricsSectionProps {
  stats: VisualizerStats | null;
}

/** Presents visualizer render-mode, stage timing, and frame-rate metrics. */
export function VisualizerMetricsSection(props: VisualizerMetricsSectionProps) {
  return (
    <Show when={props.stats}>
      <Collapsible
        lazy
        title="Visualizer"
        contentClass="p-3"
        actions={
          <span class="flex items-center gap-2">
            <span
              class={`rounded px-1.5 py-0.5 text-xs ${
                props.stats?.renderMode === "worker"
                  ? "bg-blue-500/20 text-blue-400"
                  : "bg-amber-500/20 text-amber-400"
              }`}
              title={
                props.stats?.renderMode === "worker"
                  ? "Rendering in worker thread (OffscreenCanvas)"
                  : "Rendering on main thread"
              }
            >
              {props.stats?.renderMode === "worker" ? "Worker" : "Main"}
            </span>
            <MetricValue
              tone={getFpsTone(props.stats?.fps, UI_TARGET_FPS)}
              class="text-xs"
            >
              {formatNumber(props.stats?.fps, 0)} fps
            </MetricValue>
          </span>
        }
      >
        <div class="space-y-3">
          <Show when={(props.stats?.reducedGoboEmitters ?? 0) > 0}>
            <p class="text-xs text-amber-400" role="status">
              Gobo mask limit reached on {props.stats?.reducedGoboEmitters}{" "}
              emitters: additional masks omitted.
            </p>
          </Show>
          <Show when={(props.stats?.reducedPrismEmitters ?? 0) > 0}>
            <p class="text-xs text-amber-400" role="status">
              Prism detail reduced on {props.stats?.reducedPrismEmitters}{" "}
              emitters to stay within the rendering budget.
            </p>
          </Show>
          <Show when={(props.stats?.omittedSurfaceLights ?? 0) > 0}>
            <p class="text-xs text-amber-400" role="status">
              Surface light limit reached: {props.stats?.omittedSurfaceLights}{" "}
              sources omitted.
            </p>
          </Show>
          <div class="grid grid-cols-3 gap-3">
            <MetricCard
              label="FPS"
              value={formatNumber(props.stats?.fps, 0)}
              size="lg"
              tone={getFpsTone(props.stats?.fps, UI_TARGET_FPS)}
            />
            <MetricCard
              label="Total"
              value={formatNumber(props.stats?.totalRenderMs, 2, " ms")}
              size="lg"
            />
            <MetricCard
              label="Update"
              value={formatNumber(props.stats?.updateFixturesMs, 2, " ms")}
            />
          </div>
          <div class="grid grid-cols-2 gap-3">
            <MetricCard
              label="Frame-to-Frame"
              value={formatNumber(props.stats?.frameToFrameMs, 2, " ms")}
            />
            <MetricCard
              label="GPU"
              value={formatNumber(props.stats?.gpuMs, 2, " ms")}
            />
          </div>
          <div class="space-y-2">
            <div class="text-xs text-neutral-400">GPU time per pass</div>
            <div class="flex flex-wrap items-center gap-2">
              <For each={GPU_STAGES}>
                {(stage, index) => (
                  <div class="flex items-center gap-2">
                    <PipelineStep
                      label={stage.label}
                      value={props.stats?.gpuStages?.[stage.key]}
                    />
                    <Show when={index() < GPU_STAGES.length - 1}>
                      <span class="text-gray-400">→</span>
                    </Show>
                  </div>
                )}
              </For>
              <Show when={(props.stats?.gpuStages?.other ?? 0) > 0}>
                <PipelineStep
                  label="Other"
                  value={props.stats?.gpuStages?.other}
                />
              </Show>
            </div>
          </div>
        </div>
      </Collapsible>
    </Show>
  );
}
