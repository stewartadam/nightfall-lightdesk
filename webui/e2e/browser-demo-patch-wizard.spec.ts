// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { Page } from "@playwright/test";
import { testGdtfArchive } from "./gdtf-archive";
import { expect, frontendOnlyTest as test } from "./playwright-fixtures";
import { waitForDockviewApp } from "./showfile-startup";

const PATCH_PANEL_ID = "panel-PatchEditor-demo-e2e";
const VISUALIZER_PANEL_ID = "panel-Visualizer";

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

/** Adds a focused Patch panel through Dockview so the test does not depend on the saved layout. */
async function openPatchPanel(page: Page): Promise<void> {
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
async function openVisualizer(page: Page): Promise<void> {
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
        const last = entries
          .filter((entry: any) => entry.command === submittedCommand)
          .at(-1);
        return last?.status ?? null;
      }, command),
    )
    .toBe("success");
}

/** Reads the created fixture, its console route, and its programmer intensity by label. */
async function readCreatedFixture(page: Page, label: string) {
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
    };
  }, label);
}

/** Adds the Fixture Library panel through Dockview and returns its locator. */
async function openFixtureLibrary(page: Page) {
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
  return panel;
}

/** Returns whether the fixture library store lists a profile with the given model name. */
async function libraryLists(page: Page, model: string): Promise<boolean> {
  return page.evaluate(
    (name) =>
      (window as any).appStores.fixtureLibrary
        .get()
        .some((fixture: { model: string }) => fixture.model === name),
    model,
  );
}

/**
 * Verifies the demo's fixture library takes GDTF uploads like the desktop app: the file is
 * stored in browser storage, joins the library list, and is still there after a reload.
 */
test("embedded demo fixture library uploads GDTF files to browser storage", async ({
  page,
}, testInfo) => {
  test.setTimeout(60_000);
  await openEmbeddedDemo(page);
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as any).appStores.runtimeCapabilities.get()?.fixture_library,
      ),
    )
    .toBe("Native");
  const panel = await openFixtureLibrary(page);
  await expect(
    panel.getByRole("button", { name: "Upload fixture" }),
  ).toBeVisible();

  await panel.locator('input[type="file"]').setInputFiles({
    name: "Acme@Demo Spot.gdtf",
    mimeType: "application/octet-stream",
    buffer: testGdtfArchive({
      manufacturer: "Acme",
      model: "Demo Spot",
      fixtureTypeId: "1F0C2B7E-3D4A-4E5B-8C6D-7E8F9A0B1C2D",
    }),
  });
  await expect.poll(() => libraryLists(page, "Demo Spot")).toBe(true);
  await expect(panel.getByText("Demo Spot")).toBeVisible();
  await panel.screenshot({
    path: testInfo.outputPath("demo-fixture-library-upload.png"),
  });

  // Give the worker's write-behind a chance to reach browser storage.
  await page.waitForTimeout(2_500);
  await page.reload();
  await waitForDockviewApp(page);
  await expect.poll(() => libraryLists(page, "Demo Spot")).toBe(true);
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
    .toEqual({ capability: "Native", libraryCount: 11 });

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
  // With browser storage the demo has the full fixture library, so the built-in-only note is gone.
  await expect(
    dialog.getByText("Only built-in profiles are available here", {
      exact: false,
    }),
  ).toHaveCount(0);
  const spotRow = dialog
    .getByRole("row")
    .filter({ hasText: "Generic" })
    .filter({ hasText: "Moving Head Spot 16ch" });
  await expect(spotRow).toContainText("Built-in");
  await dialog.locator(".nf-dialog-surface").screenshot({
    path: testInfo.outputPath("demo-patch-wizard-builtins.png"),
  });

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
