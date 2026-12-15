// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import type { Locator, Page } from "@playwright/test";
import {
  DEMO_SHOWFILE_PATH,
  parseDemoShowfile,
  readCheckedInDemoShowfile,
} from "./demo-showfile";
import { expect, frontendOnlyTest as test } from "./playwright-fixtures";
import { waitForDockviewApp } from "./showfile-startup";

/** Lo-fi timeline in the generated sample show; its rainbow pulse runs through the groove. */
const DEMO_TIMELINE_LABEL = "Lo-fi";
const DEMO_FX_CLIP_LABEL = "Pastel Rainbow Pulse";
const DEMO_CUE_LABEL = "Red 100%";
/** RGB pixel tape and moving spot fixture IDs patched by the sample rig. */
const DEMO_RGB_FIXTURE_ID = 310;
const DEMO_SPOT_FIXTURE_ID = 501;
/**
 * Budget for the embedded runtime to fetch and apply the multi-megabyte demo show. CI runs
 * one browser per core, so a cold load can take far longer than the default expect timeout.
 */
const DEMO_SHOW_LOAD_TIMEOUT_MS = 45_000;

// Every test loads the full sample rig before it starts, which can use most of the default budget.
test.describe.configure({ timeout: 90_000 });

/** Read the domain collection sizes the embedded runtime should load from the demo showfile. */
async function readDemoShowfileCounts() {
  const showfile = await readCheckedInDemoShowfile();
  const timeline = showfile.timelines.find(
    (entry: any) => entry.identifiers.label === DEMO_TIMELINE_LABEL,
  );
  return {
    fixtureCount: showfile.fixtures.length,
    groupCount: showfile.groups.length,
    cueCount: showfile.cues.length,
    sequenceCount: showfile.sequences.length,
    clipCount: showfile.clips.length,
    fxCount: showfile.fx.length,
    markerCount: timeline.markers.length,
    regionCount: timeline.regions.length,
  };
}

/** Reads playback diagnostics independently of the visible shell controls. */
async function readDemoAudioState(page: Page) {
  return page.evaluate(() =>
    (window as any).appStores.browserDemoAudioState.get(),
  );
}

/** Install the production-like CSP and record bootstrap and backend transport. */
async function prepareEmbeddedPage(page: Page): Promise<{
  audioRequests: string[];
  backendRequests: string[];
  showfileRequests: string[];
}> {
  const audioRequests: string[] = [];
  const backendRequests: string[] = [];
  const showfileRequests: string[] = [];
  page.on("request", (request) => {
    const url = new URL(request.url());
    if (
      url.pathname.startsWith("/api/") ||
      (request.resourceType() === "websocket" && url.pathname === "/ws")
    ) {
      backendRequests.push(request.url());
    }
    if (url.pathname.endsWith(`/${DEMO_SHOWFILE_PATH}`)) {
      showfileRequests.push(request.url());
    }
    if (/\.(mp3|wav|m4a|mp4)$/i.test(url.pathname)) {
      audioRequests.push(request.url());
    }
  });
  await page.route("**/*", async (route) => {
    if (route.request().resourceType() !== "document") {
      await route.fallback();
      return;
    }
    const response = await route.fetch();
    const html = await response.text();
    const devScriptHashes =
      process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE === "preview"
        ? []
        : Array.from(
            html.matchAll(
              /<script\b(?![^>]*\bsrc\s*=)[^>]*>([\s\S]*?)<\/script>/gi,
            ),
            ([, script]) =>
              `'sha256-${createHash("sha256").update(script).digest("base64")}'`,
          );
    await route.fulfill({
      response,
      headers: {
        ...response.headers(),
        "content-security-policy": `default-src 'self'; script-src 'self' 'wasm-unsafe-eval' ${devScriptHashes.join(" ")}; worker-src 'self' blob:; connect-src 'self' blob:; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; font-src 'self' data:`,
      },
    });
  });
  return { audioRequests, backendRequests, showfileRequests };
}

/** Read the deterministic domain state and runtime capabilities exposed to the UI. */
async function readDemoState(page: Page) {
  return page.evaluate((timelineLabel) => {
    const stores = (window as any).appStores;
    const values = (storeName: string) =>
      Object.values(stores?.[storeName]?.get?.() ?? {});
    const timeline = values("timelines").find(
      (entry: any) => entry?.identifiers?.label === timelineLabel,
    ) as any;
    return {
      capabilities: stores?.runtimeCapabilities?.get?.() ?? null,
      fixtureCount: values("fixtures").length,
      groupCount: values("groups").length,
      cueCount: values("cues").length,
      sequenceCount: values("sequences").length,
      clipCount: values("clips").length,
      fxCount: values("fx").length,
      timelineUid: timeline?.identifiers?.uid ?? null,
      markerCount: timeline?.markers?.length ?? 0,
      regionCount: timeline?.regions?.length ?? 0,
      audioPath: timeline?.audio_path ?? null,
      resyncComplete: stores?.resyncComplete?.() ?? false,
    };
  }, DEMO_TIMELINE_LABEL);
}

/**
 * Clicks `trigger` to start Reset demo and confirms it in the dialog a demo with browser
 * storage shows first.
 */
async function resetDemo(page: Page, trigger: Locator): Promise<void> {
  await trigger.click();
  await page
    .getByRole("dialog", { name: "Reset demo?" })
    .getByRole("button", { name: "Reset demo", exact: true })
    .click();
}

/**
 * Wait for the shell to become interactive and for the embedded runtime to publish the demo
 * show's Lo-fi timeline, so later assertions can use the default expect timeout.
 */
async function waitForDemoShow(page: Page): Promise<void> {
  await waitForDockviewApp(page);
  await expect
    .poll(async () => (await readDemoState(page)).timelineUid, {
      timeout: DEMO_SHOW_LOAD_TIMEOUT_MS,
    })
    .toBeTruthy();
}

/** Open a playback workspace independent of the bundled showfile's saved panel layout. */
async function openDemoTimeline(
  page: Page,
  timelineUid: string,
): Promise<void> {
  await waitForDockviewApp(page);
  await page.evaluate((uid) => {
    const api = (window as any).appStores?.dockApi?.get?.();
    if (!api) throw new Error("Dockview was unavailable");
    api.clear();
    api.addPanel({
      id: `browser-demo-timeline-${uid}`,
      component: "Timeline",
      title: "Demo Timeline",
      params: { initialTimelineUid: uid },
    });
  }, timelineUid);
  await expect(
    page.locator(
      `[data-timeline-surface="true"][data-timeline-uid="${timelineUid}"]`,
    ),
  ).toBeVisible();
}

