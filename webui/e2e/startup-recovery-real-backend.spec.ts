// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  readDraftShowfileJsonSync,
  showfileRevisionsSync,
  writeShowfileRevisionSync,
} from "../../scripts/showfile-storage.mjs";
import { prepareFreshBackendShowfile } from "./backend-showfile";
import { expect, type Page, test } from "./playwright-fixtures";

const SHOWFILE_FIXTURE_PATH =
  "crates/app-runtime/tests/data/procedural-showfile-parse-data.json";
const SHOWFILE_SNAPSHOT_FILENAME = "showfile.json";
const SHOWFILE_FOLDER_EXTENSION = "nightfall-show";
const CURRENT_SHOWFILE_STORAGE_KEY = "nightfall.currentShowfileName";

type SeededStartupDraft = {
  name: string;
  savedDir: string;
  draftDir: string;
};

/** Return a stable folder path for one showfile name under the backend data root. */
function showfileDir(dataRoot: string, name: string): string {
  return join(dataRoot, "shows", `${name}.${SHOWFILE_FOLDER_EXTENSION}`);
}

/** Return the working draft folder of one showfile under the backend data root. */
function draftDir(dataRoot: string, name: string): string {
  return join(showfileDir(dataRoot, name), "draft");
}

/** Write saved and draft showfile folders that the real backend can discover. */
function seedStartupDraft(dataRoot: string, name: string): SeededStartupDraft {
  const savedDir = showfileDir(dataRoot, name);
  const draftShowfileDir = draftDir(dataRoot, name);
  const seed = { name, savedDir, draftDir: draftShowfileDir };

  const savedSnapshot = JSON.parse(readFileSync(SHOWFILE_FIXTURE_PATH, "utf8"));
  const draftSnapshot = {
    ...savedSnapshot,
    metadata: {
      ...savedSnapshot.metadata,
      last_saved_unix_sec:
        Number(savedSnapshot.metadata?.last_saved_unix_sec ?? 0) + 1,
    },
    settings: {
      ...savedSnapshot.settings,
      programming: {
        ...savedSnapshot.settings?.programming,
        auto_select: !savedSnapshot.settings?.programming?.auto_select,
      },
    },
  };

  writeShowfileRevisionSync(
    savedDir,
    `${JSON.stringify(savedSnapshot, null, 2)}\n`,
  );
  mkdirSync(draftShowfileDir, { recursive: true });
  writeFileSync(
    join(draftShowfileDir, SHOWFILE_SNAPSHOT_FILENAME),
    `${JSON.stringify(draftSnapshot, null, 2)}\n`,
  );

  return seed;
}

/** Prepare the browser to start on a specific recoverable draft showfile. */
async function setStartupShowfile(
  page: Page,
  showfileName: string,
): Promise<void> {
  await page.addInitScript(
    ({ key, value }) => {
      window.localStorage.clear();
      window.localStorage.setItem(key, value);
    },
    { key: CURRENT_SHOWFILE_STORAGE_KEY, value: showfileName },
  );
}

/** Verifies the real backend Load Draft path reaches the full app shell. */
test("loads the app shell after choosing a real startup draft", async ({
  backendSlot,
  page,
}) => {
  const seed = seedStartupDraft(backendSlot.dataDir, "real-load-draft");
  await setStartupShowfile(page, seed.name);

  await page.goto("/?startup:draftRecovery=true");
  const dialog = page.getByRole("dialog", {
    name: `Resume your work on ${seed.name}?`,
  });
  await expect(dialog).toBeVisible();

  await dialog.getByRole("button", { name: "Load Draft" }).click();
  await expect(dialog).toBeHidden();
  await expect(page.locator("button[title='Menu']")).toBeVisible();
});

/** Wait for the shell to finish loading and for the splash to uncover the show. */
async function waitForShowToOpen(page: Page): Promise<void> {
  await expect(page.getByTestId("startup-splash")).toHaveCount(0, {
    timeout: 30_000,
  });
  await expect(page.locator("button[title='Menu']")).toBeVisible();
}

