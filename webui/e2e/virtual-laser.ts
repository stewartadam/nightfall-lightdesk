// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { Page, TestInfo } from "@playwright/test";
import type { LaserLibrary } from "../lib/laser-library";
import { expect } from "./playwright-fixtures";
import { decodePng } from "./png-decode";
import { waitForToastsToClear } from "./showfile-startup";

export const PATCH_PANEL_ID = "panel-PatchEditor-demo-e2e";
export const VISUALIZER_PANEL_ID = "panel-Visualizer";

/** Count cyan scan pixels separately from the neutral grid and fixture bodies. */
export function cyanPixels(
  image: Buffer,
  region?: (x: number, y: number) => boolean,
): number {
  const { data, channels, width, height } = decodePng(image);
  let count = 0;
  for (let i = 0; i < data.length; i += channels) {
    if (
      data[i + 1] > data[i] + 30 &&
      data[i + 2] > data[i] + 30 &&
      (!region ||
        region(
          ((i / channels) % width) / width,
          Math.floor(i / channels / width) / height,
        ))
    )
      count++;
  }
  return count;
}

/** Create a fresh sequence for the laser cue without touching any existing cues. */
export async function createLaserSequence(page: Page): Promise<number> {
  const before = await page.evaluate((patchId) => {
    const stores = (window as any).appStores;
    const panel = stores.dockApi.get().addPanel({
      id: "panel-SequenceList-laser",
      component: "SequenceList",
      title: "Sequences",
      position: { referencePanel: patchId, direction: "within" },
      params: { initialPanelId: "panel-SequenceList-laser" },
    });
    panel.api.setActive();
    return Object.keys(stores.sequences.get());
  }, PATCH_PANEL_ID);
  await page
    .locator('[data-panel-id="panel-SequenceList-laser"]')
    .getByRole("button", { name: "Add sequence" })
    .click();
  /** Locate the newly created sequence after the engine has published it. */
  const readId = () =>
    page.evaluate((previous) => {
      const sequences = (window as any).appStores.sequences.get();
      const uid = Object.keys(sequences).find((key) => !previous.includes(key));
      return uid ? Number(sequences[uid].identifiers.id) : 0;
    }, before);
  await expect.poll(readId).toBeGreaterThan(0);
  return readId();
}

/** Adds a focused Patch panel through Dockview so the test does not depend on the saved layout. */
export async function openPatchPanel(page: Page): Promise<void> {
  await page.evaluate((panelId) => {
    const api = (window as any).appStores.dockApi.get();
    api.getPanel(panelId)?.api.close();
    const referencePanel = api.panels.find(
      (candidate: any) => candidate.api.location.type === "grid",
    );
    const panel = api.addPanel({
      id: panelId,
      component: "PatchEditor",
      title: "Patch",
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
    panel.focus();
  }, PATCH_PANEL_ID);
  await expect(
    page.locator(
      `[data-component="PatchEditor"][data-panel-id="${PATCH_PANEL_ID}"]`,
    ),
  ).toBeVisible();
}

/** Adds the 3D visualizer beside the patch panel and waits for its debug API. */
export async function openVisualizer(page: Page): Promise<void> {
  await page.evaluate(
    ({ visualizerId, patchId }) => {
      const api = (window as any).appStores.dockApi.get();
      let panel = api.getPanel(visualizerId);
      if (!panel) {
        panel = api.addPanel({
          id: visualizerId,
          component: "Visualizer",
          title: "3D Visualizer",
          params: {},
          position: { referencePanel: patchId, direction: "right" },
        });
      }
      panel.api.setActive();
      panel.focus();
    },
    { visualizerId: VISUALIZER_PANEL_ID, patchId: PATCH_PANEL_ID },
  );
  const panel = page.locator(`[data-panel-id="${VISUALIZER_PANEL_ID}"]`);
  await expect(panel.locator("canvas").first()).toBeVisible();
  await expect
    .poll(
      () =>
        page.evaluate(
          (panelId) => Boolean((window as any).visualizerApis?.[panelId]),
          VISUALIZER_PANEL_ID,
        ),
      { timeout: 30_000 },
    )
    .toBe(true);
}

/** Submits a programmer expression through the command line and waits for success. */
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
      page.evaluate((submittedCommand) => {
        const entries =
          (window as any).appStores?.consoleScrollback?.get?.() ?? [];
        const last = entries
          .filter((entry: any) => entry.command === submittedCommand)
          .at(-1);
        return last?.status ?? null;
      }, command),
    )
    .toBe("success");
}