/** Open the clip list beside the timeline and return the seeded FX clip UID. */
async function openDemoClips(page: Page, timelineUid: string): Promise<string> {
  const clipUid = await page.evaluate(
    ({ uid, clipLabel }) => {
      const stores = (window as any).appStores;
      const entry = Object.values(stores.clips.get()).find(
        (candidate: any) => candidate[0].identifiers.label === clipLabel,
      ) as any;
      if (!entry) throw new Error(`Seeded ${clipLabel} clip was unavailable`);
      stores.dockApi.get().addPanel({
        id: "browser-demo-clips",
        component: "ClipList",
        title: "Clips",
        params: { initialPanelId: "browser-demo-clips" },
        position: {
          referencePanel: `browser-demo-timeline-${uid}`,
          direction: "right",
        },
      });
      return entry[0].identifiers.uid;
    },
    { uid: timelineUid, clipLabel: DEMO_FX_CLIP_LABEL },
  );
  await expect(
    page.locator(
      '[data-panel-kind="clips"][data-panel-id="browser-demo-clips"]',
    ),
  ).toBeVisible();
  return clipUid;
}

/** Return the current linked timecode position for the seeded timeline. */
async function timelinePositionMs(page: Page, timelineUid: string) {
  return page.evaluate((uid) => {
    const stores = (window as any).appStores;
    const timeline = stores.timelines.get()[uid];
    const state = stores.timecodes.get()[timeline.timecode_uid]?.[1];
    const duration = state?.current_time ?? { secs: 0, nanos: 0 };
    return duration.secs * 1_000 + duration.nanos / 1_000_000;
  }, timelineUid);
}

/** Submit a programmer expression through the visible product command bar. */
async function submitCommand(page: Page, command: string): Promise<void> {
  const input = page.locator("#header-cmdline");
  await input.fill(command);
  await input.press("Enter");
  await expect(input).toHaveValue("");
  await expect
    .poll(() =>
      page.evaluate((submittedCommand) => {
        const entries =
          (window as any).appStores?.consoleScrollback?.get?.() ?? [];
        const matches = entries.filter(
          (entry: any) => entry.command === submittedCommand,
        );
        const last = matches[matches.length - 1];
        return last
          ? { errorMessage: last.errorMessage, status: last.status }
          : null;
      }, command),
    )
    .toEqual({ status: "success" });
}

/** Return the stable UUID for one seeded demo fixture by its fixture ID. */
async function fixtureUidById(page: Page, fixtureId: number): Promise<string> {
  return page.evaluate((id) => {
    const stores = (window as any).appStores;
    const fixture = Object.values(stores.fixtures.get()).find(
      (candidate: any) => candidate.identifiers.id === id,
    ) as any;
    if (!fixture) throw new Error(`Demo fixture ${id} was unavailable`);
    return fixture.identifiers.uid;
  }, fixtureId);
}

/** Report whether the browser can create a WebGL context for the visualizer. */
async function supportsVisualizerWebGl(page: Page): Promise<boolean> {
  return page.evaluate(() => {
    const canvas = document.createElement("canvas");
    return Boolean(canvas.getContext("webgl2") ?? canvas.getContext("webgl"));
  });
}

/** Activate the normal visualizer panel and wait for the seeded rig to render. */
async function activateVisualizer(page: Page): Promise<void> {
  await page.evaluate(() => {
    const stores = (window as any).appStores;
    const api = stores.dockApi.get();
    let panel = api.getPanel("panel-Visualizer");
    if (!panel) {
      panel = api.addPanel({
        id: "panel-Visualizer",
        component: "Visualizer",
        title: "3D Visualizer",
        params: {},
      });
    }
    panel.api.setActive();
    panel.focus();
  });
  const panel = page.locator('[data-panel-id="panel-Visualizer"]');
  await expect(panel).toBeVisible();
  await expect(panel.locator("canvas").first()).toBeVisible();
  await expect
    .poll(
      () =>
        page.evaluate(() =>
          Boolean((window as any).visualizerApis?.["panel-Visualizer"]),
        ),
      // The renderer worker and its scene start cold, like the demo show itself.
      { timeout: DEMO_SHOW_LOAD_TIMEOUT_MS },
    )
    .toBe(true);
}

/** Read representative programmer output values for fixture one. */
async function readProgrammerOutput(page: Page, fixtureUid: string) {
  return page.evaluate((uid) => {
    const stores = (window as any).appStores;
    const row = stores.parameters.get().get(uid);
    return {
      intensity: Number(row?.raw?.Intensity ?? 0),
      red: Number(row?.raw?.Red ?? 0),
      green: Number(row?.raw?.Green ?? 0),
      blue: Number(row?.raw?.Blue ?? 0),
      pan: Number(row?.raw?.Pan ?? 0),
      tilt: Number(row?.raw?.Tilt ?? 0),
    };
  }, fixtureUid);
}

/** Store a visibly renamed sample cue through the correlated cue command lifecycle. */
async function renameDemoCue(page: Page): Promise<string> {
  return page.evaluate(async (cueLabel) => {
    const stores = (window as any).appStores;
    const cue = Object.values(stores.cues.get()).find(
      (candidate: any) => candidate.identifiers.label === cueLabel,
    ) as any;
    if (!cue) throw new Error(`Seeded ${cueLabel} cue was unavailable`);
    const result = await stores.sendAndAwait({
      module: "CueCommand",
      command: {
        type: "StoreCue",
        data: {
          ...cue,
          identifiers: { ...cue.identifiers, label: `Edited ${cueLabel}` },
        },
      },
    });
    if (result.outcome.type !== "Succeeded") {
      throw new Error(`Unable to edit demo cue: ${JSON.stringify(result)}`);
    }
    return cue.identifiers.uid;
  }, DEMO_CUE_LABEL);
}

/** Seek the timeline's linked timecode through its normal command module. */
async function seekTimeline(
  page: Page,
  timelineUid: string,
  positionMs: number,
): Promise<void> {
  await page.evaluate(
    async ({ uid, nextPositionMs }) => {
      const stores = (window as any).appStores;
      const timeline = stores.timelines.get()[uid];
      const timecode = stores.timecodes.get()[timeline.timecode_uid]?.[0];
      if (!timecode) throw new Error("Demo timeline timecode was unavailable");
      const result = await stores.sendAndAwait({
        module: "TimecodeCommand",
        command: {
          type: "SeekTimecode",
          data: {
            id: timecode.identifiers.id,
            position: {
              secs: Math.floor(nextPositionMs / 1_000),
              nanos: (nextPositionMs % 1_000) * 1_000_000,
            },
          },
        },
      });
      if (result.outcome.type !== "Succeeded") {
        throw new Error(
          `Unable to seek demo timeline: ${JSON.stringify(result)}`,
        );
      }
    },
    { uid: timelineUid, nextPositionMs: positionMs },
  );
  await expect
    .poll(() => timelinePositionMs(page, timelineUid))
    .toBeCloseTo(positionMs, -1);
}