/** A damaged save must leave the original draft available to the same recovery prompt. */
test("Keep Saved preserves draft-only edits when the saved show is corrupt", async ({
  backendSlot,
  page,
}, testInfo) => {
  test.setTimeout(90_000);
  const seed = seedStartupDraft(backendSlot.dataDir, "evening-show");
  const draft = JSON.parse(readDraftShowfileJsonSync(seed.savedDir));
  const group = draft.groups[0].identifiers;
  group.label = "Unsaved balcony lights";
  const original = JSON.stringify(draft);
  writeFileSync(join(seed.draftDir, SHOWFILE_SNAPSHOT_FILENAME), original);
  await setStartupShowfile(page, seed.name);
  await page.goto("/?startup:draftRecovery=true");
  const dialog = page.getByRole("dialog", {
    name: `Resume your work on ${seed.name}?`,
  });
  await expect(dialog).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath("recovery.png"),
    animations: "disabled",
  });

  // Damage the save after the real validation passes so activation itself must fail.
  const [save] = showfileRevisionsSync(seed.savedDir);
  await page.route(
    `**/api/showfiles/validate?name=${seed.name}`,
    async (route) => {
      const response = await route.fetch();
      writeFileSync(join(save.dir, "showfile.json.gz"), "damaged save");
      await route.fulfill({ response });
    },
  );
  const [discovery] = await Promise.all([
    page.waitForResponse("**/api/showfiles", { timeout: 20_000 }),
    dialog.getByRole("button", { name: "Keep Saved" }).click(),
  ]);
  expect(discovery.ok()).toBe(true);
  await expect(dialog.getByRole("document").getByRole("alert")).toContainText(
    "Choose Load Draft to recover your edits.",
  );
  const loadDraft = dialog.getByRole("button", { name: "Load Draft" });
  await expect(loadDraft).toBeEnabled();
  await page.screenshot({
    path: testInfo.outputPath("saved-load-failed.png"),
    animations: "disabled",
  });
  expect(readDraftShowfileJsonSync(seed.savedDir)).toBe(original);
  await loadDraft.click();
  await waitForShowToOpen(page);
  await expect(
    page.getByText(group.label, { exact: true }).first(),
  ).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath("draft-loaded.png"),
    animations: "disabled",
  });
});

/** Cancel leaves the draft untouched. Only a completed Keep Saved replaces its edits. */
test("cancelling Keep Saved preserves edits until a successful retry", async ({
  backendSlot,
  page,
}, testInfo) => {
  test.setTimeout(90_000);
  const seed = seedStartupDraft(backendSlot.dataDir, "encore");
  const original = readDraftShowfileJsonSync(seed.savedDir);
  // A missing file gives the operator a real choice to cancel before activation.
  writeShowfileRevisionSync(
    seed.savedDir,
    readFileSync(SHOWFILE_FIXTURE_PATH, "utf8"),
    {
      "timeline-audio/intro.mp3": {
        file: "intro-0a1b2c3d.mp3",
        sha256: "0a1b2c3d".padEnd(64, "0"),
      },
    },
  );
  await setStartupShowfile(page, seed.name);
  await page.goto("/?startup:draftRecovery=true");
  const prompt = page.getByRole("dialog", {
    name: `Resume your work on ${seed.name}?`,
  });
  const saved = prompt.getByRole("button", { name: "Keep Saved" });
  const warning = page.getByRole("dialog", {
    name: `A file of ${seed.name} is missing or damaged`,
  });
  await saved.click();
  await expect(warning).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath("cancel-warning.png"),
    animations: "disabled",
  });
  await warning.getByRole("button", { name: "Cancel" }).click();
  await expect(warning).toBeHidden();
  await expect(
    prompt.getByRole("button", { name: "Load Draft" }),
  ).toBeEnabled();
  expect(readDraftShowfileJsonSync(seed.savedDir)).toBe(original);

  await saved.click();
  await warning.getByRole("button", { name: "Open anyway" }).click();
  await waitForShowToOpen(page);
  const current = JSON.parse(readDraftShowfileJsonSync(seed.savedDir));
  expect(current.settings.programming.auto_select).toBe(
    !JSON.parse(original).settings.programming.auto_select,
  );
});

