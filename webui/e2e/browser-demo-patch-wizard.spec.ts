// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { Page } from "@playwright/test";
import { GPU_TAG } from "./gpu-gate";
import { verifyReferenceShow } from "./laser-reference-show";
import { expect, frontendOnlyTest as test } from "./playwright-fixtures";
import { decodePng } from "./png-decode";
import { waitForDockviewApp } from "./showfile-startup";
import {
  createLaserSequence,
  cyanPixels,
  openPatchPanel,
  openVisualizer,
  PATCH_PANEL_ID,
  patchProjectors,
  readCreatedFixture,
  submitCommand,
  VISUALIZER_PANEL_ID,
  verifyFourProjectors,
} from "./virtual-laser";

/** The demo keeps its show in memory. Reopen the workspace and recall the four-projector cue. */
test(
  "four virtual projectors share one pattern and restore the original layout",
  { tag: GPU_TAG },
  async ({ page }, testInfo) => {
    test.setTimeout(420000);
    await openEmbeddedDemo(page);
    await verifyFourProjectors(page, testInfo);
  },
);

/** Run the aerial rehearsal separately so desk commands can be checked without a GPU. */
test("four virtual projectors follow a quantized reference show", async ({
  page,
}) => {
  test.setTimeout(240000);
  await openEmbeddedDemo(page);
  await patchProjectors(page);
  await verifyReferenceShow(page);
});

/** Recalibration cancels motion, and only a fresh simulation session can apply the new zone. */
test("engineering applies masks and latches virtual blackout", async ({
  page,
}, testInfo) => {
  test.setTimeout(180000);
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openEmbeddedDemo(page);
  await patchProjectors(page);
  const fixture = await readCreatedFixture(page, "Pinspot 1");
  await submitCommand(page, `fix ${fixture!.id} @ 100 zoom @ 100`);
  await page
    .getByRole("group", { name: "Layout switcher" })
    .getByRole("button", { name: "Laser Designer" })
    .click();
  const designer = page.getByRole("region", { name: "Laser Designer" });
  await designer.getByRole("radio", { name: "Engineering" }).click();
  const view = designer.getByTestId("engineering");
  await view
    .getByRole("combobox", { name: "Virtual projector" })
    .selectOption({ index: 1 });
  await view.getByRole("textbox", { name: "Zone name" }).fill("Balcony");
  await view
    .getByRole("textbox", { name: "Virtual binding" })
    .fill("House left");
  const width = view.getByRole("spinbutton", { name: "Half width" });
  await width.fill("1.2");
  const save = view.getByRole("button", { name: "Save calibration" });
  await expect(save).toBeDisabled();
  await width.fill("0.85");
  await view.getByRole("spinbutton", { name: "Half height" }).fill("0.7");
  await view.getByRole("button", { name: "Add mask" }).click();
  await view.getByRole("button", { name: "Add 3D exclusion" }).click();
  await expect(view.getByText(/1,000 pts · [1-9]/)).toBeVisible();
  await save.click();
  await expect(view.getByRole("status")).toHaveText("Calibration changed");
  await expect(view.getByText("Revision 1 · Balcony")).toBeVisible();
  const reset = view.getByRole("button", { name: "Reset simulation" });
  await reset.click();
  await expect(view.getByText("Playing", { exact: true })).toBeVisible({
    timeout: 20000,
  });
  await page.screenshot({ path: testInfo.outputPath("engineering.png") });
  await view
    .getByRole("combobox", { name: "Alignment preview" })
    .selectOption({ label: "Live scan" });
  await view.getByRole("button", { name: "Freeze scan" }).click();
  await view.getByRole("button", { name: "Blackout all" }).click();
  await expect(view.getByRole("status")).toHaveText("Operator blackout");
  await expect
    .poll(() =>
      page.evaluate(() => Boolean((window as any).appStores.laserPreview())),
    )
    .toBe(false);
  await page.screenshot({ path: testInfo.outputPath("blackout.png") });
  await reset.click();
  await expect(view.getByText("Playing", { exact: true })).toBeVisible({
    timeout: 20000,
  });
  await view
    .getByRole("combobox", { name: "Virtual projector" })
    .selectOption({ index: 2 });
  await view
    .getByRole("textbox", { name: "Virtual binding" })
    .fill("House left");
  await save.click();
  await expect(view.getByRole("alert")).toContainText("already assigned");
  expect(errors).toEqual([]);
});