/** Verify the full product UI edits and plays its sample without native services. */
test("embedded demo edits and plays the sample without backend traffic", async ({
  baseURL,
  browserName,
  page,
}, testInfo) => {
  if (
    browserName === "chromium" &&
    process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE !== "preview"
  ) {
    // Routed document responses need loopback access for Vite's HMR WebSocket.
    await page
      .context()
      .grantPermissions(["local-network-access"], { origin: baseURL });
  }
  const pageErrors: string[] = [];
  const consoleErrors: string[] = [];
  page.on("pageerror", (error) => {
    // The demo show's saved layout mounts the 3D visualizer, which headless Firefox
    // cannot give a WebGL context; Chromium covers visualizer rendering.
    if (browserName === "firefox" && /this\.gl is null/.test(error.message)) {
      return;
    }
    pageErrors.push(error.stack ?? error.message);
  });
  page.on("console", (message) => {
    const text = message.text();
    // The visualizer initializes its renderer eagerly and logs the missing WebGL
    // context as a caught initialization failure rather than a page error, then
    // its panel gives up and logs the error it shows in place of the scene.
    if (
      browserName === "firefox" &&
      (text.includes("Failed to initialize renderer") ||
        text.includes("[visualizer-error-boundary] Visualizer error"))
    ) {
      return;
    }
    if (message.type() === "error") {
      consoleErrors.push(text);
    }
  });
  const { audioRequests, backendRequests, showfileRequests } =
    await prepareEmbeddedPage(page);
  const expectedCounts = await readDemoShowfileCounts();
  const demoBasePath =
    process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE === "preview"
      ? "/demo/app/?startup:draftRecovery=false&e2e=1"
      : "/?engine=embedded-demo&startup:draftRecovery=false&e2e=1";
  const demoPath = `${demoBasePath}${
    browserName === "firefox"
      ? "&visualizer:offscreenCanvas=false&visualizer:defaultPanel=false"
      : ""
  }`;
  await page.addInitScript(() => {
    localStorage.setItem("nightfall.currentShowfileName", "local-show");
  });
  await page.goto(demoPath);
  await waitForDemoShow(page);

  await expect(
    page
      .getByRole("region", { name: "Application status bar" })
      .getByTestId("browser-demo-banner"),
  ).toBeVisible();
  await expect(
    page
      .getByRole("navigation", { name: "Global" })
      .getByRole("img", { name: "nightfall demo" }),
  ).toBeVisible();
  await expect(page.getByTestId("browser-demo-audio-status")).toHaveCount(0);
  await expect(page.getByTestId("status-build-name")).toHaveCount(0);
  await expect(page.getByTestId("status-showfile-name")).toHaveText(
    "nightfall-demo",
  );
  await expect(page.getByTestId("browser-demo-banner")).toHaveText(
    "Reset demo",
  );
  await expect
    .poll(async () => ({
      ...(await readDemoState(page)),
      consoleErrors,
      pageErrors,
    }))
    .toMatchObject({
      capabilities: {
        runtime_mode: "EmbeddedDemo",
        disk_storage: true,
        fx_modules: "Unavailable",
        timeline_audio: "BundledBrowser",
        network_dmx_output: false,
        usb_dmx_output: false,
      },
      ...expectedCounts,
      consoleErrors: [],
      pageErrors: [],
    });
  const initialState = await readDemoState(page);
  expect(initialState.timelineUid).toBeTruthy();
  expect(initialState.audioPath).toMatch(
    new RegExp(`^timeline-audio/${initialState.timelineUid}/[^/]+$`),
  );
  const loadedShowfileUrl = showfileRequests[0];
  if (!initialState.audioPath || !loadedShowfileUrl) {
    throw new Error("Embedded showfile audio metadata was unavailable");
  }
  const expectedAudioUrl = new URL(initialState.audioPath, loadedShowfileUrl)
    .href;

  const rgbFixtureUid = await fixtureUidById(page, DEMO_RGB_FIXTURE_ID);
  const spotFixtureUid = await fixtureUidById(page, DEMO_SPOT_FIXTURE_ID);
  const visualizerSupported =
    browserName !== "firefox" && (await supportsVisualizerWebGl(page));
  if (visualizerSupported) {
    await activateVisualizer(page);
  } else {
    testInfo.annotations.push({
      type: "browser-capability",
      description:
        browserName === "firefox"
          ? "Headless Firefox cannot reliably create the Babylon WebGL context; Chromium covers 3D visualizer activation"
          : "WebGL unavailable; skipped 3D visualizer activation",
    });
  }
  await submitCommand(
    page,
    `fix ${DEMO_RGB_FIXTURE_ID} @ 65 red @ 80 green @ 10 blue @ 30`,
  );
  await submitCommand(
    page,
    `fix ${DEMO_SPOT_FIXTURE_ID} @ 65 pan @ 20 tilt @ 70`,
  );
  await expect
    .poll(async () => {
      const rgb = await readProgrammerOutput(page, rgbFixtureUid);
      const spot = await readProgrammerOutput(page, spotFixtureUid);
      return (
        rgb.intensity > 0 &&
        rgb.red > rgb.blue &&
        rgb.blue > rgb.green &&
        spot.intensity > 0 &&
        spot.tilt > spot.pan
      );
    })
    .toBe(true);
  const rgbOutput = await readProgrammerOutput(page, rgbFixtureUid);
  const spotOutput = await readProgrammerOutput(page, spotFixtureUid);
  await page.waitForTimeout(250);
  expect(await readProgrammerOutput(page, rgbFixtureUid)).toEqual(rgbOutput);
  expect(await readProgrammerOutput(page, spotFixtureUid)).toEqual(spotOutput);
  if (visualizerSupported) {
    await page
      .locator('[data-panel-id="panel-Visualizer"]')
      .screenshot({ path: testInfo.outputPath("browser-demo-visualizer.png") });
  }

  const editedCueUid = await renameDemoCue(page);
  await expect
    .poll(() =>
      page.evaluate(
        (uid) => (window as any).appStores.cues.get()[uid]?.identifiers?.label,
        editedCueUid,
      ),
    )
    .toBe(`Edited ${DEMO_CUE_LABEL}`);

  await openDemoTimeline(page, initialState.timelineUid);
  const fxClipUid = await openDemoClips(page, initialState.timelineUid);
  const fxActiveIndicator = page
    .locator('[data-panel-kind="clips"][data-panel-id="browser-demo-clips"]')
    .locator(`[data-clip-active-indicator="${fxClipUid}"]`);
  await expect(fxActiveIndicator).toHaveCount(0);

  const surface = page.locator(
    `[data-timeline-surface="true"][data-timeline-uid="${initialState.timelineUid}"]`,
  );
  const waveform = surface.locator(".waveform-container");
  await expect(waveform).toBeVisible();
  await expect
    .poll(async () => ({
      consoleErrors,
      state: await waveform.getAttribute("data-waveform-state"),
    }))
    .toEqual({ consoleErrors: [], state: "decoded" });

  await surface.getByRole("button", { name: "Drop marker" }).click();
  await expect
    .poll(async () => (await readDemoState(page)).markerCount)
    .toBe(expectedCounts.markerCount + 1);

  await surface.getByRole("button", { name: "Play timeline" }).click();
  await expect
    .poll(() => readDemoAudioState(page))
    .toMatchObject({ status: "playing" });
  await expect.poll(() => audioRequests).toContain(expectedAudioUrl);
  await expect
    .poll(() => timelinePositionMs(page, initialState.timelineUid))
    .toBeGreaterThan(250);

  await expect
    .poll(async () => {
      return page.evaluate(() => {
        const rows = Array.from(
          (window as any).appStores.parameters.get().values(),
        ) as any[];
        return rows.filter((row) => Number(row.raw?.Intensity ?? 0) > 0).length;
      });
    })
    .toBeGreaterThan(0);

  await surface.getByRole("button", { name: "Pause timeline" }).click();
  await expect
    .poll(() => readDemoAudioState(page))
    .toMatchObject({ status: "paused" });

  await seekTimeline(page, initialState.timelineUid, 2_000);
  await expect
    .poll(async () => (await readDemoAudioState(page)).positionMs)
    .toBeGreaterThan(1_900);

  await surface.getByRole("button", { name: "Toggle loop range" }).click();
  await expect(
    surface.locator('[data-timeline-loop-overlay="true"]'),
  ).toBeVisible();
  // The new loop spans 2 s to 12 s; the rainbow pulse plays throughout the groove.
  await seekTimeline(page, initialState.timelineUid, 3_400);
  await surface.getByRole("button", { name: "Play timeline" }).click();
  await expect(fxActiveIndicator).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath("browser-demo-fx-clip-active.png"),
    fullPage: true,
  });
  await surface.getByRole("button", { name: "Pause timeline" }).click();
  await seekTimeline(page, initialState.timelineUid, 11_500);
  await surface.getByRole("button", { name: "Play timeline" }).click();
  await expect
    .poll(() => timelinePositionMs(page, initialState.timelineUid), {
      timeout: 3_000,
    })
    .toBeLessThan(4_000);
  await surface.getByRole("button", { name: "Stop timeline" }).click();
  await expect
    .poll(() => timelinePositionMs(page, initialState.timelineUid))
    .toBeLessThanOrEqual(1);
  await expect
    .poll(() => readDemoAudioState(page))
    .toMatchObject({ status: "unloaded" });
  await expect(fxActiveIndicator).toHaveCount(0);

  await surface.getByRole("button", { name: "Play timeline" }).click();
  await expect
    .poll(() => readDemoAudioState(page))
    .toMatchObject({ status: "playing" });
  await expect
    .poll(() => timelinePositionMs(page, initialState.timelineUid))
    .toBeGreaterThan(250);
  await surface.getByRole("button", { name: "Stop timeline" }).click();
  await expect
    .poll(() => readDemoAudioState(page))
    .toMatchObject({ status: "unloaded" });

  const runtimeInfo = await page.evaluate(() =>
    (window as any).appStores.browserDemoRuntimeInfo.get(),
  );
  await writeFile(
    testInfo.outputPath("browser-demo-runtime-info.json"),
    JSON.stringify(runtimeInfo, null, 2),
  );
  await page.screenshot({
    path: testInfo.outputPath("browser-demo-product-flow.png"),
    fullPage: true,
  });
  expect(showfileRequests).toHaveLength(1);

  await resetDemo(page, page.getByTestId("browser-demo-reset"));
  await expect
    .poll(async () => (await readDemoState(page)).markerCount)
    .toBe(expectedCounts.markerCount);
  await expect
    .poll(() =>
      page.evaluate(
        (uid) => (window as any).appStores.cues.get()[uid]?.identifiers?.label,
        editedCueUid,
      ),
    )
    .toBe(DEMO_CUE_LABEL);
  await expect
    .poll(() => readDemoAudioState(page))
    .toMatchObject({ status: "unloaded" });

  await expect(page.getByTestId("status-showfile-name")).toHaveText(
    "nightfall-demo",
  );
  expect(
    await page.evaluate(() =>
      localStorage.getItem("nightfall.currentShowfileName"),
    ),
  ).toBe("local-show");
  expect(backendRequests).toEqual([]);
  expect(showfileRequests).toHaveLength(2);
  // Waveforms fetch other timelines' audio too; every request must stay inside the show.
  const showAudioRoot = new URL("timeline-audio/", loadedShowfileUrl).href;
  expect(audioRequests.filter((url) => !url.startsWith(showAudioRoot))).toEqual(
    [],
  );
  expect(pageErrors).toEqual([]);
  expect(consoleErrors).toEqual([]);
});