/** Reads the created fixture, its console route, and its programmer intensity by label. */
export async function readCreatedFixture(page: Page, label: string) {
  return page.evaluate((fixtureLabel) => {
    const stores = (window as any).appStores;
    const fixture = Object.values(stores.fixtures.get()).find(
      (candidate: any) => candidate.identifiers.label === fixtureLabel,
    ) as any;
    if (!fixture) return null;
    const uid = fixture.identifiers.uid;
    /** Normalizes string or CBOR byte-map UUIDs to undashed lowercase hex. */
    const toHex = (value: any): string =>
      typeof value === "string"
        ? value.replace(/-/g, "")
        : Object.keys(value)
            .sort((a, b) => Number(a) - Number(b))
            .map((key) => Number(value[key]).toString(16).padStart(2, "0"))
            .join("");
    const consoleRoute = stores.routes
      .get()
      .output.find(
        (route: any) =>
          route.source.type === "Fixture" &&
          route.source.data.uids.some(
            (candidate: any) => toHex(candidate) === toHex(uid),
          ) &&
          route.target.type === "Console",
      );
    const row = stores.parameters.get().get(uid);
    return {
      id: fixture.identifiers.id as number,
      uid: uid as string,
      make: fixture.make as string,
      model: fixture.model as string,
      mode: fixture.mode as string,
      placementY: fixture.placement?.position?.y ?? null,
      hasConsoleRoute: Boolean(consoleRoute),
      intensity: Number(row?.raw?.Intensity ?? 0),
      pattern: Number(row?.raw?.Pattern ?? 0),
      layerMode: Number(row?.raw?.LayerMode ?? 0),
      rotation: Number(row?.raw?.ScanRotation ?? 0),
      scanX: Number(row?.raw?.ScanX ?? 0),
      scanY: Number(row?.raw?.ScanY ?? 0),
    };
  }, label);
}

/** Read the accepted engine snapshot, independent of pending Designer drafts. */
export function readLaserLibrary(page: Page): Promise<LaserLibrary> {
  return page.evaluate(
    () => (window as any).appStores.settings.get().laser_library,
  );
}

/** Patch the same four addressless fixtures for design and desk playback scenarios. */
export async function patchProjectors(page: Page) {
  // The reference rehearsal has no rendering dependency. Design tests open their camera after patch.
  await page.evaluate(() => {
    const api = (window as any).appStores.dockApi.get();
    for (const panel of [...api.panels]) {
      if (panel.id.startsWith("panel-Visualizer")) panel.api.close();
    }
  });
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
  await dialog.getByRole("spinbutton", { name: "Quantity" }).fill("4");
  await dialog
    .getByRole("textbox", { name: "Label (optional)" })
    .fill("Pinspot");
  await next.click();
  await dialog.getByRole("button", { name: "Finish", exact: true }).click();
  await expect(dialog).toBeHidden({ timeout: 45000 });
}

