// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { showfileRevisionsSync } from "../../scripts/showfile-storage.mjs";
import { expect, test } from "./playwright-fixtures";

const SHOWFILE_FIXTURE_PATH =
  "crates/app-runtime/tests/data/procedural-showfile-parse-data.json";
const SHOW_NAME = "Tour";

test.setTimeout(90_000);

/**
 * Writes a show the way earlier versions stored it at the top of the data directory: the saved
 * show, one earlier save under `backups/` and a working draft under `drafts/`.
 */
function seedOldLayoutShow(dataRoot: string, name: string): void {
  const snapshot = readFileSync(SHOWFILE_FIXTURE_PATH, "utf8");
  for (const folder of [
    `${name}.nightfall-show`,
    join("backups", `${name}-20260520-010203.nightfall-show`),
    join("drafts", `${name}.nightfall-show`),
  ]) {
    const directory = join(dataRoot, folder);
    mkdirSync(join(directory, "timeline-audio"), { recursive: true });
    writeFileSync(join(directory, "showfile.json"), snapshot);
    writeFileSync(join(directory, "timeline-audio", "song.mp3"), "song");
  }
}

/**
 * Verifies startup asks before converting shows of an earlier version, and that converting
 * offers the show's draft, lists the show with its earlier save and keeps the original in Recently deleted.
 */
test("startup converts shows of an earlier version after asking", async ({
  backendSlot,
  page,
}) => {
  seedOldLayoutShow(backendSlot.dataDir, SHOW_NAME);
  await page.addInitScript((name) => {
    window.localStorage.clear();
    window.localStorage.setItem("nightfall.currentShowfileName", name);
  }, SHOW_NAME);

  await page.goto("/?startup:draftRecovery=true");
  const prompt = page.getByRole("dialog", { name: "Convert your shows" });
  await expect(prompt).toContainText("1 show from an earlier version");
  await expect(prompt).toContainText("Recently deleted");
  await expect(prompt.getByRole("button", { name: "Quit" })).toBeVisible();
  await page.screenshot({ path: test.info().outputPath("convert-prompt.png") });

  await prompt.getByRole("button", { name: "Convert", exact: true }).click();
  await expect(prompt).toBeHidden();
  await expect(page.locator('[data-component="Toast"]')).toContainText(
    "Converted 1 show. The originals are in Recently deleted for 7 days.",
  );

  const resume = page.getByRole("dialog", {
    name: `Resume your work on ${SHOW_NAME}?`,
  });
  await expect(
    resume.getByRole("button", { name: "Load Draft" }),
  ).toBeEnabled();
  await resume.getByRole("button", { name: "Manage showfiles" }).click();
  const picker = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(
    picker.getByRole("button", { name: `Show revisions for ${SHOW_NAME}` }),
  ).toBeVisible();
  const trash = picker.getByRole("region", { name: "Recently deleted" });
  await expect(
    trash.getByText(`${SHOW_NAME}, before conversion`),
  ).toBeVisible();
  await page.screenshot({ path: test.info().outputPath("converted.png") });

  const showDir = join(
    backendSlot.dataDir,
    "shows",
    `${SHOW_NAME}.nightfall-show`,
  );
  expect(showfileRevisionsSync(showDir)).toHaveLength(2);
  expect(existsSync(join(showDir, "draft", "showfile.json"))).toBe(true);
  expect(existsSync(join(backendSlot.dataDir, "backups"))).toBe(false);
  expect(
    existsSync(join(backendSlot.dataDir, `${SHOW_NAME}.nightfall-show`)),
  ).toBe(false);
});