/** Verify the demo show and served timeline audio support real timeline playback. */
test("embedded demo decodes and plays timeline audio", async ({
  page,
}, testInfo) => {
  await page.addInitScript(() => {
    (window as any).demoAudioStartCount = 0;
    const createGain = BaseAudioContext.prototype.createGain;
    Object.defineProperty(BaseAudioContext.prototype, "createGain", {
      configurable: true,
      /**
       * Count audio (re)starts while preserving real browser playback. Each streaming
       * voice owns one gain stage, while its blocks share it.
       */
      value(this: BaseAudioContext) {
        if (this instanceof AudioContext) {
          (window as any).demoAudioStartCount += 1;
        }
        return createGain.call(this);
      },
    });
  });
  const basePath =
    process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE === "preview"
      ? "/demo/app/"
      : "/";
  await page.goto(
    `${basePath}?engine=embedded-demo&startup:draftRecovery=false&e2e=1&visualizer:defaultPanel=false`,
  );
  await waitForDemoShow(page);
  const { timelineUid } = await readDemoState(page);
  await openDemoTimeline(page, timelineUid);
  const surface = page.locator(
    `[data-timeline-surface="true"][data-timeline-uid="${timelineUid}"]`,
  );
  await expect(surface.locator(".waveform-container")).toHaveAttribute(
    "data-waveform-state",
    "decoded",
  );
  try {
    await surface.getByRole("button", { name: "Play timeline" }).click();
    await expect
      .poll(() => readDemoAudioState(page))
      .toMatchObject({ status: "playing" });
    await expect
      .poll(() => timelinePositionMs(page, timelineUid))
      .toBeGreaterThan(100);
    const startCount = await page.evaluate(
      () => (window as any).demoAudioStartCount,
    );
    const playheadBeforeMs = await timelinePositionMs(page, timelineUid);
    const wallBeforeMs = Date.now();
    await page.waitForTimeout(750);
    const engineAdvanceMs =
      (await timelinePositionMs(page, timelineUid)) - playheadBeforeMs;
    const wallElapsedMs = Date.now() - wallBeforeMs;
    // A starved engine runs slower than real time and audio is then rightly pulled back
    // onto it once it trails by 30 ms, so steady playback only runs without restarts
    // when the engine keeps (almost) real time.
    if (engineAdvanceMs >= wallElapsedMs * 0.98) {
      expect(
        await page.evaluate(() => (window as any).demoAudioStartCount),
      ).toBe(startCount);
    }
    await expect
      .poll(async () => (await readDemoAudioState(page)).positionMs)
      .toBeGreaterThan(500);
    await page.evaluate(async (uid) => {
      const stores = (window as any).appStores;
      const timeline = stores.timelines.get()[uid];
      const result = await stores.sendAndAwait({
        module: "TimelineCommand",
        command: {
          type: "StoreTimeline",
          data: {
            ...timeline,
            timecode_start: { secs: 0, nanos: 500_000_000 },
          },
        },
      });
      if (result.outcome.type !== "Succeeded") {
        throw new Error(
          `Unable to edit timeline start: ${JSON.stringify(result)}`,
        );
      }
    }, timelineUid);
    await expect
      .poll(() => page.evaluate(() => (window as any).demoAudioStartCount), {
        timeout: 1_000,
      })
      .toBeGreaterThan(startCount);
    await surface.screenshot({
      path: testInfo.outputPath("generated-audio-playback.png"),
    });
  } finally {
    await surface.getByRole("button", { name: "Stop timeline" }).click();
  }
  await expect
    .poll(() => readDemoAudioState(page))
    .toMatchObject({ status: "unloaded" });
});

