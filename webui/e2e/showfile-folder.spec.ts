// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { existsSync, mkdirSync, readFileSync, renameSync } from "node:fs";
import { join } from "node:path";
import { expect, type Page, test } from "./playwright-fixtures";

/** Start at the real show picker without the test harness opening a seed show. */
async function selectShow(page: Page) {
  await page.addInitScript(() => {
    window.localStorage.removeItem("nightfall.e2eAutoOpenStartupShowfile");
  });
  await page.goto("/?startup:draftRecovery=false");
  const picker = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(picker).toBeVisible();
  return picker;
}

/** Recover a missing library, create a draft there and close it before switching back. */
test("repairs the showfile folder before loading a show", async ({
  page,
  backendSlot,
}, info) => {
  const original = join(backendSlot.dataDir, "shows");
  const moved = join(backendSlot.dataDir, "old shows");
  const tour = join(backendSlot.dataDir, "tour");
  renameSync(original, moved);
  mkdirSync(tour);
  const picker = await selectShow(page);
  await expect(picker.getByRole("alert")).toContainText(original);
  await expect(picker.getByRole("alert")).toHaveCSS("opacity", "1");
  await page.screenshot({ path: info.outputPath("unavailable.png") });
  const remote = await page.context().newPage();
  const otherPicker = await selectShow(remote);
  await expect(otherPicker.getByRole("alert")).toContainText(original);
  await page.bringToFront();
  await picker.getByRole("button", { name: "Desk Settings" }).click();
  const settings = page.getByRole("dialog", { name: "Desk Settings" });
  const field = settings.getByRole("textbox", { name: "Showfile folder" });
  await expect(field).toHaveValue(original);
  await expect(field).toBeEditable();
  await settings.getByRole("button", { name: "Use folder" }).click();
  await expect(settings.getByRole("alert")).toContainText(original);
  await field.fill(tour);
  await page.screenshot({ path: info.outputPath("desk-settings.png") });
  await settings.getByRole("button", { name: "Use folder" }).click();
  await expect(settings).toBeHidden();
  await expect(picker.getByText("No showfiles found.")).toBeVisible();
  await expect(otherPicker.getByText("No showfiles found.")).toBeVisible();
  await remote.close();
  expect(
    JSON.parse(
      readFileSync(join(backendSlot.dataDir, "showfile-folder.json"), "utf8"),
    ),
  ).toBe(tour);
  expect(existsSync(original)).toBe(false);
  await picker.getByRole("button", { name: "New showfile" }).click();
  const input = page.getByLabel("Show name");
  await input.fill("Concert");
  await input.press("Enter");
  const menu = page.locator("button[title='Menu']");
  await expect(menu).toBeVisible();
  await expect
    .poll(() => existsSync(join(tour, "Concert.nightfall-show", "draft")))
    .toBe(true);
  await menu.click();
  await page
    .getByRole("button", { name: "Save Showfile", exact: true })
    .click();
  await expect
    .poll(() => existsSync(join(tour, "Concert.nightfall-show", "revisions")))
    .toBe(true);
  await menu.click();
  await page.getByRole("button", { name: "Open Showfile" }).click();
  await picker.getByRole("button", { name: "Desk Settings" }).click();
  await expect(field).toHaveValue(tour);
  await expect(field).not.toBeEditable();
  await expect(settings).toContainText("Close the current show");
  await page.screenshot({ path: info.outputPath("active-show.png") });
  await settings.getByRole("button", { name: "Cancel" }).click();
  await picker
    .getByRole("button", { name: "Close open showfile dialog" })
    .click();
  await menu.click();
  await page
    .getByRole("button", { name: "Close Showfile", exact: true })
    .click();
  await expect(picker).toBeVisible();
  await picker.getByRole("button", { name: "Desk Settings" }).click();
  await expect(field).toBeEditable();
  await field.fill(moved);
  await settings.getByRole("button", { name: "Use folder" }).click();
  await expect(
    picker.getByText("default", { exact: true }).first(),
  ).toBeVisible();
  expect(existsSync(join(tour, "Concert.nightfall-show"))).toBe(true);
});

test.describe("engine override", () => {
  test.use({ overrideShowfiles: true });

  /** A headless operator can lock storage without a client preference. */
  test("explains the read-only showfile folder", async ({
    page,
    backendSlot,
  }, info) => {
    const picker = await selectShow(page);
    await picker.getByRole("button", { name: "Desk Settings" }).click();
    const dialog = page.getByRole("dialog", { name: "Desk Settings" });
    const field = dialog.getByRole("textbox");
    await expect(field).toHaveValue(join(backendSlot.dataDir, "shows"));
    await expect(field).not.toBeEditable();
    await expect(dialog).toContainText("NIGHTFALL_SHOWFILES_DIR");
    await page.screenshot({ path: info.outputPath("environment.png") });
  });
});
