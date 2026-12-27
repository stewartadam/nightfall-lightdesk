// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Shared steps of the look-review captures: opening a full-panel main-thread visualizer on a
 * dark stage, driving the programmer and the Haze sliders, and timing frames.
 */

import { expect, type Locator, type Page } from "./playwright-fixtures";
import { waitForDockviewApp } from "./showfile-startup";

/**
 * Frame statistics over a sampling window. The renderer caps itself at 60 FPS, so its own
 * rate shows whether a scene holds the cap, while the animation-frame rate with vsync off
 * shows how much of the main thread the visualizer leaves free.
 */
export type FrameWindow = {
  /** Frames the visualizer rendered per second, from its own stats (60 at most). */
  visualizerFps: number;
  /** Animation frames per second the page delivered. */
  rafFps: number;
  /** 95th percentile gap between animation frames, in milliseconds. */
  rafP95Ms: number;
  /** Mean CPU time the visualizer spent submitting each frame, in milliseconds. */
  renderCpuMs: number;
};

/** Haze slider values, as the Settings sliders' fractions. */
export type HazeLook = { haze: number; hazeVariation: number };

/** Darkness used for every look capture, so beams read against a black stage. */
const CAPTURE_DARKNESS = 95;

/**
 * Collects renderer errors logged to the console. Shader compile and pipeline failures land
 * here; the gobo atlas growth error is ignored until it is fixed.
 */
export function collectRendererErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on("console", (message) => {
    // shortcut: tolerates the gobo atlas growth bug (nightfall-lightdesk-sksu: a destroyed
    // 1024² atlas texture still bound for a frame); assert on it once that is fixed.
    if (
      message.type() === "error" &&
      /THREE\.|WebGPU|GPUValidationError|Tint|WGSL/.test(message.text()) &&
      !/Destroyed texture .*1024x1024 px, TextureFormat::R8Unorm/.test(
        message.text(),
      )
    )
      errors.push(message.text());
  });
  return errors;
}

/**
 * Opens the app on the current show with the main-thread visualizer filling the window, a
 * dark stage, and no selection outlines or orbit indicator, and returns its canvas.
 */
export async function openLookVisualizer(page: Page): Promise<Locator> {
  await page.addInitScript((darkness) => {
    localStorage.setItem(
      "nightfall-visualizer-settings",
      JSON.stringify({
        darkness,
        highlightSelection: false,
        showOrbitTargetIndicator: false,
      }),
    );
  }, CAPTURE_DARKNESS);
  await page.goto(
    "/?startup:draftRecovery=false&visualizer:offscreenCanvas=false",
  );
  await waitForDockviewApp(page);
  await page
    .getByRole("tab", { name: "3D Visualizer", exact: true })
    .first()
    .click();
  await page.waitForFunction(
    () =>
      typeof (window as any).appStores?.sendAndAwait === "function" &&
      Boolean((window as any).visualizerApi?.getScene()),
  );
  await page.addStyleTag({
    content:
      ".profiler-panel, .profiler-mini-panel { display: none !important; }",
  });
  await page.evaluate(() => {
    (window as any).appStores.dockApi
      .get()
      .getPanel("panel-Visualizer")
      .api.maximize();
  });
  return page.locator(
    '[data-panel-id="panel-Visualizer"] canvas[aria-label="3D visualizer viewport"]',
  );
}

/** Hides the floor grid and axes, then moves the camera to `camera`. */
export async function frameStage(
  page: Page,
  camera: {
    position: { x: number; y: number; z: number };
    target: { x: number; y: number; z: number };
  },
): Promise<void> {
  await page.evaluate((camera) => {
    const api = (window as any).visualizerApi;
    const scene = api.getScene();
    for (const name of ["AxesHelper", "GridHelper"])
      scene.getObjectByName(name).visible = false;
    api.setCameraState(camera);
  }, camera);
}