/**
 * Phones fetch timeline audio only once playback starts, so sound is ready seconds after
 * the engine clock started. Delaying the first audio request reproduces that, and the
 * audio must join the playhead where it is instead of trailing it for the rest of the
 * song. Every later byte-range request also waits, like a slow mobile network, which
 * the audio scheduled ahead must ride out.
 */
test("embedded demo audio catches up with the playhead after a slow start", async ({
  page,
}, testInfo) => {
  if (process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE !== "preview") {
    await serveSampleMp3s(page, true);
  }
  let playbackRequests = 0;
  // Registered last, so it runs before the route serving the file.
  await page.route(/\.mp3$/, async (route) => {
    // Waveforms download whole files; playback reads by byte range.
    if (route.request().headers().range) {
      // Two seconds for the first request, then mobile network latency.
      const delayMs = playbackRequests === 0 ? 2_000 : 300;
      playbackRequests += 1;
      await new Promise((resolve) => setTimeout(resolve, delayMs));
    }
    await route.fallback();
  });
  const basePath =
    process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE === "preview"
      ? "/demo/app/"
      : "/";
  await page.goto(
    `${basePath}?engine=embedded-demo&startup:draftRecovery=false&e2e=1&visualizer:defaultPanel=false`,
  );
  await waitForDemoShow(page);
  const { timelineUid } = await readDemoState(page);
  await openDemoTimeline(page, timelineUid);
  const surface = page.locator(
    `[data-timeline-surface="true"][data-timeline-uid="${timelineUid}"]`,
  );
  try {
    await surface.getByRole("button", { name: "Play timeline" }).click();
    await expect
      .poll(() => readDemoAudioState(page), { timeout: 10_000 })
      .toMatchObject({ status: "playing" });
    // Without correction the audio trails the playhead by the full two seconds.
    await expect
      .poll(
        async () => {
          const [audioMs, playheadMs] = await Promise.all([
            readDemoAudioState(page).then((state) => state.positionMs),
            timelinePositionMs(page, timelineUid),
          ]);
          return playheadMs > 500 && Math.abs(audioMs - playheadMs) < 500;
        },
        { timeout: 6_000 },
      )
      .toBe(true);
    // Audio scheduled ahead rides out each slow request instead of stalling.
    const heardBeforeMs = (await readDemoAudioState(page)).positionMs;
    await page.waitForTimeout(2_000);
    expect((await readDemoAudioState(page)).positionMs).toBeGreaterThan(
      heardBeforeMs + 500,
    );
    expect(playbackRequests).toBeGreaterThan(1);
    await surface.screenshot({
      path: testInfo.outputPath("slow-start-audio-in-sync.png"),
    });
  } finally {
    await surface.getByRole("button", { name: "Stop timeline" }).click();
  }
});

/**
 * Serve the bundled sample MP3s for the demo's timeline audio instead of the generated
 * test tone. With `byteRanges`, requests carrying a `Range` header get just those bytes,
 * like production static hosting; without, every request gets the whole file, like the
 * Vite dev server.
 */
async function serveSampleMp3s(page: Page, byteRanges: boolean): Promise<void> {
  await page.route(
    "**/nightfall-demo.nightfall-show/timeline-audio/**",
    async (route) => {
      const name = new URL(route.request().url()).pathname.split("/").pop();
      const body = await readFile(
        new URL(
          `../../crates/app-runtime/assets/sample-audio/${name}`,
          import.meta.url,
        ),
      );
      const range = /bytes=(\d+)-(\d*)/.exec(
        route.request().headers().range ?? "",
      );
      if (!byteRanges || !range) {
        await route.fulfill({ contentType: "audio/mpeg", body });
        return;
      }
      const start = Number(range[1]);
      const end = Math.min(
        range[2] ? Number(range[2]) + 1 : body.length,
        body.length,
      );
      await route.fulfill({
        status: 206,
        contentType: "audio/mpeg",
        headers: {
          "accept-ranges": "bytes",
          "content-range": `bytes ${start}-${end - 1}/${body.length}`,
        },
        body: body.subarray(start, end),
      });
    },
  );
}

for (const byteRanges of [true, false]) {
  /**
   * Streaming decodes only the frames around a position, so it must produce exactly
   * what decoding the whole file does: same samples at every start point, same length,
   * and no offset from encoder delay or the frames decoded before a seek. Servers that
   * honour byte ranges and ones that send the whole file must agree.
   */
  test(`embedded demo streams the same samples as a full decode (${byteRanges ? "byte ranges" : "whole download"})`, async ({
    page,
  }) => {
    test.skip(
      process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE === "preview",
      "the packaged demo ships without test harnesses",
    );
    await serveSampleMp3s(page, byteRanges);
    await compareStreamedSamples(page);
  });
}

