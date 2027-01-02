// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { randomUUID } from "node:crypto";
import { mkdirSync, readFileSync, truncateSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  createLibraryShowSync,
  showfileRevisionsSync,
  writeShowfileRevisionSync,
} from "../../scripts/showfile-storage.mjs";
import { API_BASE } from "../lib/api-path";
import { ShowfileProblemCode } from "../types";
import { prepareFreshBackendShowfile } from "./backend-showfile";
import { expect, type Page, test } from "./playwright-fixtures";
import { waitForDockviewApp } from "./showfile-startup";

const SHOWFILE_FIXTURE_PATH =
  "crates/app-runtime/tests/data/procedural-showfile-parse-data.json";
const OPEN_SHOW_NAME = "Main Stage";

test.setTimeout(90_000);

/** Collection operations must never shadow a real show, including a case variant. */
test("show names and revision selectors dispatch independently", async ({
  backendSlot,
  request,
}) => {
  const base = `http://127.0.0.1:${backendSlot.backendPort}${API_BASE}/showfiles`;
  const snapshot = readFileSync(SHOWFILE_FIXTURE_PATH, "utf8");
  let url = "";
  for (const name of [
    "current",
    "convert",
    "trash",
    "deleted",
    "validate",
    "Été #1 %?",
  ]) {
    const folder = createLibraryShowSync(backendSlot.dataDir, name);
    writeShowfileRevisionSync(folder, snapshot);
    const { id } = JSON.parse(
      readFileSync(join(folder, "manifest.json"), "utf8"),
    );
    url = `${base}/${id}`;
    const taken = await request.post(`${base}/availability`, {
      data: { name: name.toUpperCase() },
    });
    expect(await taken.json()).toMatchObject({ available: false });
    const metadata = await request.get(url);
    expect(metadata.status()).toBe(200);
    expect(await metadata.json()).toEqual({ id, name });
    const draft = await request.get(`${url}/revisions/draft`);
    expect(draft.headers()["cache-control"]).toBe("no-store");
    expect(await draft.json()).toEqual({ draft: null });
    const validation = await request.post(`${url}/validate`, { data: {} });
    expect(validation.headers()["content-type"]).toBe("application/x-ndjson");
    expect(
      (await validation.text())
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line))
        .at(-1).type,
    ).toBe("result");
  }
  const conflict = await request.post(`${url}/validate`, {
    data: { revision: "old", draft: true },
  });
  expect(conflict.status()).toBe(422);
  expect((await conflict.json()).code).toBe("conflicting_selectors");
  const absent = await request.get(`${base}/${randomUUID()}`);
  expect(absent.status()).toBe(404);
  expect((await absent.json()).code).toBe(ShowfileProblemCode.ShowfileNotFound);
  const invalid = await request.get(`${base}/bad-id`);
  expect(invalid.status()).toBe(400);
  const free = await request.post(`${base}/availability`, {
    data: { name: "Unclaimed" },
  });
  expect(await free.json()).toMatchObject({ available: true });
});

/** Starts the app on a fresh show saved as "Main Stage", so messages can name the open show. */
async function openAppOnMainStage(page: Page, backendPort: number) {
  const freshName = await prepareFreshBackendShowfile(backendPort);
  await page.addInitScript((name) => {
    window.localStorage.setItem("nightfall.currentShowfileName", name);
  }, freshName);
  await page.goto("/?startup:draftRecovery=false");
  await waitForDockviewApp(page);
  const saved = await page.evaluate(
    (name) =>
      (window as any).appStores.sendAndAwait({
        module: "ShowfileCommand",
        command: { type: "SaveNamedShowfile", data: name },
      }),
    OPEN_SHOW_NAME,
  );
  expect(saved.outcome.type).toBe("Succeeded");
}

/** Opens the Open Showfile dialog and expands one show's saves. */
async function openPickerOnShow(page: Page, name: string) {
  await page.locator("button[title='Menu']").click();
  await page.getByRole("button", { name: "Open Showfile" }).click();
  const picker = page.getByRole("dialog", { name: "Open Showfile" });
  await picker
    .getByRole("button", { name: `Show revisions for ${name}`, exact: true })
    .click();
  return picker;
}

/** Returns the name of the show the web UI considers open. */
function currentShowName(page: Page): Promise<string | null> {
  return page.evaluate(() =>
    window.localStorage.getItem("nightfall.currentShowfileName"),
  );
}

/**
 * Verifies opening a show whose newest save is damaged says which show is damaged and which
 * one keeps running, and opens the earlier save from the message.
 */