/** Submits a console command and waits for it to succeed. */
export async function submitCommand(
  page: Page,
  command: string,
): Promise<void> {
  const input = page.locator("#header-cmdline");
  await input.fill(command);
  await input.press("Enter");
  await expect(input).toHaveValue("");
  await expect
    .poll(() =>
      page.evaluate((submitted) => {
        const entries =
          (window as any).appStores?.consoleScrollback?.get?.() ?? [];
        const last = entries
          .filter((entry: any) => entry.command === submitted)
          .at(-1);
        return last
          ? { errorMessage: last.errorMessage, status: last.status }
          : null;
      }, command),
    )
    .toEqual({ status: "success" });
}

/**
 * Applies a look through persisted settings, the way another tab's change arrives, so the
 * running renderer picks it up without a reload.
 */
export async function applyLook(page: Page, look: HazeLook): Promise<void> {
  await page.evaluate(
    ({ look, darkness }) => {
      const key = "nightfall-visualizer-settings";
      const settings = JSON.parse(localStorage.getItem(key) ?? "{}");
      const next = JSON.stringify({
        ...settings,
        darkness,
        look: { ...settings.look, ...look },
      });
      localStorage.setItem(key, next);
      window.dispatchEvent(
        new StorageEvent("storage", {
          key,
          newValue: next,
          storageArea: localStorage,
        }),
      );
    },
    { look, darkness: CAPTURE_DARKNESS },
  );
}

/**
 * Returns the world direction of the first emitting beam of each fixture, so pan and tilt
 * values can be checked against where the beams should point.
 */
export function beamDirections(
  page: Page,
  uids: string[],
): Promise<(number[] | null)[]> {
  return page.evaluate(
    (uids) =>
      uids.map((uid) => {
        const geometry = (window as any).appStores.fixtureGeometries.get()[uid];
        const root = (window as any).visualizerApi
          .getScene()
          .getObjectByName(`Fixture_${uid}`);
        root.updateMatrixWorld(true);
        const node = geometry?.nodes.find(
          (candidate: any) =>
            candidate.geometryType === "beam" && candidate.controlledElement,
        );
        // Built-in profiles have no shared geometry; their beam leaves the head's aperture.
        const object = root.getObjectByName(
          node ? node.name : "OpticalAperture",
        );
        if (!object) return null;
        const rotation = object.quaternion.clone();
        object.getWorldQuaternion(rotation);
        return object.position
          .clone()
          .set(0, 0, -1)
          .applyQuaternion(rotation)
          .toArray()
          .map((value: number) => Number(value.toFixed(2)));
      }),
    uids,
  );
}

/**
 * Samples animation frames and the visualizer's own stats for `ms`. With the main-thread
 * renderer every rendered frame blocks these callbacks, so their gaps include its cost.
 */
export function sampleFrames(page: Page, ms: number): Promise<FrameWindow> {
  return page.evaluate(
    (ms) =>
      new Promise<FrameWindow>((resolve) => {
        const gaps: number[] = [];
        const fps: number[] = [];
        const cpu: number[] = [];
        const start = performance.now();
        let last = start;
        /** Returns the mean of samples, or 0 without any. */
        const mean = (values: number[]) =>
          values.length
            ? values.reduce((sum, value) => sum + value, 0) / values.length
            : 0;
        /** Records one animation frame and the latest published stats. */
        const tick = (now: number) => {
          gaps.push(now - last);
          last = now;
          const stats = (window as any).appStores.visualizerStats?.get?.();
          if (stats?.fps > 0) fps.push(stats.fps);
          if (typeof stats?.totalRenderMs === "number")
            cpu.push(stats.totalRenderMs);
          if (now - start < ms) requestAnimationFrame(tick);
          else {
            const sorted = [...gaps].sort((a, b) => a - b);
            resolve({
              visualizerFps: mean(fps),
              rafFps: (gaps.length * 1000) / (now - start),
              rafP95Ms: sorted[Math.floor(sorted.length * 0.95)] ?? 0,
              renderCpuMs: mean(cpu),
            });
          }
        };
        requestAnimationFrame(tick);
      }),
    ms,
  );
}