/** Follow an edited scan from generation through timing and assignment in the shared pool. */
test("vector paths expose timing, transitions and layer cost", async ({
  page,
}, testInfo) => {
  test.setTimeout(240000);
  await openEmbeddedDemo(page);
  await patchProjectors(page);
  await page
    .getByRole("group", { name: "Layout switcher" })
    .getByRole("button", { name: "Laser Designer" })
    .click();
  const designer = page.getByRole("region", { name: "Laser Designer" });
  await designer.getByRole("radio", { name: "Vector editor" }).click();
  const editor = designer.locator(".nf-laser-workspace:visible");
  const rate = editor.locator("dt:text-is('Refresh') + dd");
  const dwell = editor.locator("dt:text-is('Max dwell') + dd");
  await expect(rate).toBeVisible();
  const initial = await rate.innerText();
  const before = await dwell.innerText();
  await editor.getByRole("checkbox", { name: "Corner dwell" }).click();
  await expect(rate).not.toHaveText(initial);
  await expect(dwell).not.toHaveText(before);
  await editor.getByRole("button", { name: "Save vector" }).click();
  await expect(
    editor.getByRole("combobox", { name: "Saved vector" }),
  ).not.toHaveValue("");
  await page.screenshot({ path: testInfo.outputPath("vector.png") });
  await editor.getByRole("button", { name: "New drawing" }).click();
  await editor
    .getByRole("combobox", { name: "Generator" })
    .selectOption({ label: "Arc" });
  await editor.getByRole("button", { name: "Generate", exact: true }).click();
  await editor
    .getByRole("combobox", { name: "Transition target" })
    .selectOption({ label: "Pentagon" });
  await editor.getByRole("button", { name: "Preview transition" }).click();
  await editor.getByRole("button", { name: "Pause transition" }).click();
  await editor
    .getByRole("combobox", { name: "Transition target" })
    .selectOption("");
  await editor.locator("input[type=file]").setInputFiles({
    name: "split.svg",
    mimeType: "image/svg+xml",
    buffer: Buffer.from(
      '<svg xmlns="http://www.w3.org/2000/svg"><path d="M0 0 L100 100 M0 100 L100 0" stroke="#44ffdd" fill="none"/></svg>',
    ),
  });
  await expect(
    editor
      .getByRole("combobox", { name: "Stroke", exact: true })
      .locator("option"),
  ).toHaveCount(2);
  await expect(editor.locator("input[type=color]")).toHaveValue("#44ffdd");
  await editor.getByRole("button", { name: "View scan" }).click();
  await page.screenshot({ path: testInfo.outputPath("processed.png") });
  await designer.getByRole("radio", { name: "Patterns & layers" }).click();
  await designer
    .getByRole("combobox", { name: "Virtual projector" })
    .selectOption({ index: 1 });
  await designer.getByRole("button", { name: "Pentagon" }).click();
  await designer.getByRole("button", { name: "Add layer" }).click();
  await expect(designer.locator("[data-layer-cost]")).toContainText("dwell");
  await page.screenshot({ path: testInfo.outputPath("cost.png") });
});