/** Build four addressless projectors, exercise the shared pattern and return through the original layout. */
export async function verifyFourProjectors(
  page: Page,
  testInfo: TestInfo,
  reopen?: (library: LaserLibrary) => Promise<void>,
) {
  const failures: string[] = [];
  page.on("pageerror", (error) => failures.push(error.message));
  await patchProjectors(page);
  const labels = ["Pinspot 1", "Pinspot 2", "Pinspot 3", "Pinspot 4"];
  /** Keep the original UIDs to detect silent reassignment after reload. */
  const readRig = () =>
    Promise.all(labels.map((label) => readCreatedFixture(page, label)));
  await expect.poll(readRig).toMatchObject(
    labels.map(() => ({
      model: "Virtual Laser",
      hasConsoleRoute: false,
      intensity: 0,
    })),
  );
  const fixtures = await readRig();
  const switcher = page.getByRole("group", { name: "Layout switcher" });
  const designer = page.getByRole("region", { name: "Laser Designer" });
  const previous = page.getByText("Pinspot 2", { exact: true }).first();
  await expect(previous).toBeVisible();
  await switcher.getByRole("button", { name: "Laser Designer" }).click();
  await designer.getByRole("radio", { name: "Patterns & layers" }).click();
  await designer
    .getByRole("textbox", { name: "Pattern name" })
    .fill("Pinpoints");
  await designer.getByRole("combobox", { name: "Shape" }).selectOption("fan");
  const scale = designer.getByRole("spinbutton", { name: "Scale (%)" });
  const save = designer.getByRole("button", { name: "Save pattern" });
  await scale.fill("8");
  await save.click();
  await expect(
    designer.getByRole("button", { name: "Pinpoints" }),
  ).toBeVisible();
  await scale.fill("4");
  await save.click();
  /** Observe actual pattern revisions before issuing the next undo transaction. */
  const storedScale = async () =>
    (await readLaserLibrary(page)).patterns.find((p) => p.name === "Pinpoints")
      ?.scale;
  await expect.poll(storedScale).toBe(4);
  await submitCommand(page, "undo");
  await expect.poll(storedScale).toBe(8);
  await submitCommand(page, "redo");
  await expect.poll(storedScale).toBe(4);
  const picker = designer.getByRole("combobox", { name: "Virtual projector" });
  for (const fixture of fixtures) {
    if (!fixture) throw Error("Missing projector after patch");
    await picker.selectOption(fixture.uid);
    for (let index = 0; index < 3; index++) {
      await designer.getByRole("button", { name: "Add layer" }).click();
      const layer = designer.getByRole("group", {
        name: `Layer ${index + 1}`,
        exact: true,
      });
      await layer
        .getByRole("spinbutton", { name: "Phase (°)" })
        .fill(String(index * 12));
      await layer.getByRole("spinbutton", { name: "Speed (rpm)" }).fill("4");
    }
    await designer.getByRole("button", { name: "Apply layers" }).click();
    await expect(
      designer.getByRole("button", { name: "Discard layer edits" }),
    ).toBeHidden();
    await expect
      .poll(
        async () =>
          (await readLaserLibrary(page)).projectors.find(
            (p) => p.fixture_uid === fixture.uid,
          )?.layers,
      )
      .toHaveLength(3);
  }
  const saved = await readLaserLibrary(page);
  await page.mouse.move(10, 10);
  await waitForToastsToClear(page);
  await page.screenshot({ path: testInfo.outputPath("four-laser-design.png") });
  await designer.getByRole("button", { name: "Close Laser Designer" }).click();
  await expect(previous).toBeVisible();
  await openPatchPanel(page);
  const seq = await createLaserSequence(page);
  for (const [i, fixture] of fixtures.entries()) {
    await submitCommand(
      page,
      `fix ${fixture!.id} @ 100 zoom @ 30 ScanX @ ${65 - i * 10} ScanY @ 20`,
    );
  }
  await submitCommand(page, `store cue ${seq}.1`);
  await submitCommand(page, "clear values");
  await expect
    .poll(readRig)
    .toMatchObject(labels.map(() => ({ layerMode: 0, intensity: 0 })));
  if (reopen) {
    await reopen(saved);
    await expect
      .poll(() => readLaserLibrary(page), { timeout: 45000 })
      .toEqual(saved);
    await openPatchPanel(page);
  }
  await openVisualizer(page);
  await page.evaluate((id) => {
    (window as any).appStores.dockApi.get().getPanel(id).api.maximize();
    (window as any).visualizerApis[id].setCameraState({
      position: { x: 3, y: 6, z: 10 },
      target: { x: 0, y: 1.6, z: 0.6 },
    });
  }, VISUALIZER_PANEL_ID);
  const panel = page.locator(`[data-panel-id="${VISUALIZER_PANEL_ID}"]`);
  /** Ignore toolbar chrome and wait for the first dark render after maximizing. */
  const stagePixels = (image: Buffer) => cyanPixels(image, (_, y) => y > 0.14);
  await expect
    .poll(async () => stagePixels(await panel.screenshot()), { timeout: 60000 })
    .toBeLessThan(150);
  await submitCommand(page, `recall cue ${seq}.1`);
  await expect
    .poll(
      async () =>
        (await readRig()).map((fixture) =>
          fixture && fixture.layerMode > 0 && fixture.intensity > 0
            ? fixture.uid
            : null,
        ),
      { timeout: 30000 },
    )
    .toEqual(fixtures.map((fixture) => fixture!.uid));
  await expect
    .poll(
      async () =>
        stagePixels(
          await panel.screenshot({
            path: testInfo.outputPath("four-laser-tight.png"),
          }),
        ),
      { timeout: 60000 },
    )
    .toBeGreaterThan(500);
  // Replace only the second layer with a wide cone. The saved Pinpoints assignment must survive.
  const uid = fixtures[1]!.uid;
  const layer = saved.projectors.find((p) => p.fixture_uid === uid)!.layers[1];
  await switcher.getByRole("button", { name: "Laser Designer" }).click();
  await designer.getByRole("radio", { name: "Patterns & layers" }).click();
  const restart = designer.getByRole("button", { name: "Restart simulation" });
  await expect(
    restart.or(designer.getByText("Virtual DAC · 4/4 active")),
  ).toBeVisible({ timeout: 30000 });
  if (await restart.isVisible()) await restart.click();
  await expect(designer.getByText("Virtual DAC · 4/4 active")).toBeVisible({
    timeout: 30000,
  });
  await designer.getByRole("button", { name: "New pattern" }).click();
  await designer.getByRole("textbox", { name: "Pattern name" }).fill("Orbit");
  await designer
    .getByRole("combobox", { name: "Shape" })
    .selectOption("circle");
  await scale.fill("100");
  await save.click();
  await expect(designer.getByRole("button", { name: "Orbit" })).toBeVisible();
  const orbit = (await readLaserLibrary(page)).patterns.find(
    (item) => item.name === "Orbit",
  )!;
  await designer.getByRole("radio", { name: "Live pool" }).click();
  const launch = designer.getByRole("button", { name: "Trigger Orbit" });
  await expect(launch).toBeDisabled();
  await picker.selectOption(uid);
  await designer
    .getByRole("combobox", { name: "Layer target" })
    .selectOption(layer.id);
  await launch.click();
  await expect(designer.getByRole("status")).toContainText("Sent Orbit");
  await designer.getByRole("spinbutton", { name: "Speed (rpm)" }).fill("-6");
  await designer.getByRole("button", { name: "Set speed" }).click();
  await expect(designer.getByRole("status")).toContainText("Sent speed -6");
  expect((await readLaserLibrary(page)).projectors).toEqual(saved.projectors);
  await page.screenshot({ path: testInfo.outputPath("laser-live-pool.png") });
  await designer.getByRole("button", { name: "Close Laser Designer" }).click();
  await submitCommand(page, `store cue ${seq}.2`);
  /** Check the exact stored addresses, not only the discrete mode switch. */
  const storedOverrides = () =>
    page.evaluate(
      (id) =>
        Object.values((window as any).appStores.cues.get()).flatMap(
          (cue: any) =>
            (cue.laser_layers ?? []).filter(
              (item: any) => item.layer_id === id,
            ),
        ),
      layer.id,
    );
  await expect.poll(storedOverrides).toEqual(
    expect.arrayContaining([
      {
        fixture_uid: uid,
        layer_id: layer.id,
        value: { type: "Pattern", data: orbit.id },
      },
      {
        fixture_uid: uid,
        layer_id: layer.id,
        value: { type: "Speed", data: -6 },
      },
    ]),
  );
  await submitCommand(page, "clear values");
  await expect
    .poll(async () => stagePixels(await panel.screenshot()), { timeout: 60000 })
    .toBeLessThan(150);
  await submitCommand(page, `recall cue ${seq}.2`);
  await expect
    .poll(
      () =>
        page.evaluate(
          ({ uid, id }) =>
            (window as any).appStores
              .laserPreview()
              ?.assets.library.projectors.find(
                (projector: any) => projector.fixture_uid === uid,
              )
              ?.layers.find((item: any) => item.id === id),
          { uid, id: layer.id },
        ),
      { timeout: 30000 },
    )
    .toMatchObject({ pattern_id: orbit.id, speed: -6 });
  await expect
    .poll(
      async () =>
        stagePixels(
          await panel.screenshot({
            path: testInfo.outputPath("laser-live-recall.png"),
          }),
        ),
      { timeout: 60000 },
    )
    .toBeGreaterThan(8000);
  await submitCommand(page, "clear");
  expect(failures).toEqual([]);
}