/** Opening a saved version through the picker replaces the draft with the saved settings. */
test("the startup picker replaces the draft on a successful saved load", async ({
  backendSlot,
  page,
}, testInfo) => {
  test.setTimeout(90_000);
  const seed = seedStartupDraft(backendSlot.dataDir, "matinee");
  const original = JSON.parse(readDraftShowfileJsonSync(seed.savedDir));
  await setStartupShowfile(page, seed.name);
  await page.goto("/?startup:draftRecovery=true");
  await page.getByRole("button", { name: "Manage showfiles" }).click();
  const picker = page.getByRole("dialog", { name: "Open Showfile" });
  await picker
    .getByRole("button", { name: `Show revisions for ${seed.name}` })
    .click();
  const saved = picker.getByRole("button", {
    name: `Revert to saved showfile ${seed.name}`,
  });
  await expect(saved).toContainText("Replaces draft on open");
  await page.screenshot({
    path: testInfo.outputPath("revert.png"),
    animations: "disabled",
  });
  await saved.click();
  await waitForShowToOpen(page);
  const current = JSON.parse(readDraftShowfileJsonSync(seed.savedDir));
  expect(current.settings.programming.auto_select).toBe(
    !original.settings.programming.auto_select,
  );
});

/** Verifies an already-Ready backend world cannot complete a newly requested swap or hide its failure prompt. */
test("keeps world-swap phases owned while the old world is Ready", async ({
  backendSlot,
  page,
}) => {
  const showfileName = await prepareFreshBackendShowfile(
    backendSlot.backendPort,
  );
  await setStartupShowfile(page, showfileName);
  await page.goto("/");
  await expect(page.locator("button[title='Menu']")).toBeVisible();

  const heldPhases = await page.evaluate(async () => {
    const { appLifecycle, transitionAppLifecycle } = (
      await window.__nightfallHarness.load("app")
    ).appLifecycle;
    const { backendAppState } = window.__nightfallTest.runtime;
    const phases: string[] = [backendAppState()];
    try {
      for (const type of [
        "loading-saved",
        "loading-draft",
        "showfile-prompt",
      ] as const) {
        transitionAppLifecycle({ type });
        await new Promise<void>((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
        );
        phases.push(appLifecycle.get().phase);
      }
    } finally {
      transitionAppLifecycle({ type: "interactive" });
    }
    return phases;
  });
  expect(heldPhases).toEqual([
    "Ready",
    "startup-loading-saved",
    "startup-loading-draft",
    "startup-showfile-prompt",
  ]);
});

for (const scenario of [
  "both",
  "saved-only",
  "draft-only",
  "neither",
] as const) {
  /** Checks welcome actions against real snapshot deletion and loads the available default. */
  test(`startup availability: ${scenario}`, async ({
    backendSlot,
    page,
  }, testInfo) => {
    const seed = seedStartupDraft(backendSlot.dataDir, `startup-${scenario}`);
    await setStartupShowfile(page, seed.name);
    if (scenario === "neither") {
      rmSync(seed.savedDir, { recursive: true });
    } else if (scenario === "draft-only") {
      // A show that was never saved keeps an empty folder for its saves.
      const revisions = join(seed.savedDir, "revisions");
      rmSync(revisions, { recursive: true });
      mkdirSync(revisions);
    } else if (scenario === "saved-only") {
      rmSync(seed.draftDir, { recursive: true });
    }
    await page.goto("/?startup:draftRecovery=true");
    const dialog = page.getByRole("dialog", {
      name: `Resume your work on ${seed.name}?`,
    });
    if (scenario === "neither") {
      await expect(dialog).toBeHidden();
      await expect(
        page.getByRole("dialog", { name: "Open Showfile", exact: true }),
      ).toBeVisible();
      await expect(
        page.getByRole("button", {
          name: `Show revisions for ${seed.name}`,
          exact: true,
        }),
      ).toBeHidden();
    } else {
      await expect(dialog).toBeVisible();
      const saved = dialog.getByRole("button", { name: "Keep Saved" });
      const draft = dialog.getByRole("button", { name: "Load Draft" });
      await expect(saved).toBeVisible();
      await expect(draft).toBeVisible();
      if (scenario === "draft-only") await expect(saved).toBeDisabled();
      else await expect(saved).toBeEnabled();
      if (scenario === "saved-only") await expect(draft).toBeDisabled();
      else await expect(draft).toBeEnabled();
      await expect(scenario === "saved-only" ? saved : draft).toBeFocused();
    }
    await page.screenshot({
      path: testInfo.outputPath(`startup-${scenario}.png`),
      animations: "disabled",
    });
    if (scenario !== "neither") {
      await page.keyboard.press("Enter");
      await expect(dialog).toBeHidden();
      await expect(page.locator("button[title='Menu']")).toBeVisible();
    }
  });
}