/** Edit two instances of one saved shape and verify cue recall restores layered playback. */
test(
  "saved laser layers animate independently and survive cue recall",
  { tag: GPU_TAG },
  async ({ page }, testInfo) => {
    test.setTimeout(240_000);
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await openEmbeddedDemo(page);
    await openPatchPanel(page);
    const label = "Layered projector";
    await page
      .locator(`[data-panel-id="${PATCH_PANEL_ID}"]`)
      .getByRole("button", { name: "Add fixture", exact: true })
      .click();
    const dialog = page.getByRole("dialog", { name: "Patch Wizard" });
    const next = dialog.getByRole("button", { name: "Next", exact: true });
    await dialog.getByRole("row").filter({ hasText: "Virtual Laser" }).click();
    await next.click();
    await dialog.getByRole("button", { name: "RGB", exact: true }).click();
    await next.click();
    await dialog.getByRole("textbox", { name: "Label (optional)" }).fill(label);
    await next.click();
    await dialog.getByRole("button", { name: "Finish", exact: true }).click();
    await expect
      .poll(() => readCreatedFixture(page, label))
      .toMatchObject({ model: "Virtual Laser" });
    const fixture = await readCreatedFixture(page, label);
    if (!fixture) throw new Error("Missing virtual projector");
    const seq = await createLaserSequence(page);
    await openVisualizer(page);
    await page.evaluate((id) => {
      (window as any).appStores.dockApi.get().getPanel(id).api.maximize();
      (window as any).visualizerApis[id].setCameraState({
        position: { x: 7, y: 6, z: 13 },
        target: { x: 0, y: 1.5, z: 2 },
      });
    }, VISUALIZER_PANEL_ID);
    const panel = page.locator(`[data-panel-id="${VISUALIZER_PANEL_ID}"]`);
    const designer = page.getByRole("region", { name: "Laser Designer" });
    /** Return through the actual switcher to exercise remount and shared settings. */
    async function openLayers() {
      await page
        .getByRole("group", { name: "Layout switcher" })
        .getByRole("button", { name: "Laser Designer" })
        .click();
      await designer.getByRole("radio", { name: "Patterns & layers" }).click();
      const target = designer.getByRole("combobox", {
        name: "Virtual projector",
      });
      await target.selectOption({
        label: await target
          .locator("option")
          .filter({ hasText: label })
          .innerText(),
      });
    }
    await openLayers();
    const name = designer.getByRole("textbox", { name: "Pattern name" });
    await name.fill("Crosswinds");
    await designer
      .getByRole("combobox", { name: "Shape" })
      .selectOption("wave");
    await designer.getByRole("spinbutton", { name: "Scale (%)" }).fill("85");
    await designer.getByRole("button", { name: "Save pattern" }).click();
    const saved = designer.getByRole("button", { name: "Crosswinds" });
    await expect(saved).toBeVisible();
    const add = designer.getByRole("button", { name: "Add layer" });
    await add.click();
    await add.click();
    const second = designer.getByRole("group", { name: "Layer 2" });
    await second.getByRole("spinbutton", { name: "Phase (°)" }).fill("90");
    await second.getByRole("spinbutton", { name: "Speed (rpm)" }).fill("6");
    await second.getByRole("spinbutton", { name: "Intensity (%)" }).fill("65");
    await second.getByRole("button", { name: "Move up" }).click();
    const first = designer.getByRole("group", { name: "Layer 1" });
    await expect(
      first.getByRole("spinbutton", { name: "Speed (rpm)" }),
    ).toHaveValue("6");
    await page.screenshot({ path: testInfo.outputPath("layers.png") });
    await designer.getByRole("button", { name: "Apply layers" }).click();
    await expect
      .poll(async () => (await readCreatedFixture(page, label))?.layerMode)
      .toBeGreaterThan(0);
    const close = designer.getByRole("button", {
      name: "Close Laser Designer",
    });
    await close.click();
    await openLayers();
    await saved.click();
    await expect(
      first.getByRole("spinbutton", { name: "Phase (°)" }),
    ).toHaveValue("90");
    await expect(
      designer.getByRole("button", { name: "Delete pattern" }),
    ).toBeDisabled();
    const phase = first.getByRole("spinbutton", { name: "Phase (°)" });
    await phase.fill("45");
    await designer.getByRole("button", { name: "Apply layers" }).click();
    await expect(
      designer.getByRole("button", { name: "Discard layer edits" }),
    ).toBeHidden();
    await expect(phase).toHaveValue("45");
    await submitCommand(page, "undo");
    await expect(phase).toHaveValue("90");
    await submitCommand(page, "redo");
    await expect(phase).toHaveValue("45");
    await close.click();
    await panel
      .getByRole("button", { name: "Enable laser persistence" })
      .click();
    await expect(
      panel.getByRole("button", { name: "Disable laser persistence" }),
    ).toBeVisible();
    const dark = cyanPixels(await panel.screenshot());
    await submitCommand(page, `fix ${fixture.id} @ 100`);
    await submitCommand(page, `store cue ${seq}.1`);
    await submitCommand(page, "clear values");
    await expect
      .poll(async () => (await readCreatedFixture(page, label))?.layerMode)
      .toBe(0);
    await submitCommand(page, `recall cue ${seq}.1`);
    await expect
      .poll(async () => (await readCreatedFixture(page, label))?.layerMode)
      .toBeGreaterThan(0);
    await expect
      .poll(
        async () =>
          cyanPixels(
            await panel.screenshot({
              path: testInfo.outputPath("layered-scan.png"),
            }),
          ),
        { timeout: 30000 },
      )
      .toBeGreaterThan(dark + 1000);
    await panel
      .getByRole("button", { name: "Disable laser persistence" })
      .click();
    await openLayers();
    await designer.getByRole("radio", { name: "Engineering" }).click();
    const engineering = designer.getByTestId("engineering");
    await engineering
      .getByRole("spinbutton", { name: "Half width" })
      .fill("0.9");
    await engineering.getByRole("button", { name: "Add mask" }).click();
    await engineering.getByRole("spinbutton", { name: "minX" }).fill("-0.04");
    await engineering.getByRole("spinbutton", { name: "maxX" }).fill("0.04");
    await engineering.getByRole("button", { name: "Save calibration" }).click();
    await expect(engineering.getByRole("status")).toHaveText(
      "Calibration changed",
    );
    await close.click();
    await expect
      .poll(async () => cyanPixels(await panel.screenshot()), {
        timeout: 30000,
      })
      .toBeLessThan(dark + 500);
    await openLayers();
    await designer.getByRole("radio", { name: "Engineering" }).click();
    await engineering.getByRole("button", { name: "Reset simulation" }).click();
    await close.click();
    await expect
      .poll(
        async () =>
          cyanPixels(
            await panel.screenshot({
              path: testInfo.outputPath("calibrated.png"),
            }),
          ),
        { timeout: 30000 },
      )
      .toBeGreaterThan(dark + 500);
    await submitCommand(page, "clear");
    expect(errors).toEqual([]);
  },
);