test("a damaged latest save offers the earlier save", async ({
  backendSlot,
  page,
}) => {
  const tour = createLibraryShowSync(backendSlot.dataDir, "Tour");
  const snapshot = readFileSync(SHOWFILE_FIXTURE_PATH, "utf8");
  writeShowfileRevisionSync(tour, snapshot);
  writeShowfileRevisionSync(tour, snapshot);
  const newest = showfileRevisionsSync(tour).at(-1);
  if (!newest) throw new Error("the seeded show has no save");
  writeFileSync(join(newest.dir, "showfile.json.gz"), "not a saved show");

  await openAppOnMainStage(page, backendSlot.backendPort);
  const picker = await openPickerOnShow(page, "Tour");
  await picker
    .getByRole("button", { name: "Open saved showfile Tour" })
    .click();

  const message = page.getByRole("dialog", {
    name: "The Tour showfile is damaged",
  });
  await expect(message).toContainText("The Tour save from today at");
  await expect(message).toContainText(
    `is damaged and could not be loaded. You can try loading an earlier revision, or return to the current ${OPEN_SHOW_NAME} show.`,
  );
  await expect(message).toContainText("The preceding save is from today at");
  await page.screenshot({ path: test.info().outputPath("damaged-save.png") });

  await message.getByRole("button", { name: "Choose another" }).click();
  await expect(message).toBeHidden();
  await expect(picker).toBeVisible();
  await picker
    .getByRole("button", { name: "Open saved showfile Tour" })
    .click();
  await message.getByRole("button", { name: "Return to current show" }).click();
  await expect(message).toBeHidden();
  await expect(picker).toBeHidden();
  expect(await currentShowName(page)).toBe(OPEN_SHOW_NAME);

  const reopened = await openPickerOnShow(page, "Tour");
  await reopened
    .getByRole("button", { name: "Open saved showfile Tour" })
    .click();

  await message.getByRole("button", { name: "Open prior save" }).click();
  await expect(message).toBeHidden();
  await expect(picker).toBeHidden();
  await expect.poll(() => currentShowName(page)).toBe("Tour");
  await waitForDockviewApp(page);
});

/**
 * Verifies a show whose latest save cannot be read at all does not open the save before it
 * without saying so.
 */
test("an unreadable latest save is not skipped silently", async ({
  backendSlot,
  page,
}) => {
  const arena = createLibraryShowSync(backendSlot.dataDir, "Arena");
  const snapshot = readFileSync(SHOWFILE_FIXTURE_PATH, "utf8");
  writeShowfileRevisionSync(arena, snapshot);
  writeShowfileRevisionSync(arena, snapshot);
  const newest = showfileRevisionsSync(arena).at(-1);
  if (!newest) throw new Error("the seeded show has no save");
  writeFileSync(join(newest.dir, "manifest.json"), "{");

  await openAppOnMainStage(page, backendSlot.backendPort);
  const picker = await openPickerOnShow(page, "Arena");
  await picker
    .getByRole("button", { name: "Open saved showfile Arena" })
    .click();

  const message = page.getByRole("dialog", {
    name: "The Arena showfile is damaged",
  });
  await expect(message).toContainText(
    /The Arena save from today at .+ is damaged and could not be loaded\./,
  );
  await expect(message).toContainText("The preceding save is from today at");
  await page.screenshot({
    path: test.info().outputPath("unreadable-latest-save.png"),
  });
  await message.getByRole("button", { name: "Open prior save" }).click();
  await expect(picker).toBeHidden();
  await expect.poll(() => currentShowName(page)).toBe("Arena");
  await waitForDockviewApp(page);
});

/**
 * Verifies opening a show with a missing file lists it, and that the show opens
 * once the operator chooses to open it anyway. A double click validates the show only once.
 */
