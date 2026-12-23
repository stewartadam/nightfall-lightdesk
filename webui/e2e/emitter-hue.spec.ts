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

/**
 * Largest 8-bit difference allowed between the two unlit channels of a primary-colored
 * emitter. A hue-preserving output transform moves them together as it rolls a bright
 * source toward white; ACES Filmic pushed red 140 levels above blue on a pure green face.
 */
const OFF_CHANNEL_TOLERANCE = 3;

/** Pure primaries an operator sets on an RGB fixture, with the channel each one lights. */
const PRIMARIES = [
  { name: "red", lit: 0, off: [1, 2] },
  { name: "green", lit: 1, off: [0, 2] },
  { name: "blue", lit: 2, off: [0, 1] },
] as const;

for (const { name, lit, off } of PRIMARIES) {
  /**
   * Renders a pure-primary GDTF pixel bar through the production renderer, post-processing and
   * bloom, and checks that every lit pixel keeps the primary's hue: the lit channel
   * dominates and the two unlit channels rise together instead of tinting the color.
   */
  test(`pure ${name} pixel bar keeps its hue through tone mapping and glow`, async ({
    page,
  }, testInfo) => {
    const errors = await openOpticsFixture(page);
    const result = await page.evaluate(
      async ({ lit, off, name }) => {
        const T = await window.__nightfallHarness.load("three");
        const { readPixels, renderFrames, retainCanvas, verifyBackend } =
          await window.__nightfallHarness.load("optics");
        const visualizer = await window.__nightfallHarness.load("visualizer");
        const { createRenderer } = visualizer.renderer;
        const {
          createPostProcessing,
          renderWithPostProcessing,
          disposePostProcessing,
        } = visualizer.postProcessing;
        const {
          buildGeometryTree,
          disposeFixtureInstance,
          updateEmitterColors,
        } = visualizer.geometryBuilder;
        const renderer = createRenderer({
          canvas: document.querySelector("canvas")!,
          devicePixelRatio: 1,
        });
        // Releases GPU resources in reverse creation order even when a capture throws.
        const cleanup: (() => void)[] = [() => renderer.dispose()];
        try {
          renderer.setSize(500, 400);
          await renderer.init();
          const backend = await verifyBackend(renderer, undefined);
          const scene = new T.Scene();
          scene.background = new T.Color(0);
          const camera = new T.PerspectiveCamera(40, 1.25, 0.1, 20);
          const { emitterGridGeometry } =
            await window.__nightfallHarness.load("optics");
          const geometry = emitterGridGeometry({ columns: 60, pitch: 0.0167 });
          const elements = geometry.nodes.map((_, i) => ({
            label: String(i),
            parameters: [],
          }));
          const fixture = buildGeometryTree("hue", geometry, elements);
          cleanup.push(() => disposeFixtureInstance(fixture));
          // GDTF cells emit along local -Z; turn them to face the camera on +Z.
          fixture.group.rotation.x = Math.PI;
          scene.add(fixture.group);
          const channels = [0, 0, 0];
          channels[lit] = 1;
          const colors = new Map(
            elements.map((element) => [
              element.label,
              {
                red: channels[0],
                green: channels[1],
                blue: channels[2],
                intensity: 1,
              },
            ]),
          );
          updateEmitterColors(fixture, colors);
          const bounds = new T.Box3().setFromObject(fixture.group);
          const center = bounds.getCenter(new T.Vector3());
          camera.position.set(center.x, center.y, center.z + 2);
          camera.lookAt(center);
          const pipeline = createPostProcessing(renderer, scene, camera);
          cleanup.push(() => disposePostProcessing(pipeline));
          await renderFrames(renderer, 4, () =>
            renderWithPostProcessing(pipeline),
          );
          retainCanvas(`${name}-bar`, renderer.domElement);
          const pixels = readPixels(renderer.domElement);
          let litPixels = 0;
          let offChannelSpread = 0;
          let litNotDominant = 0;
          for (let i = 0; i < pixels.length; i += 4) {
            const value = [pixels[i], pixels[i + 1], pixels[i + 2]];
            if (Math.max(...value) < 10) continue;
            litPixels++;
            offChannelSpread = Math.max(
              offChannelSpread,
              Math.abs(value[off[0]] - value[off[1]]),
            );
            if (value[lit] < Math.max(value[off[0]], value[off[1]]))
              litNotDominant++;
          }
          return { backend, litPixels, offChannelSpread, litNotDominant };
        } finally {
          for (const release of cleanup.reverse()) release();
        }
      },
      { lit, off: [...off] as [number, number], name },
    );
    annotateBackend(testInfo, result.backend);
    await expectWithArtifacts(
      testInfo,
      { page, artifacts: { [`${name}-hue.json`]: result } },
      () => {
        expect(errors).toEqual([]);
        expect(result.litPixels).toBeGreaterThan(500);
        expect(result.litNotDominant).toBe(0);
        expect(result.offChannelSpread).toBeLessThanOrEqual(
          OFF_CHANNEL_TOLERANCE,
        );
      },
    );
  });
}