/** Stream the demo timeline's audio from several positions and compare with a full decode. */
async function compareStreamedSamples(page: Page): Promise<void> {
  await page.goto(
    "/?engine=embedded-demo&startup:draftRecovery=false&e2e=1&visualizer:defaultPanel=false",
  );
  await waitForDemoShow(page);
  const results = await page.evaluate(async (timelineLabel) => {
    const stores = (window as any).appStores;
    const timeline = Object.values(stores.timelines.get()).find(
      (entry: any) => entry?.identifiers?.label === timelineLabel,
    ) as any;
    const { streamingAudio, timelineAudio } =
      await window.__nightfallHarness.load("app");
    const url = timelineAudio.resolveTimelineAudioUrl(timeline.audio_path);
    const track = await streamingAudio.openStreamingTrack(url);
    if (!track) throw new Error("Demo audio did not open for streaming");
    const bytes = await (await fetch(url)).arrayBuffer();
    const full = await new OfflineAudioContext(
      track.channelCount,
      1,
      track.sampleRate,
    ).decodeAudioData(bytes);
    const compareFrames = 16_384;
    const starts = [0, 1_000, 123_457, 900_001, full.length - 5_000];
    const comparisons = [];
    for (const start of starts) {
      const reader = track.openReader(start);
      const streamed: Float32Array[] = [];
      let total = 0;
      while (total < compareFrames) {
        const block = await reader.read();
        if (!block) break;
        streamed.push(block[1] ?? block[0]);
        total += block[0].length;
      }
      reader.close();
      const joined = new Float32Array(total);
      let at = 0;
      for (const part of streamed) {
        joined.set(part, at);
        at += part.length;
      }
      const reference = full
        .getChannelData(track.channelCount - 1)
        .subarray(start, start + compareFrames);
      let maxDiff = 0;
      for (let i = 0; i < Math.min(reference.length, joined.length); i += 1) {
        maxDiff = Math.max(maxDiff, Math.abs(joined[i] - reference[i]));
      }
      comparisons.push({
        start,
        frames: Math.min(total, compareFrames),
        expectedFrames: reference.length,
        maxDiff,
      });
    }
    track.close();
    return {
      streamedMs: track.durationMs(),
      fullMs: full.duration * 1_000,
      comparisons,
    };
  }, DEMO_TIMELINE_LABEL);
  expect(results.streamedMs).toBeCloseTo(results.fullMs, 1);
  for (const comparison of results.comparisons) {
    expect(comparison.frames, `start ${comparison.start}`).toBe(
      comparison.expectedFrames,
    );
    expect(comparison.maxDiff, `start ${comparison.start}`).toBeLessThan(1e-4);
  }
}

/** Verifies demo identity, toolbar placement, and reset without changing the local showfile selection. */
test("demo shell keeps runtime information in the bottom toolbar", async ({
  page,
}, testInfo) => {
  await page.addInitScript(() => {
    localStorage.setItem("nightfall.currentShowfileName", "local-show");
  });
  const path =
    process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE === "preview"
      ? "/demo/app/?e2e=1"
      : "/?engine=embedded-demo&e2e=1";
  await page.goto(path);
  await waitForDemoShow(page);
  await expect(page).toHaveTitle("nightfall");
  const bar = page.getByRole("region", { name: "Application status bar" });
  const banner = bar.getByTestId("browser-demo-banner");
  const header = page.getByRole("navigation", { name: "Global" });
  await expect(banner).toHaveText("Reset demo");
  await expect(
    header.getByRole("img", { name: "nightfall demo" }),
  ).toBeVisible();
  await expect(page.getByTestId("browser-demo-audio-status")).toHaveCount(0);
  await expect(page.getByTestId("status-build-name")).toHaveCount(0);
  await expect(bar.getByTestId("status-showfile-name")).toHaveText(
    "nightfall-demo",
  );
  const reset = bar.getByTestId("browser-demo-reset");
  await expect(reset).toHaveCSS("font-size", "12px");
  await expect(reset).toHaveCSS("height", "20px");
  const barBox = (await bar.boundingBox())!;
  const bannerBox = (await banner.boundingBox())!;
  expect(bannerBox.y).toBeGreaterThanOrEqual(barBox.y);
  expect(bannerBox.y + bannerBox.height).toBeLessThanOrEqual(
    barBox.y + barBox.height,
  );
  expect((await header.boundingBox())!.y).toBeLessThan(20);
  const initialSession = (await readDemoAudioState(page)).session;
  await resetDemo(page, bar.getByTestId("browser-demo-reset"));
  await expect
    .poll(async () => (await readDemoAudioState(page)).session)
    .toBeGreaterThan(initialSession);
  await expect
    .poll(async () => (await readDemoState(page)).fixtureCount)
    .toBe((await readDemoShowfileCounts()).fixtureCount);
  await expect(bar.getByTestId("status-showfile-name")).toHaveText(
    "nightfall-demo",
  );
  expect(
    await page.evaluate(() =>
      localStorage.getItem("nightfall.currentShowfileName"),
    ),
  ).toBe("local-show");
  await page.getByRole("button", { name: "Open command palette" }).click();
  await page
    .getByPlaceholder("Type a command or search...")
    .fill("Open I/O Transports");
  await page.keyboard.press("Enter");
  const transports = page.locator('[data-component="IoTransportsPanel"]');
  await expect(transports).toBeVisible();
  for (const name of [
    "Enable network input",
    "Enable network output",
    "Enable USB output",
  ]) {
    const toggle = transports.getByRole("switch", { name, exact: true });
    await expect(toggle).not.toBeChecked();
    await expect(toggle).toBeDisabled();
  }
  await page.screenshot({
    path: testInfo.outputPath("demo-toolbar.png"),
    fullPage: true,
  });
});

/** Send one showfile command and return its outcome, or `null` if none arrives in time. */
async function sendShowfileCommand(
  page: Page,
  command: object,
): Promise<{ type: string; data?: any } | null> {
  return page.evaluate(async (command) => {
    const stores = (window as any).appStores;
    const result = await Promise.race([
      stores.sendAndAwait({ module: "ShowfileCommand", command }),
      new Promise((resolve) => setTimeout(() => resolve(null), 10_000)),
    ]);
    return (
      (result as { outcome: { type: string; data?: any } } | null)?.outcome ??
      null
    );
  }, command);
}

/**
 * Verify the demo keeps shows in browser storage: the menu offers the showfile actions, a
 * show saved under a new name survives a page reload and opens again, and Reset demo offers
 * the stored files as a download before it deletes them.
 */