test("a missing file is listed and the show can open anyway", async ({
  backendSlot,
  page,
}) => {
  const club = createLibraryShowSync(backendSlot.dataDir, "Club");
  writeShowfileRevisionSync(club, readFileSync(SHOWFILE_FIXTURE_PATH, "utf8"), {
    "timeline-audio/intro.mp3": {
      file: "intro-0a1b2c3d.mp3",
      sha256:
        "0a1b2c3d00000000000000000000000000000000000000000000000000000000",
    },
  });

  await openAppOnMainStage(page, backendSlot.backendPort);
  const picker = await openPickerOnShow(page, "Club");
  let validations = 0;
  page.on("request", (request) => {
    if (
      request.method() === "POST" &&
      request.url().includes(`${API_BASE}/showfiles/`) &&
      request.url().endsWith("/validate")
    )
      validations += 1;
  });
  // A double click must not start a second validation next to the first.
  await picker
    .getByRole("button", { name: "Open saved showfile Club" })
    .dblclick();

  const message = page.getByRole("dialog", {
    name: "A file of Club is missing or damaged",
  });
  await expect(message).toContainText("timeline-audio/intro.mp3 is missing");
  expect(validations).toBe(1);
  await page.screenshot({ path: test.info().outputPath("missing-file.png") });
  await message.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(message).toBeHidden();
  await expect(picker).toBeVisible();
  expect(await currentShowName(page)).toBe(OPEN_SHOW_NAME);

  await picker
    .getByRole("button", { name: "Open saved showfile Club" })
    .click();
  await message.getByRole("button", { name: "Open anyway" }).click();
  await expect(picker).toBeHidden();
  await expect.poll(() => currentShowName(page)).toBe("Club");
  await waitForDockviewApp(page);
});

/** Writes the show Festival with one audio file of `bytes`, so that validating it takes a while. */
function writeShowWithLargeAudio(dataRoot: string, bytes: number) {
  const festival = createLibraryShowSync(dataRoot, "Festival");
  // A sparse file takes no disk space and still has to be read in full.
  mkdirSync(join(festival, "assets", "audio"), { recursive: true });
  const stored = join(festival, "assets", "audio", "set-0a1b2c3d.wav");
  writeFileSync(stored, "");
  truncateSync(stored, bytes);
  writeShowfileRevisionSync(
    festival,
    readFileSync(SHOWFILE_FIXTURE_PATH, "utf8"),
    {
      "timeline-audio/set.wav": {
        file: "audio/set-0a1b2c3d.wav",
        sha256:
          "0a1b2c3d00000000000000000000000000000000000000000000000000000000",
      },
    },
  );
}

/**
 * Verifies a validation that takes a while shows how much it has read, and reports a file
 * whose contents are not what was saved.
 */
test("a long file validation shows its progress", async ({
  backendSlot,
  page,
}) => {
  writeShowWithLargeAudio(backendSlot.dataDir, 3_000_000_000);

  await openAppOnMainStage(page, backendSlot.backendPort);
  const picker = await openPickerOnShow(page, "Festival");
  await picker
    .getByRole("button", { name: "Open saved showfile Festival" })
    .click();

  const progress = page.getByRole("dialog", { name: "Validating Festival" });
  await expect(progress).toContainText(/of 3\.0 GB/);
  await expect(
    progress.getByRole("progressbar", { name: "File validation progress" }),
  ).toBeVisible();
  await page.screenshot({
    path: test.info().outputPath("validation-progress.png"),
  });

  const message = page.getByRole("dialog", {
    name: "A file of Festival is missing or damaged",
  });
  await expect(message).toContainText(
    "timeline-audio/set.wav has changed since it was saved",
    { timeout: 60_000 },
  );
  await expect(progress).toBeHidden();
  await message.getByRole("button", { name: "Cancel", exact: true }).click();
});

/**
 * Verifies the operator can stop a validation that takes a while: Cancel goes back to the list
 * with nothing opened, and Open anyway opens the show without waiting for the result.
 */
test("a long file validation can be cancelled or skipped", async ({
  backendSlot,
  page,
}) => {
  // Large enough that the validation is still running when the buttons are pressed.
  writeShowWithLargeAudio(backendSlot.dataDir, 40_000_000_000);

  await openAppOnMainStage(page, backendSlot.backendPort);
  const picker = await openPickerOnShow(page, "Festival");
  const openFestival = picker.getByRole("button", {
    name: "Open saved showfile Festival",
  });
  const progress = page.getByRole("dialog", { name: "Validating Festival" });

  await openFestival.click();
  await progress.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(progress).toBeHidden();
  await expect(picker).toBeVisible();
  expect(await currentShowName(page)).toBe(OPEN_SHOW_NAME);

  await openFestival.click();
  await expect(progress).toBeVisible();
  await page.screenshot({
    path: test.info().outputPath("validation-progress-buttons.png"),
  });
  await progress.getByRole("button", { name: "Open anyway" }).click();
  await expect(progress).toBeHidden();
  await expect(picker).toBeHidden();
  await expect.poll(() => currentShowName(page)).toBe("Festival");
  await waitForDockviewApp(page);
});
