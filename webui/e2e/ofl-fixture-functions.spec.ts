// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { expect, type Page, test } from "./playwright-fixtures";
import { waitForDockviewApp } from "./showfile-startup";

/** An OFL moving spot with a shutter, a color wheel and a gobo wheel rotation channel. */
const OFL_SPOT = {
  $schema:
    "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
  name: "OFL Function Spot",
  categories: ["Moving Head"],
  meta: {
    authors: ["E2E"],
    createDate: "2026-12-10",
    lastModifyDate: "2026-12-10",
  },
  wheels: {
    "Color Wheel": {
      slots: [
        { type: "Open" },
        { type: "Color", name: "Red", colors: ["#ff0000"] },
        { type: "Color", name: "Deep Blue", colors: ["#0000ff"] },
      ],
    },
    "Gobo Wheel": {
      slots: [{ type: "Open" }, { type: "Gobo", name: "Dots" }],
    },
  },
  availableChannels: {
    Dimmer: {
      capabilities: [
        { dmxRange: [0, 7], type: "NoFunction" },
        {
          dmxRange: [8, 255],
          type: "Intensity",
          brightnessStart: "0%",
          brightnessEnd: "100%",
        },
      ],
    },
    Shutter: {
      capabilities: [
        { dmxRange: [0, 7], type: "ShutterStrobe", shutterEffect: "Closed" },
        { dmxRange: [8, 15], type: "ShutterStrobe", shutterEffect: "Open" },
        {
          dmxRange: [16, 255],
          type: "ShutterStrobe",
          shutterEffect: "Strobe",
          speedStart: "1Hz",
          speedEnd: "20Hz",
        },
      ],
    },
    "Color Wheel": {
      capabilities: [
        { dmxRange: [0, 9], type: "WheelSlot", slotNumber: 1 },
        { dmxRange: [10, 19], type: "WheelSlot", slotNumber: 2 },
        { dmxRange: [20, 29], type: "WheelSlot", slotNumber: 3 },
        {
          dmxRange: [30, 255],
          type: "WheelRotation",
          speedStart: "slow CW",
          speedEnd: "fast CW",
        },
      ],
    },
    "Gobo Rotation": {
      capabilities: [
        {
          dmxRange: [0, 127],
          type: "WheelSlotRotation",
          wheel: "Gobo Wheel",
          angleStart: "0deg",
          angleEnd: "360deg",
        },
        {
          dmxRange: [128, 255],
          type: "WheelSlotRotation",
          wheel: "Gobo Wheel",
          speedStart: "-60rpm",
          speedEnd: "60rpm",
        },
      ],
    },
  },
  modes: [
    {
      name: "4-channel",
      channels: ["Dimmer", "Shutter", "Color Wheel", "Gobo Rotation"],
    },
  ],
};

/**
 * Replaces the layout with the Fixture Library beside the Properties panel.
 */
async function openFixtureLibraryBesideProperties(page: Page) {
  await page.waitForFunction(() =>
    Boolean((window as any).appStores?.dockApi?.get?.()),
  );
  await page.evaluate(() => {
    const api = (window as any).appStores.dockApi.get();
    api.clear();
    api.addPanel({
      id: "panel-FixtureLibrary-ofl",
      component: "FixtureLibrary",
      title: "Fixture Library",
      params: { initialPanelId: "panel-FixtureLibrary-ofl" },
    });
    api.addPanel({
      id: "panel-PropertiesInspector",
      component: "PropertiesInspector",
      title: "Properties",
      params: { initialPanelId: "panel-PropertiesInspector" },
      position: {
        referencePanel: "panel-FixtureLibrary-ofl",
        direction: "right",
      },
    });
    api.getPanel("panel-FixtureLibrary-ofl")?.focus();
  });
}

/**
 * Verifies an uploaded OFL fixture lists its capabilities as DMX functions in the
 * Fixture Library properties, with wheel slots as named channel sets.
 */
test("OFL capabilities show as DMX functions and wheel slots", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1800, height: 1100 });
  await page.addInitScript(() => {
    window.localStorage.removeItem("nightfall-ui-layouts");
  });
  await page.goto("/?e2e=1");
  await waitForDockviewApp(page);

  await openFixtureLibraryBesideProperties(page);

  await page.locator('input[type="file"][accept=".gdtf,.json"]').setInputFiles({
    name: "e2e-lighting@ofl-function-spot.json",
    mimeType: "application/json",
    buffer: Buffer.from(JSON.stringify(OFL_SPOT)),
  });

  const grid = page
    .locator('[data-grid-kind="tanstack"]')
    .filter({ hasText: "OFL Function Spot" })
    .last();
  await expect(grid).toBeVisible({ timeout: 15_000 });
  await grid.getByText("OFL Function Spot").click();
  await page.evaluate(() => {
    const properties = (window as any).appStores.dockApi
      .get()
      .getPanel("panel-PropertiesInspector");
    properties?.api.setActive();
    properties?.focus();
  });

  const functions = page.getByRole("list", { name: "DMX functions" });
  await expect(functions).toHaveCount(4);
  await expect(functions.nth(0)).toContainText("8-255 Intensity 0% to 100%");
  await expect(functions.nth(1)).toContainText("16-255 Strobe 1Hz to 20Hz");
  await expect(functions.nth(2)).toContainText(
    "0-29 Color Wheel: Open 0-9, Red 10-19, Deep Blue 20-29",
  );
  await expect(functions.nth(2)).toContainText(
    "30-255 Wheel rotation slow CW to fast CW",
  );
  await expect(functions.nth(3)).toContainText(
    "128-255 Wheel slot rotation -60rpm to 60rpm",
  );
  await expect(page.getByText("Snap", { exact: true })).toHaveCount(1);

  // Tall enough for the whole parameter table without scrolling the panel.
  await page.setViewportSize({ width: 1800, height: 1900 });
  await expect(functions.nth(3)).toBeInViewport();
  await page.screenshot({
    path: "test-results/playwright/ofl-fixture-functions.png",
  });
});