test("demo saves shows to browser storage", async ({ page }, testInfo) => {
  const path =
    process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE === "preview"
      ? "/demo/app/?e2e=1"
      : "/?engine=embedded-demo&e2e=1";
  await page.goto(path);
  await waitForDemoShow(page);
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).appStores.runtimeCapabilities.get()?.disk_storage,
      ),
    )
    .toBe(true);

  await page
    .getByRole("region", { name: "Application status bar" })
    .getByRole("button", { name: "Menu", exact: true })
    .click();
  await expect(
    page.getByRole("button", { name: "Give Feedback", exact: true }),
  ).toBeVisible();
  for (const name of [
    "New Showfile",
    "Open Showfile",
    "Import Showfile",
    "Save Showfile",
    "Export Showfile",
  ]) {
    await expect(page.getByRole("button", { name })).toBeVisible();
  }
  await page.screenshot({
    path: testInfo.outputPath("demo-menu-with-storage.png"),
    fullPage: true,
  });
  await page.keyboard.press("Escape");

  expect(
    await sendShowfileCommand(page, {
      type: "SaveNamedShowfile",
      data: "tour",
    }),
  ).toMatchObject({ type: "Succeeded" });
  const statusShowName = page.getByTestId("status-showfile-name");
  await expect(statusShowName).toHaveText("tour");
  // Give the worker's write-behind a chance to reach browser storage.
  await page.waitForTimeout(2_500);

  await page.reload();
  await waitForDemoShow(page);
  await expect(statusShowName).toHaveText("nightfall-demo");
  expect(
    await sendShowfileCommand(page, {
      type: "LoadNamedShowfile",
      data: "tour",
    }),
  ).toMatchObject({ type: "Succeeded" });
  await expect(statusShowName).toHaveText("tour");
  await page.screenshot({
    path: testInfo.outputPath("demo-stored-show-reopened.png"),
    fullPage: true,
  });

  await page.getByTestId("browser-demo-reset").click();
  const resetDialog = page.getByRole("dialog", { name: "Reset demo?" });
  await expect(resetDialog).toContainText("This deletes the 2 shows (");
  const downloadPromise = page.waitForEvent("download");
  await resetDialog.getByRole("button", { name: "Download files" }).click();
  const download = await downloadPromise;
  expect(download.suggestedFilename()).toBe("nightfall-demo-files.zip");
  const archive = await readFile((await download.path())!);
  expect(archive.subarray(0, 2).toString()).toBe("PK");
  expect(archive.includes("nightfall-demo-files/tour.nightfall-show/")).toBe(
    true,
  );
  await resetDialog.screenshot({
    path: testInfo.outputPath("demo-reset-dialog.png"),
  });
  await resetDialog
    .getByRole("button", { name: "Reset demo", exact: true })
    .click();
  await waitForDemoShow(page);
  await expect(statusShowName).toHaveText("nightfall-demo");
  expect(
    await sendShowfileCommand(page, {
      type: "LoadNamedShowfile",
      data: "tour",
    }),
  ).toMatchObject({ type: "Failed" });
});

/**
 * Verify the demo answers the showfile routes a native backend serves over HTTP: the new-show
 * dialog's name check and the show list in the UI, plus export, board image upload and the
 * uploaded image's URL, all from the engine's browser storage.
 */
test("demo answers showfile requests from its engine", async ({
  page,
}, testInfo) => {
  const path =
    process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE === "preview"
      ? "/demo/app/?e2e=1"
      : "/?engine=embedded-demo&e2e=1";
  await page.goto(path);
  await waitForDemoShow(page);
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).appStores.runtimeCapabilities.get()?.disk_storage,
      ),
    )
    .toBe(true);

  const menu = page
    .getByRole("region", { name: "Application status bar" })
    .getByRole("button", { name: "Menu", exact: true });
  await menu.click();
  await page.getByRole("button", { name: "New Showfile" }).click();
  await page.getByLabel("Show name").fill("nightfall-demo");
  await page.getByLabel("Show name").press("Enter");
  await expect(page.getByText(/already exists/)).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath("demo-new-show-name-conflict.png"),
    fullPage: true,
  });
  await page.getByRole("button", { name: "Close new showfile dialog" }).click();

  await menu.click();
  await page.getByRole("button", { name: "Open Showfile" }).click();
  await expect(page.getByText("nightfall-demo").last()).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath("demo-open-showfile-list.png"),
    fullPage: true,
  });
  await page.keyboard.press("Escape");

  const results = await page.evaluate(async () => {
    const api = new URL("demo-engine/api/showfiles/", document.baseURI);
    const exported = await fetch(new URL("current/export", api), {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ name: "copy", policy: "showfileReferences" }),
    });
    const zip = new Uint8Array(await exported.arrayBuffer());
    const svg =
      '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><rect width="1" height="1"/></svg>';
    const form = new FormData();
    form.append("file", new File([svg], "icon.svg", { type: "image/svg+xml" }));
    const uploaded = await fetch(new URL("current/board-images", api), {
      method: "POST",
      body: form,
    });
    const { image } = (await uploaded.json()) as { image: string };
    const served = await fetch(new URL(`current/board-images/${image}`, api));
    return {
      exportStatus: exported.status,
      zipMagic: String.fromCharCode(zip[0], zip[1]),
      uploadStatus: uploaded.status,
      servedType: served.headers.get("content-type"),
      servedBody: await served.text(),
      svg,
    };
  });
  expect(results.exportStatus).toBe(200);
  expect(results.zipMagic).toBe("PK");
  expect(results.uploadStatus).toBe(200);
  expect(results.servedType).toBe("image/svg+xml");
  expect(results.servedBody).toBe(results.svg);
});

/**
 * Verify New Showfile works in the demo: the dialog creates the show, the page follows the
 * engine to it without reloading, and the demo show can be opened again afterwards.
 */
test("demo creates a new show and switches back", async ({
  page,
}, testInfo) => {
  const path =
    process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE === "preview"
      ? "/demo/app/?e2e=1"
      : "/?engine=embedded-demo&e2e=1";
  await page.goto(path);
  await waitForDemoShow(page);
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).appStores.runtimeCapabilities.get()?.disk_storage,
      ),
    )
    .toBe(true);
  const statusShowName = page.getByTestId("status-showfile-name");
  await expect(statusShowName).toHaveText("nightfall-demo");

  await page
    .getByRole("region", { name: "Application status bar" })
    .getByRole("button", { name: "Menu", exact: true })
    .click();
  await page.getByRole("button", { name: "New Showfile" }).click();
  await page.getByLabel("Show name").fill("fresh");
  await page.getByLabel("Show name").press("Enter");
  await expect(statusShowName).toHaveText("fresh");
  await page.screenshot({
    path: testInfo.outputPath("demo-new-show-created.png"),
    fullPage: true,
  });

  expect(
    await sendShowfileCommand(page, {
      type: "LoadNamedShowfile",
      data: "nightfall-demo",
    }),
  ).toMatchObject({ type: "Succeeded" });
  await expect(statusShowName).toHaveText("nightfall-demo");
});

