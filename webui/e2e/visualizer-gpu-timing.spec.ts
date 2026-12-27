// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  annotateBackend,
  expectWithArtifacts,
  openOpticsFixture,
} from "./optics-harness";
import { expect, frontendOnlyTest as test } from "./playwright-fixtures";

/** The real inspector must expose completed elapsed samples through the production render loop. */
test("developer inspector supplies frame-specific elapsed GPU timing", async ({
  page,
}, testInfo) => {
  const errors = await openOpticsFixture(page, "?visualizer:inspector=true");
  const result = await page.evaluate(async () => {
    const { initFeatureFlags } = (
      await window.__nightfallHarness.load("visualizer")
    ).featureFlags;
    const { initRenderer, startRenderLoop, stopRenderLoop, disposeRenderer } = (
      await window.__nightfallHarness.load("visualizer")
    ).renderer;
    const { rendererBackend, retainCanvas } =
      await window.__nightfallHarness.load("optics");
    initFeatureFlags();
    const canvas = document.querySelector("canvas")!;
    canvas.style.width = "400px";
    canvas.style.height = "300px";
    const state = await initRenderer(canvas);
    const backend = rendererBackend(state.renderer);
    try {
      // Elapsed samples come only from timestamp queries; devices without them cannot report any.
      if (!state.renderer.hasFeature("timestamp-query"))
        return { backend, timestampQuery: false as const };
      state.renderer.setSize(400, 300);
      const samples = new Map<number, number>();
      let frames = 0;
      await new Promise<void>((resolve) => {
        startRenderLoop(state, {
          /** Collects completed asynchronous samples without introducing competing GPU readbacks. */
          onFrame(metrics) {
            if (metrics.gpu)
              samples.set(metrics.gpu.id, metrics.gpu.milliseconds);
            if (++frames === 90) {
              stopRenderLoop(state);
              retainCanvas("gpu-timing-frame", canvas);
              resolve();
            }
          },
        });
      });
      return {
        backend,
        timestampQuery: true as const,
        inspector: Boolean(state.inspector),
        samples: [...samples.values()],
      };
    } finally {
      await disposeRenderer(state);
    }
  });
  annotateBackend(testInfo, result.backend);
  test.skip(
    !result.timestampQuery,
    "The GPU device does not support the timestamp-query feature",
  );
  if (!result.timestampQuery) return;
  await expectWithArtifacts(
    testInfo,
    { page, artifacts: { "gpu-timing-samples.json": result } },
    () => {
      expect(errors).toEqual([]);
      expect(result.inspector).toBe(true);
      expect(result.samples.length).toBeGreaterThan(3);
      expect(
        result.samples.every(
          (milliseconds) => Number.isFinite(milliseconds) && milliseconds >= 0,
        ),
      ).toBe(true);
      expect(Math.max(...result.samples)).toBeGreaterThan(0);
    },
  );
});

/** The labels three gives its own passes can change on an upgrade, so real frames must leave no pass without a stage. */
test("each pass of a visualizer frame belongs to a GPU stage", async ({
  page,
}, testInfo) => {
  const errors = await openOpticsFixture(page);
  const result = await page.evaluate(async () => {
    const { renderer: rendererModule, gpuStages } =
      await window.__nightfallHarness.load("visualizer");
    const { initRenderer, startRenderLoop, stopRenderLoop, disposeRenderer } =
      rendererModule;
    const { rendererBackend } = await window.__nightfallHarness.load("optics");
    const { BoxGeometry, Mesh, MeshStandardNodeMaterial } =
      await window.__nightfallHarness.load("three");
    const canvas = document.querySelector("canvas")!;
    const state = await initRenderer(canvas);
    const backend = rendererBackend(state.renderer);
    try {
      if (!state.renderer.hasFeature("timestamp-query"))
        return { backend, timestampQuery: false as const };
      state.renderer.setSize(400, 300);
      // The outline effect only runs its passes while an object is selected.
      const selected = new Mesh(
        new BoxGeometry(),
        new MeshStandardNodeMaterial(),
      );
      state.scene.add(selected);
      state.postProcessing!.outlinePass.selectedObjects = [selected];
      const samples = new Map<number, Record<string, number>>();
      await new Promise<void>((resolve) => {
        startRenderLoop(state, {
          /** Collects per-pass times until enough frames have been read back. */
          onFrame(metrics) {
            if (metrics.gpu?.passes)
              samples.set(metrics.gpu.id, metrics.gpu.passes);
            if (samples.size >= 4) {
              stopRenderLoop(state);
              resolve();
            }
          },
        });
      });
      const passes = [...samples.values()];
      return {
        backend,
        timestampQuery: true as const,
        passes,
        unassigned: [...new Set(passes.flatMap(Object.keys))].filter(
          (label) => gpuStages.gpuStageOf(label) === "other",
        ),
        stages: gpuStages.averageGpuStages(passes),
      };
    } finally {
      await disposeRenderer(state);
    }
  });
  annotateBackend(testInfo, result.backend);
  test.skip(
    !result.timestampQuery,
    "The GPU device does not support the timestamp-query feature",
  );
  if (!result.timestampQuery) return;
  await expectWithArtifacts(
    testInfo,
    { page, artifacts: { "gpu-stages.json": result } },
    () => {
      expect(errors).toEqual([]);
      expect(result.unassigned).toEqual([]);
      for (const stage of [
        "scene",
        "volumetric",
        "bloom",
        "outlines",
        "output",
      ] as const)
        expect(result.stages?.[stage], stage).toBeGreaterThan(0);
    },
  );
});
