// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  cpSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import {
  createLibraryShowSync,
  libraryShowSync,
  writeShowfileRevisionSync,
} from "../../scripts/showfile-storage.mjs";
import { prepareFreshBackendShowfile } from "./backend-showfile";
import { expect, type Page, test } from "./playwright-fixtures";

const SHOWFILE_FIXTURE_PATH =
  "crates/app-runtime/tests/data/procedural-showfile-parse-data.json";
const SHOWFILE_SNAPSHOT_FILENAME = "showfile.json";
const CURRENT_SHOWFILE_STORAGE_KEY = "nightfall.currentShowfileId";

type SeededStartupDraft = {
  name: string;
  savedDir: string;
  draftDir: string;
};

/** Write saved and draft showfile folders that the real backend can discover. */
function seedStartupDraft(dataRoot: string, name: string): SeededStartupDraft {
  const savedDir = createLibraryShowSync(dataRoot, name);
  const draftShowfileDir = join(savedDir, "draft");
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
async function setStartupShowfile(page: Page, savedDir: string): Promise<void> {
  const { id } = JSON.parse(
    readFileSync(join(savedDir, "manifest.json"), "utf8"),
  );
  await page.addInitScript(
    ({ key, value }) => {
      window.localStorage.clear();
      window.localStorage.setItem(key, value);
    },
    { key: CURRENT_SHOWFILE_STORAGE_KEY, value: id },
  );
}

/** Verifies the real backend Load Draft path reaches the full app shell. */
test("loads the app shell after choosing a real startup draft", async ({
  backendSlot,
  page,
}) => {
  const seed = seedStartupDraft(backendSlot.dataDir, "real-load-draft");
  await setStartupShowfile(page, seed.savedDir);

  await page.goto("/?startup:draftRecovery=true");
  const dialog = page.getByRole("dialog", {
    name: `Resume your work on ${seed.name}?`,
  });
  await expect(dialog).toBeVisible();

  await dialog.getByRole("button", { name: "Load Draft" }).click();
  await expect(dialog).toBeHidden();
  await expect(page.locator("button[title='Menu']")).toBeVisible();
});

/** Verifies an already-Ready backend world cannot complete a newly requested swap or hide its failure prompt. */
test("keeps world-swap phases owned while the old world is Ready", async ({
  backendSlot,
  page,
}) => {
  const showfileName = await prepareFreshBackendShowfile(
    backendSlot.backendPort,
  );
  await setStartupShowfile(
    page,
    libraryShowSync(backendSlot.dataDir, showfileName),
  );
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
  "name-reused",
] as const) {
  /** Checks welcome actions against real snapshot deletion and loads the available default. */
  test(`startup availability: ${scenario}`, async ({
    backendSlot,
    page,
  }, testInfo) => {
    const seed = seedStartupDraft(backendSlot.dataDir, `startup-${scenario}`);
    await setStartupShowfile(page, seed.savedDir);
    if (scenario === "neither" || scenario === "name-reused") {
      rmSync(seed.savedDir, { recursive: true });
      if (scenario === "name-reused")
        seedStartupDraft(backendSlot.dataDir, seed.name);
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
    if (scenario === "neither" || scenario === "name-reused") {
      await expect(dialog).toBeHidden();
      await expect(
        page.getByRole("dialog", { name: "Open Showfile", exact: true }),
      ).toBeVisible();
      await expect(
        page.getByRole("button", {
          name: `Show revisions for ${seed.name}`,
          exact: true,
        }),
      ).toHaveCount(scenario === "name-reused" ? 1 : 0);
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
    if (scenario !== "neither" && scenario !== "name-reused") {
      await page.keyboard.press("Enter");
      await expect(dialog).toBeHidden();
      await expect(page.locator("button[title='Menu']")).toBeVisible();
    }
  });
}

/** Importing a manual folder copy keeps both histories and leaves the original selection intact. */
test("repairs a copied folder without replacing the original show", async ({
  page,
  backendSlot,
}, testInfo) => {
  const root = backendSlot.dataDir;
  const original = seedStartupDraft(root, "Summer Tour");
  const copied = join(root, "shows", "Summer backup.nightfall-show");
  cpSync(original.savedDir, copied, { recursive: true });
  await setStartupShowfile(page, original.savedDir);
  await page.goto("/?startup:draftRecovery=true");
  const picker = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(picker).toBeVisible();
  const action = picker.getByRole("button", { name: "Import as copy" });
  await expect(action).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("copied-folders.png") });
  await action.click();
  const dialog = page.getByRole("dialog", {
    name: "Import as independent copy",
  });
  await expect(dialog).toContainText("Summer backup.nightfall-show");
  const input = dialog.getByLabel("New show name");
  await input.fill("summer tour");
  await dialog.getByRole("button", { name: "Import copy" }).click();
  await expect(dialog.getByRole("alert")).toContainText("already exists");
  await input.fill("Autumn Tour");
  await page.screenshot({ path: testInfo.outputPath("import-copy.png") });
  await dialog.getByRole("button", { name: "Import copy" }).click();
  await expect(dialog).toBeHidden();
  await expect(
    picker.getByRole("button", { name: "Show revisions for Autumn Tour" }),
  ).toBeVisible();
  await picker
    .getByRole("button", { name: "Show revisions for Summer Tour" })
    .click();
  await expect(
    picker.getByRole("button", { name: "Load draft for Summer Tour" }),
  ).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("independent-shows.png") });
  expect(libraryShowSync(root, original.name)).toBe(original.savedDir);
  expect(libraryShowSync(root, "Autumn Tour")).not.toBe(original.savedDir);
});
