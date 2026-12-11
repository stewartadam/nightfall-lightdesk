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
   * Renders a pure-primary LED bar through the production renderer, post-processing and
   * bloom, and checks that every lit pixel keeps the primary's hue: the lit channel
   * dominates and the two unlit channels rise together instead of tinting the color.
   */
  test(`pure ${name} LED bar keeps its hue through tone mapping and glow`, async ({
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
        const { buildSimpleLedBar, updateLedBarColors, disposeLedBar } =
          visualizer.ledBarRenderer;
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
          const elements = Array.from({ length: 60 }, (_, i) => ({
            label: String(i),
            parameters: [],
          }));
          const fixture = buildSimpleLedBar("hue", elements);
          cleanup.push(() => disposeLedBar(fixture));
          fixture.group.rotation.x = -Math.PI / 2;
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
          updateLedBarColors(fixture, colors);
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