/** Linear grey levels from a dim stage surface up to a brightly lit one. */
const GREY_LEVELS = [0.005, 0.02, 0.05, 0.1, 0.18, 0.3, 0.5, 1];

/** Largest 8-bit difference allowed between the visualizer's transform and ACES Filmic on grey. */
const GREY_TOLERANCE = 2;

/**
 * Renders flat grey patches with the visualizer's tone mapping and with stock ACES Filmic,
 * and checks that they match, so unlit and dimly lit parts of the stage keep the brightness
 * they had while saturated light changes only in hue.
 */
test("visualizer tone mapping matches ACES Filmic on greys", async ({
  page,
}, testInfo) => {
  const errors = await openOpticsFixture(page);
  const result = await page.evaluate(async (levels) => {
    const T = await window.__nightfallHarness.load("three");
    const { readPixels, renderFrames, verifyBackend } =
      await window.__nightfallHarness.load("optics");
    const visualizer = await window.__nightfallHarness.load("visualizer");
    const { createRenderer } = visualizer.renderer;
    const { VISUALIZER_TONE_MAPPING } = visualizer.toneMapping;
    const renderer = createRenderer({
      canvas: document.querySelector("canvas")!,
      devicePixelRatio: 1,
    });
    try {
      renderer.setSize(levels.length * 20, 20);
      await renderer.init();
      const backend = await verifyBackend(renderer, undefined);
      const scene = new T.Scene();
      const camera = new T.OrthographicCamera(0, levels.length, 1, 0, -1, 1);
      levels.forEach((level, i) => {
        const patch = new T.Mesh(
          new T.PlaneGeometry(1, 1),
          new T.MeshBasicMaterial({ color: new T.Color(level, level, level) }),
        );
        patch.position.set(i + 0.5, 0.5, 0);
        scene.add(patch);
      });
      /** Renders the patches with one tone mapping and reads each patch's center pixel. */
      const capture = async (toneMapping: number) => {
        renderer.toneMapping = toneMapping as typeof renderer.toneMapping;
        await renderFrames(renderer, 3, () => renderer.render(scene, camera));
        const pixels = readPixels(renderer.domElement);
        return levels.map((_, i) => {
          const offset = (10 * levels.length * 20 + i * 20 + 10) * 4;
          return [pixels[offset], pixels[offset + 1], pixels[offset + 2]];
        });
      };
      const visualizerGreys = await capture(VISUALIZER_TONE_MAPPING);
      const acesGreys = await capture(T.ACESFilmicToneMapping);
      return { backend, visualizerGreys, acesGreys };
    } finally {
      renderer.dispose();
    }
  }, GREY_LEVELS);
  annotateBackend(testInfo, result.backend);
  await expectWithArtifacts(
    testInfo,
    { page, artifacts: { "greys.json": result } },
    () => {
      expect(errors).toEqual([]);
      for (const [i, grey] of result.visualizerGreys.entries()) {
        for (const [channel, value] of grey.entries()) {
          expect(
            Math.abs(value - result.acesGreys[i][channel]),
            `level ${GREY_LEVELS[i]} channel ${channel}`,
          ).toBeLessThanOrEqual(GREY_TOLERANCE);
        }
      }
      expect(result.acesGreys[4][0]).toBeGreaterThan(100);
    },
  );
});