/** Patch an addressless projector and verify the programmer changes its rendered scan. */
test(
  "virtual laser draws a fan, cone and split fan without console DMX",
  { tag: GPU_TAG },
  async ({ page }, testInfo) => {
    test.setTimeout(240_000);
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await openEmbeddedDemo(page);
    await openPatchPanel(page);
    await page
      .locator(`[data-panel-id="${PATCH_PANEL_ID}"]`)
      .getByRole("button", { name: "Add fixture", exact: true })
      .click();
    const dialog = page.getByRole("dialog", { name: "Patch Wizard" });
    const next = dialog.getByRole("button", { name: "Next", exact: true });
    await dialog.getByRole("row").filter({ hasText: "Virtual Laser" }).click();
    await next.click();
    await dialog.getByRole("button", { name: "RGB", exact: true }).click();
    await next.click();
    await expect(
      dialog.getByText(/This fixture uses no DMX channels/),
    ).toBeVisible();
    await dialog.getByRole("spinbutton", { name: "Quantity" }).fill("3");
    await dialog
      .getByRole("textbox", { name: "Label (optional)" })
      .fill("Upstage laser");
    const label = "Upstage laser 2";
    await dialog
      .locator(".nf-dialog-surface")
      .screenshot({ path: testInfo.outputPath("laser-patch.png") });
    await next.click();
    await dialog.getByRole("button", { name: "Finish", exact: true }).click();
    await expect(dialog).toBeHidden();
    await expect
      .poll(() => readCreatedFixture(page, label))
      .toMatchObject({
        model: "Virtual Laser",
        hasConsoleRoute: false,
        placementY: 3,
        intensity: 0,
      });
    const fixture = await readCreatedFixture(page, label);
    if (!fixture) throw new Error("Laser missing after patch");
    const sequenceId = await createLaserSequence(page);
    await openVisualizer(page);
    await page.evaluate((id) => {
      (window as any).appStores.dockApi.get().getPanel(id).api.maximize();
      const api = (window as any).visualizerApis[id];
      api.setCameraState({
        position: { x: 7, y: 6, z: 13 },
        target: { x: 0, y: 1.5, z: 2 },
      });
    }, VISUALIZER_PANEL_ID);
    const panel = page.locator(`[data-panel-id="${VISUALIZER_PANEL_ID}"]`);
    await expect
      .poll(() =>
        page.evaluate(
          async (id) =>
            (await (window as any).visualizerApis[id].getCameraState()).target
              .y,
          VISUALIZER_PANEL_ID,
        ),
      )
      .toBeCloseTo(1.5);
    const dark = cyanPixels(await panel.screenshot());
    await submitCommand(page, `fix ${fixture.id} @ 100`);
    /** Wait for both the render worker and the browser compositor to reflect the command. */
    async function capture(
      name: string,
      minimum: number,
      check?: (image: Buffer) => void,
    ) {
      let pixels = 0;
      await expect(async () => {
        const image = await panel.screenshot({
          path: testInfo.outputPath(`laser-${name}.png`),
        });
        pixels = cyanPixels(image);
        expect(pixels).toBeGreaterThan(minimum);
        check?.(image);
      }).toPass({ timeout: 30_000 });
    }
    /** Closed scans extend above the horizontal fan on the left of this camera view. */
    function upperArc(image: Buffer) {
      return cyanPixels(image, (x, y) => x < 0.4 && y > 0.38 && y < 0.5);
    }
    await capture("fan", dark + 500, (image) =>
      expect(upperArc(image)).toBeLessThan(50),
    );
    const switcher = page.getByRole("group", { name: "Layout switcher" });
    await switcher.getByRole("button", { name: "Laser Designer" }).click();
    const designer = page.getByRole("region", { name: "Laser Designer" });
    await expect(designer).toBeVisible();
    await designer.getByRole("button", { name: "Circle" }).click();
    const projector = designer.getByRole("combobox", {
      name: "Virtual projector",
    });
    const option = projector.locator("option").filter({ hasText: label });
    await projector.selectOption({ label: await option.innerText() });
    const hz = designer.getByRole("spinbutton", {
      name: "Target refresh (Hz)",
    });
    await hz.fill("100");
    await expect(designer.getByText(/Over budget/i).first()).toBeVisible();
    const apply = designer.getByRole("button", { name: "Apply pattern" });
    await expect(apply).toBeDisabled();
    await page.screenshot({
      path: testInfo.outputPath("laser-over-budget.png"),
    });
    await hz.fill("30");
    await expect(apply).toBeEnabled();
    const mask = designer.getByRole("checkbox", { name: "Preview exclusion" });
    await mask.check();
    await expect(apply).toBeDisabled();
    await designer.getByRole("button", { name: "Line", exact: true }).click();
    await expect(designer.getByText("Fully masked")).toBeVisible();
    await designer.getByRole("button", { name: "Wave" }).click();
    await page.screenshot({ path: testInfo.outputPath("laser-exclusion.png") });
    await mask.uncheck();
    await designer.getByRole("button", { name: "Circle" }).click();
    await page.screenshot({ path: testInfo.outputPath("laser-designer.png") });
    await apply.click();
    // The confirmation can overlap the designer's close button while hovered.
    await page
      .getByRole("alert")
      .filter({ hasText: "Applied Circle" })
      .getByRole("button", { name: "Dismiss notification" })
      .click();
    await designer
      .getByRole("button", { name: "Close Laser Designer" })
      .click();
    await expect(panel).toBeVisible();
    await capture("circle", dark + 500, (image) =>
      expect(upperArc(image)).toBeGreaterThan(100),
    );
    /** Check the engine and the rendered frame before changing patterns again. */
    async function clearLook() {
      await submitCommand(page, "clear values");
      await expect
        .poll(async () => (await readCreatedFixture(page, label))?.intensity)
        .toBe(0);
      await expect
        .poll(async () => cyanPixels(await panel.screenshot()), {
          timeout: 30_000,
        })
        .toBeLessThan(dark + 150);
    }
    await clearLook();
    await submitCommand(
      page,
      `fix ${fixture.id} @ 100 Pattern @ 40 ScanRotation @ 15 ScanX @ 60 ScanY @ 45`,
    );
    await capture("wave", dark + 300);
    const wave = await readCreatedFixture(page, label);
    expect(wave?.pattern).toBeGreaterThan(0);
    expect(wave?.rotation).toBeGreaterThan(0);
    await submitCommand(page, `store cue ${sequenceId}.1`);
    await clearLook();
    await submitCommand(page, `recall cue ${sequenceId}.1`);
    await expect.poll(() => readCreatedFixture(page, label)).toEqual(wave);
    await clearLook();
    await submitCommand(
      page,
      `fix ${fixture.id} @ 100 Pattern @ 70 ScanRotation @ 0 ScanX @ 50 ScanY @ 50`,
    );
    await capture("tunnel", dark + 500, (image) =>
      expect(upperArc(image)).toBeGreaterThan(100),
    );
    await submitCommand(page, `fix ${fixture.id} Pattern @ 100`);
    await capture("split", dark + 250, (image) =>
      expect(upperArc(image)).toBeLessThan(50),
    );
    await submitCommand(
      page,
      `fix ${fixture.id - 1} @ 90 red @ 80 green @ 0 blue @ 100 Pattern @ 50 zoom @ 30`,
    );
    await submitCommand(
      page,
      `fix ${fixture.id + 1} @ 90 red @ 80 green @ 0 blue @ 100 Pattern @ 50 zoom @ 30`,
    );
    await expect
      .poll(
        async () =>
          (await readCreatedFixture(page, "Upstage laser 3"))?.intensity ?? 0,
      )
      .toBeGreaterThan(0);
    await expect(async () => {
      const { data, channels } = decodePng(
        await panel.screenshot({ path: testInfo.outputPath("laser-rig.png") }),
      );
      let magenta = 0;
      for (let i = 0; i < data.length; i += channels) {
        if (data[i] > data[i + 1] + 30 && data[i + 2] > data[i + 1] + 30)
          magenta++;
      }
      expect(magenta).toBeGreaterThan(500);
    }).toPass({ timeout: 30000 });
    await clearLook();
    await page.evaluate((id) => {
      (window as any).visualizerApis[id].setCameraState({
        position: { x: 0, y: 11, z: -5 },
        target: { x: 0, y: 1.4, z: 1 },
      });
    }, VISUALIZER_PANEL_ID);
    await submitCommand(
      page,
      `fix ${fixture.id} @ 100 Pattern @ 0 ScanY @ 15 zoom @ 100`,
    );
    /** The middle of the floor trace is behind the block, with both wings still visible. */
    function behindBlock(image: Buffer) {
      return cyanPixels(
        image,
        (x, y) => Math.abs(x - 0.5) < 0.05 && y > 0.25 && y < 0.52,
      );
    }
    await capture("floor", dark + 500, (image) =>
      expect(behindBlock(image)).toBeGreaterThan(100),
    );
    const result = await page.evaluate(() =>
      (window as any).appStores.sendAndAwait({
        module: "SceneObjectCommand",
        command: {
          type: "StoreSceneObject",
          data: {
            identifiers: {
              id: 990001,
              uid: crypto.randomUUID().replaceAll("-", ""),
              label: "Scan blocker",
            },
            objectType: "stageElement",
            placement: {
              position: { x: 0, y: 0, z: 1.5 },
              rotation: { x: 0, y: 0, z: 0 },
            },
            properties: {
              type: "StageElement",
              data: { modelPath: "", scale: 2 },
            },
          },
        },
      }),
    );
    expect(result.outcome.type).toBe("Succeeded");
    await capture("blocked", dark + 250, (image) =>
      expect(behindBlock(image)).toBeLessThan(50),
    );
    await submitCommand(page, "clear");
    expect(errors).toEqual([]);
  },
);

