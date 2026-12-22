// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Checks that red, green and blue values color a fixture that mixes color only
 * with subtractive cyan, magenta and yellow flags, from the command line and
 * from the Programmer's color picker.
 */

import { mkdir, rename, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { openPanel } from "./controller-mapping";
import { testGdtfArchive } from "./gdtf-archive";
import {
  attachCanvas,
  createPlacedLibraryFixture,
  emitterColors,
  openBenchVisualizer,
  submitCommand,
} from "./gdtf-bench-support";
import { expect, type Page, test } from "./playwright-fixtures";

/** Library identity of the generated CMY spot. */
const CMY_SPOT = {
  make: "Nightfall Test",
  model: "CMY Spot",
  mode: "Standard",
};

/** Fixture number the spec patches the CMY spot at. */
const FIXTURE_ID = 1;

/** Writes the generated CMY spot archive into the backend's fixture library in one rename. */
async function installCmySpotArchive(dataDir: string): Promise<void> {
  const fixturesDir = join(dataDir, "fixtures");
  await mkdir(fixturesDir, { recursive: true });
  const fileName = "Nightfall_Test@CMY_Spot.gdtf";
  const partial = join(fixturesDir, `${fileName}.partial`);
  await writeFile(
    partial,
    testGdtfArchive({
      manufacturer: CMY_SPOT.make,
      model: CMY_SPOT.model,
      fixtureTypeId: "6A1E3C40-55B1-4D0E-9C2B-0C5F3D7A9E11",
      cmy: true,
    }),
  );
  await rename(partial, join(fixturesDir, fileName));
}

/** Returns the rendered beam color of the fixture's only emitter. */
async function beamColor(
  page: Page,
  uid: string,
): Promise<[number, number, number] | undefined> {
  return Object.values(await emitterColors(page, uid))[0];
}

// Loading a new library archive and rendering visualizer captures take minutes on slow machines.
test.describe.configure({ timeout: 420_000 });

test.afterEach(async ({ page }) => {
  if (!page.isClosed()) await submitCommand(page, "clear").catch(() => {});
});

/**
 * Verifies `red @ 100` alone leaves a CMY spot white, red with green and
 * blue at 0 turns it red, and the Programmer's color picker, shown for the
 * CMY-only selection, turns it blue.
 */
test("RGB commands and the color picker color a CMY-only fixture", async ({
  page,
  backendSlot,
}, testInfo) => {
  await openBenchVisualizer(page, backendSlot.backendPort);
  await installCmySpotArchive(backendSlot.dataDir);
  const uid = await createPlacedLibraryFixture(page, CMY_SPOT, FIXTURE_ID);

  // Selecting first keeps the fixture selected for the later commands and the picker.
  await submitCommand(page, `fix ${FIXTURE_ID}`);
  await submitCommand(page, "int @ 100 red @ 100");
  await expect
    .poll(async () => (await beamColor(page, uid))?.[1] ?? 0)
    .toBeGreaterThan(0.5);
  const white = await beamColor(page, uid);
  expect(white?.[0]).toBeGreaterThan(0.5);
  expect(white?.[2]).toBeGreaterThan(0.5);
  await attachCanvas(page, "cmy-red-alone-stays-white", testInfo);

  await submitCommand(page, "green @ 0 blue @ 0");
  await expect
    .poll(async () => (await beamColor(page, uid))?.[1] ?? 1)
    .toBeLessThan(0.05);
  const red = await beamColor(page, uid);
  expect(red?.[0]).toBeGreaterThan(0.5);
  expect(red?.[2]).toBeLessThan(0.05);
  await attachCanvas(page, "cmy-red", testInfo);

  await page.getByText("Programmer", { exact: true }).first().click();
  await expect(
    page.locator('[data-panel-kind="programmer"]:visible'),
  ).toBeVisible();
  await openPanel(page, "Properties");
  const blue = page.getByRole("button", {
    name: "Choose #0000FF",
    exact: true,
  });
  await expect(blue).toBeVisible();
  await blue.click();
  await expect
    .poll(async () => (await beamColor(page, uid))?.[0] ?? 1)
    .toBeLessThan(0.05);
  const pickedBlue = await beamColor(page, uid);
  expect(pickedBlue?.[1]).toBeLessThan(0.05);
  expect(pickedBlue?.[2]).toBeGreaterThan(0.5);
  await page.screenshot({
    path: testInfo.outputPath("cmy-color-picker-blue.png"),
  });
});