/** Read the smoothed engine frame rate the UI shows in the status bar. */
async function readEngineFps(page: Page): Promise<number> {
  return page.evaluate(
    () => (window as any).appStores.engineMetrics.get()?.fps ?? 0,
  );
}

/**
 * Verify the embedded engine publishes its tick rate as engine metrics, so the status bar
 * and the Instrumentation panel report a live engine rate instead of 0 Hz, and that `fps`
 * commands complete and retarget that rate.
 */
test("demo engine reports and adjusts its frame rate", async ({
  page,
}, testInfo) => {
  const path =
    process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE === "preview"
      ? "/demo/app/?e2e=1"
      : "/?engine=embedded-demo&e2e=1";
  await page.goto(path);
  await waitForDemoShow(page);
  await expect.poll(() => readEngineFps(page)).toBeGreaterThan(5);

  // Smoothed over the last 120 frames, so a new rate takes several seconds to settle.
  await submitCommand(page, "fps 20");
  await expect
    .poll(() => readEngineFps(page), { timeout: 30_000 })
    .toBeLessThan(25);
  await submitCommand(page, "fps 44");
  await expect
    .poll(() => readEngineFps(page), { timeout: 30_000 })
    .toBeGreaterThan(38);

  const bar = page.getByRole("region", { name: "Application status bar" });
  await bar.getByRole("button", { name: "Show metrics" }).click();
  await expect(bar.locator("#status-metrics")).toContainText(/[1-9]\d* Hz/);

  await page.evaluate(() => {
    const api = (window as any).appStores.dockApi.get();
    const referencePanel = api.panels.find(
      (candidate: any) => candidate.api.location.type === "grid",
    );
    const panel = api.addPanel({
      id: "panel-Instrumentation-demo-fps",
      component: "Instrumentation",
      title: "Instrumentation",
      params: {},
      ...(referencePanel
        ? {
            position: {
              referencePanel: referencePanel.id,
              direction: "within",
            },
          }
        : {}),
    });
    panel.api.setActive();
  });
  const backendSection = page.locator(".nf-collapsible").filter({
    has: page.getByRole("button", { name: "Backend", exact: true }),
  });
  await expect(backendSection.locator(".nf-collapsible-header")).toContainText(
    /[1-9]\d*\.\d fps/,
  );
  await backendSection.locator(".nf-collapsible-trigger").click();
  await page.screenshot({
    path: testInfo.outputPath("demo-engine-fps-44.png"),
    fullPage: true,
  });
});

/** Lists the distinct timeline audio paths a showfile references, in timeline order. */
function referencedAudioPaths(showfile: {
  timelines?: { audio_path?: unknown }[];
}): string[] {
  const paths: string[] = [];
  for (const timeline of showfile.timelines ?? []) {
    const path = timeline.audio_path;
    if (typeof path === "string" && path && !paths.includes(path)) {
      paths.push(path);
    }
  }
  return paths;
}

/** Counts fixtures the running app has loaded from its showfile. */
async function loadedFixtureCount(page: Page): Promise<number> {
  return page.evaluate(
    () =>
      Object.keys((window as any).appStores?.fixtures?.get?.() ?? {}).length,
  );
}

/** Resolves the loaded timeline that plays the given showfile-relative audio path. */
async function timelineUidForAudio(
  page: Page,
  audioPath: string,
): Promise<string | undefined> {
  return page.evaluate((path) => {
    const timelines = Object.values(
      (window as any).appStores.timelines.get(),
    ) as any[];
    return timelines.find((timeline) => timeline.audio_path === path)
      ?.identifiers?.uid;
  }, audioPath);
}

/** Opens one timeline, confirms its audio decodes and plays, then stops it and waits for unload. */
async function expectTimelineAudioPlays(
  page: Page,
  timelineUid: string,
  screenshotPath: string,
): Promise<void> {
  await openDemoTimeline(page, timelineUid);
  const surface = page.locator(
    `[data-timeline-surface="true"][data-timeline-uid="${timelineUid}"]`,
  );
  await expect(surface.locator(".waveform-container")).toHaveAttribute(
    "data-waveform-state",
    "decoded",
  );
  try {
    await surface.getByRole("button", { name: "Play timeline" }).click();
    await expect
      .poll(() => readDemoAudioState(page))
      .toMatchObject({ status: "playing" });
    await expect
      .poll(() => timelinePositionMs(page, timelineUid))
      .toBeGreaterThan(100);
    await surface.screenshot({ path: screenshotPath });
  } finally {
    await surface.getByRole("button", { name: "Stop timeline" }).click();
  }
  await expect
    .poll(() => readDemoAudioState(page))
    .toMatchObject({ status: "unloaded" });
}

test.describe("packaged demo show", () => {
  /** Verifies the shipped demo show loads completely and every timeline's audio is packaged and playable. */
  test("packaged demo loads its show and plays bundled timeline audio", async ({
    page,
  }, testInfo) => {
    test.skip(
      process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE !== "preview",
      "Only the packaged artifact serves the shipped demo show",
    );
    await page.goto(
      "/demo/app/?startup:draftRecovery=false&e2e=1&visualizer:defaultPanel=false",
    );
    await waitForDemoShow(page);
    const showfileUrl = new URL(DEMO_SHOWFILE_PATH, page.url());
    const showfile = parseDemoShowfile(
      await (await page.request.get(showfileUrl.href)).body(),
    );
    const audioPaths = referencedAudioPaths(showfile);
    expect(showfile.fixtures.length).toBeGreaterThan(0);
    expect(audioPaths.length).toBeGreaterThan(0);
    await expect
      .poll(() => loadedFixtureCount(page))
      .toBe(showfile.fixtures.length);

    for (const [index, audioPath] of audioPaths.entries()) {
      const response = await page.request.get(
        new URL(audioPath, showfileUrl).href,
      );
      expect(response.status(), audioPath).toBe(200);
      const timelineUid = await timelineUidForAudio(page, audioPath);
      expect(timelineUid, audioPath).toBeTruthy();
      await expectTimelineAudioPlays(
        page,
        timelineUid!,
        testInfo.outputPath(`packaged-demo-playback-${index + 1}.png`),
      );
    }
  });
});