/** Opens the embedded demo with the patch panel's fixture tab preselected. */
async function openEmbeddedDemo(page: Page): Promise<void> {
  await page.setViewportSize({ width: 1400, height: 900 });
  await page.addInitScript(() => {
    localStorage.setItem("nightfall.currentShowfileName", "local-show");
    localStorage.setItem("nightfall-patch-panel:active-tab", "fixtures");
  });
  await page.goto(
    process.env.NIGHTFALL_PLAYWRIGHT_VITE_MODE === "preview"
      ? "/demo/app/?startup:draftRecovery=false&e2e=1"
      : "/?engine=embedded-demo&startup:draftRecovery=false&e2e=1",
  );
  await waitForDockviewApp(page);
}

/** Verifies the demo library lists built-ins without offering file import or deletion. */
test("embedded demo fixture library hides upload and delete for built-ins", async ({
  page,
}, testInfo) => {
  await openEmbeddedDemo(page);
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).appStores.fixtureLibrary.get().length,
      ),
    )
    .toBe(12);
  await page.evaluate(() => {
    const api = (window as any).appStores.dockApi.get();
    const referencePanel = api.panels.find(
      (candidate: any) => candidate.api.location.type === "grid",
    );
    const panel =
      api.getPanel("panel-FixtureLibrary") ??
      api.addPanel({
        id: "panel-FixtureLibrary",
        component: "FixtureLibrary",
        title: "Fixture Library",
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
  const panel = page.locator('[data-component="FixtureLibrary"]');
  await expect(panel).toBeVisible();
  await panel
    .getByRole("checkbox", { name: "Select row 1", exact: true })
    .click();

  await expect(
    panel.getByRole("button", { name: "Upload fixture" }),
  ).toHaveCount(0);
  await expect(
    panel.getByRole("button", { name: /^Delete selected/ }),
  ).toHaveCount(0);
  await panel.screenshot({
    path: testInfo.outputPath("demo-fixture-library-panel.png"),
  });
});

/**
 * Verifies the configure step keeps out-of-range numbers as typed, explains each one and blocks
 * Next, instead of quietly keeping the last valid value from an earlier keystroke.
 */
test("patch wizard flags out-of-range numbers as they are typed", async ({
  page,
}, testInfo) => {
  test.setTimeout(60_000);
  await openEmbeddedDemo(page);
  await openPatchPanel(page);
  await page
    .locator(`[data-panel-id="${PATCH_PANEL_ID}"]`)
    .getByRole("button", { name: "Add fixture", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "Patch Wizard" });
  await dialog
    .getByRole("row")
    .filter({ hasText: "Generic" })
    .filter({ hasText: "Moving Head Spot 16ch" })
    .click();
  await dialog.getByRole("button", { name: "Next", exact: true }).click();
  await dialog.getByRole("button", { name: "Spot", exact: true }).click();
  await dialog.getByRole("button", { name: "Next", exact: true }).click();

  const next = dialog.getByRole("button", { name: "Next", exact: true });
  const addressInput = dialog.getByRole("spinbutton", {
    name: "Start address",
  });
  const quantityInput = dialog.getByRole("spinbutton", { name: "Quantity" });
  await expect(addressInput).toHaveValue("481");
  await expect(next).toBeEnabled();

  // Typed key by key, "600" passes through the valid "60" on its way.
  await addressInput.fill("");
  await addressInput.pressSequentially("600");
  await expect(addressInput).toHaveValue("600");
  await expect(
    dialog.getByText("Start address must be a whole number from 1 to 512."),
  ).toBeVisible();
  await expect(next).toBeDisabled();

  await quantityInput.fill("");
  await expect(quantityInput).toHaveValue("");
  await expect(
    dialog.getByText(/^Quantity must be a whole number from 1/),
  ).toBeVisible();
  await dialog.locator(".nf-dialog-surface").screenshot({
    path: testInfo.outputPath("demo-patch-wizard-invalid-numbers.png"),
  });

  await quantityInput.fill("1");
  await addressInput.fill("481");
  await expect(dialog.getByText(/must be a whole number/)).toHaveCount(0);
  await expect(next).toBeEnabled();
});

/** Verifies the demo lists built-in profiles and patches a working fixture through the wizard. */
test("embedded demo patches a built-in fixture through the patch wizard", async ({
  page,
}, testInfo) => {
  // The full sample rig makes the visualizer and wizard steps slower than the default budget.
  test.setTimeout(60_000);
  const pageErrors: string[] = [];
  page.on("pageerror", (error) =>
    pageErrors.push(error.stack ?? error.message),
  );
  await openEmbeddedDemo(page);
  await expect
    .poll(() =>
      page.evaluate(() => {
        const stores = (window as any).appStores;
        return {
          capability: stores.runtimeCapabilities.get()?.fixture_library ?? null,
          libraryCount: stores.fixtureLibrary.get().length,
        };
      }),
    )
    .toEqual({ capability: "BuiltInOnly", libraryCount: 12 });

  await openPatchPanel(page);
  await openVisualizer(page);
  await page
    .locator(`[data-panel-id="${PATCH_PANEL_ID}"]`)
    .getByRole("button", { name: "Add fixture", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "Patch Wizard" });
  await expect(dialog).toBeVisible();
  await expect(
    dialog.getByText("No fixtures in library", { exact: false }),
  ).toHaveCount(0);
  await expect(
    dialog.getByText("Only built-in profiles are available here", {
      exact: false,
    }),
  ).toBeVisible();
  const spotRow = dialog
    .getByRole("row")
    .filter({ hasText: "Generic" })
    .filter({ hasText: "Moving Head Spot 16ch" });
  await expect(spotRow).toContainText("Built-in");
  await dialog.locator(".nf-dialog-surface").screenshot({
    path: testInfo.outputPath("demo-patch-wizard-builtins.png"),
  });

  // Visiting an addressless profile must not change the choice for a subsequent spot.
  await dialog.getByRole("row").filter({ hasText: "Virtual Laser" }).click();
  await dialog.getByRole("button", { name: "Next", exact: true }).click();
  await dialog.getByRole("button", { name: "Next", exact: true }).click();
  await expect(
    dialog.getByText(/This fixture uses no DMX channels/),
  ).toBeVisible();
  const previous = dialog.getByRole("button", {
    name: "Previous",
    exact: true,
  });
  await previous.click();
  await previous.click();
  await spotRow.click();
  await dialog.getByRole("button", { name: "Next", exact: true }).click();
  await dialog.getByRole("button", { name: "Spot", exact: true }).click();
  await dialog.getByRole("button", { name: "Next", exact: true }).click();
  const label = `Demo Spot ${Date.now()}`;
  await dialog.getByRole("textbox", { name: "Label (optional)" }).fill(label);
  await expect(
    dialog.getByRole("checkbox", { name: "Assign Console DMX" }),
  ).toBeChecked();
  const universeInput = dialog.getByRole("spinbutton", { name: "Universe" });
  const addressInput = dialog.getByRole("spinbutton", {
    name: "Start address",
  });
  const nextAvailableButton = dialog.getByRole("button", {
    name: "Next available",
    exact: true,
  });
  const quantityInput = dialog.getByRole("spinbutton", { name: "Quantity" });
  // The sample uses channels 1-480 of universe 1, so the patch starts on the first
  // free 16-channel span at 1.481.
  await expect(universeInput).toHaveValue("1");
  await expect(addressInput).toHaveValue("481");
  // Forty spots starting at 1.481 run into the fixtures patched to universe 2, and
  // Next available moves the whole patch to the first span that fits them all.
  await quantityInput.fill("40");
  await expect(
    dialog.getByText("Universe 2 Address 1 conflicts with"),
  ).toBeVisible();
  await nextAvailableButton.click();
  await expect(universeInput).toHaveValue("20");
  await expect(addressInput).toHaveValue("389");
  await expect(dialog.getByText("conflicts with")).toHaveCount(0);
  await dialog.locator(".nf-dialog-surface").screenshot({
    path: testInfo.outputPath("demo-patch-wizard-next-available.png"),
  });
  await quantityInput.fill("1");
  // Typing a universe keeps the address. The sample patches its six spots to console
  // universe 9 (96 channels), so 9.97 is free.
  await universeInput.fill("9");
  await expect(addressInput).toHaveValue("389");
  await addressInput.fill("97");
  await dialog.locator(".nf-dialog-surface").screenshot({
    path: testInfo.outputPath("demo-patch-wizard-configure.png"),
  });
  await dialog.getByRole("button", { name: "Next", exact: true }).click();
  await dialog.getByRole("button", { name: "Finish", exact: true }).click();
  await expect(dialog).toBeHidden();

  await expect
    .poll(() => readCreatedFixture(page, label))
    .toMatchObject({
      make: "Generic",
      model: "Moving Head Spot 16ch",
      mode: "Spot",
      placementY: 0.5,
      hasConsoleRoute: true,
    });
  const created = await readCreatedFixture(page, label);
  if (!created) throw new Error("Created fixture was unavailable");
  expect(created.intensity).toBe(0);

  await submitCommand(page, `fix ${created.id} @ 100`);
  await expect
    .poll(async () => (await readCreatedFixture(page, label))?.intensity ?? 0)
    .toBeGreaterThan(0);

  await page.evaluate(
    ({ panelId, uid }) =>
      (window as any).visualizerApis?.[panelId]?.zoomToFit([uid]),
    { panelId: VISUALIZER_PANEL_ID, uid: created.uid },
  );
  await page.waitForTimeout(500);
  await page.screenshot({
    path: testInfo.outputPath("demo-patch-wizard-visualizer.png"),
  });
  await page.locator(`[data-panel-id="${VISUALIZER_PANEL_ID}"]`).screenshot({
    path: testInfo.outputPath("demo-patch-wizard-visualizer-panel.png"),
  });
  await submitCommand(page, "clear");
  expect(pageErrors).toEqual([]);
});
