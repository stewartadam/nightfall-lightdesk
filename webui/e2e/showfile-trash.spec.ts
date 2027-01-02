// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { readFileSync } from "node:fs";
import { basename } from "node:path";
import {
  createLibraryShowSync,
  writeShowfileRevisionSync,
} from "../../scripts/showfile-storage.mjs";
import { prepareFreshBackendShowfile } from "./backend-showfile";
import { expect, type Page, test } from "./playwright-fixtures";
import { waitForDockviewApp } from "./showfile-startup";

test.setTimeout(90_000);

/** Opens the Open Showfile dialog from the status bar menu. */
async function openShowfileDialog(page: Page) {
  await page.locator("button[title='Menu']").click();
  await page.getByRole("button", { name: "Open Showfile" }).click();
  const dialog = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(dialog).toBeVisible();
  return dialog;
}

/** Confirms the delete confirmation prompt with the given confirm label. */
async function confirmPrompt(page: Page, title: string, label: string) {
  const prompt = page.locator('[data-modal-kind="delete-confirm"]');
  await expect(prompt.getByRole("heading", { name: title })).toBeVisible();
  await prompt.getByRole("button", { name: label, exact: true }).click();
  await expect(prompt).toBeHidden();
}

/** Two shows deleted under the same name can be restored by their distinct labels. */
test("trash labels distinguish shows that shared a name", async ({
  backendSlot,
  page,
}) => {
  await page.goto("/?startup:draftRecovery=false");
  await waitForDockviewApp(page);
  const snapshot = readFileSync(
    "crates/app-runtime/tests/data/procedural-showfile-parse-data.json",
    "utf8",
  );
  const ids: string[] = [];
  for (let i = 0; i < 2; i++) {
    const folder = createLibraryShowSync(backendSlot.dataDir, "Tour");
    writeShowfileRevisionSync(folder, snapshot);
    ids.push(basename(folder, ".nightfall-show"));
    const dialog = await openShowfileDialog(page);
    await dialog
      .getByRole("button", { name: "Delete showfile Tour", exact: true })
      .click();
    await confirmPrompt(page, "Delete Showfile", "Delete");
    await expect(
      dialog.getByRole("button", { name: "Delete showfile Tour" }),
    ).toHaveCount(0);
    await dialog
      .getByRole("button", { name: "Close open showfile dialog" })
      .click();
  }
  const dialog = await openShowfileDialog(page);
  const trash = dialog.getByRole("region", { name: "Recently deleted" });
  const buttons = ids.map((id) =>
    trash.getByRole("button", {
      name: `Restore showfile Tour (${id.slice(0, 8)})`,
      exact: true,
    }),
  );
  for (const button of buttons) await expect(button).toBeVisible();
  await page.screenshot({
    path: test.info().outputPath("distinct-deletions.png"),
  });
  await buttons[0].click();
  await expect(
    dialog.getByRole("button", {
      name: "Show revisions for Tour",
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    trash.getByRole("button", { name: "Restore showfile Tour", exact: true }),
  ).toBeVisible();
  expect(
    JSON.parse(
      readFileSync(
        `${backendSlot.dataDir}/shows/${ids[0]}.nightfall-show/manifest.json`,
        "utf8",
      ),
    ),
  ).toMatchObject({ id: ids[0], name: "Tour" });
});

/** Verifies deleting, restoring, and emptying the trash against a real backend. */
test("deletes, restores, and empties showfile trash", async ({
  backendSlot,
  page,
}) => {
  const deletedName = await prepareFreshBackendShowfile(
    backendSlot.backendPort,
  );
  const openName = await prepareFreshBackendShowfile(backendSlot.backendPort);
  await page.addInitScript((name) => {
    window.localStorage.setItem("nightfall.currentShowfileName", name);
  }, openName);
  await page.goto("/?startup:draftRecovery=false");
  await waitForDockviewApp(page);

  let dialog = await openShowfileDialog(page);
  await expect(
    dialog.getByRole("button", { name: `Delete showfile ${openName}` }),
  ).toBeDisabled();
  await dialog
    .getByRole("button", { name: `Show revisions for ${deletedName}` })
    .hover();
  await expect(
    dialog.getByRole("heading", { name: "Showfiles", exact: true }),
  ).toBeVisible();
  await page.screenshot({ path: test.info().outputPath("delete-hover.png") });
  await dialog
    .getByRole("button", { name: `Delete showfile ${deletedName}` })
    .click();
  await confirmPrompt(page, "Delete Showfile", "Delete");

  await expect(
    dialog.getByRole("button", { name: `Show revisions for ${deletedName}` }),
  ).toHaveCount(0);
  const trash = dialog.getByRole("region", { name: "Recently deleted" });
  await expect(trash.getByText(deletedName)).toBeVisible();
  await expect(trash.getByText(/Expires /)).toBeVisible();
  await page.screenshot({
    path: test.info().outputPath("recently-deleted.png"),
  });

  await trash
    .getByRole("button", { name: `Restore showfile ${deletedName}` })
    .click();
  await expect(
    dialog.getByRole("button", { name: `Show revisions for ${deletedName}` }),
  ).toBeVisible();
  await expect(trash).toBeHidden();

  await dialog
    .getByRole("button", { name: `Delete showfile ${deletedName}` })
    .click();
  await confirmPrompt(page, "Delete Showfile", "Delete");
  await expect(trash.getByText(deletedName)).toBeVisible();
  await trash.getByRole("button", { name: "Empty trash" }).click();
  await confirmPrompt(page, "Empty Trash", "Empty trash");
  await expect(trash).toBeHidden();

  await dialog
    .getByRole("button", { name: "Close open showfile dialog" })
    .click();
  dialog = await openShowfileDialog(page);
  await expect(
    dialog.getByRole("button", { name: `Show revisions for ${deletedName}` }),
  ).toHaveCount(0);
  await expect(
    dialog.getByRole("region", { name: "Recently deleted" }),
  ).toHaveCount(0);
});

/**
 * Verifies restoring a deleted show whose name another show has taken asks first, and brings
 * the show back under the next free name without touching the show that uses its name now.
 */
test("restoring a show with a taken name offers the next free name", async ({
  backendSlot,
  page,
}) => {
  const deletedName = await prepareFreshBackendShowfile(
    backendSlot.backendPort,
  );
  const openName = await prepareFreshBackendShowfile(backendSlot.backendPort);
  await page.addInitScript((name) => {
    window.localStorage.setItem("nightfall.currentShowfileName", name);
  }, openName);
  await page.goto("/?startup:draftRecovery=false");
  await waitForDockviewApp(page);

  let dialog = await openShowfileDialog(page);
  await dialog
    .getByRole("button", { name: `Delete showfile ${deletedName}` })
    .click();
  await confirmPrompt(page, "Delete Showfile", "Delete");
  await dialog
    .getByRole("button", { name: "Close open showfile dialog" })
    .click();
  const saved = await page.evaluate(
    (name) =>
      (window as any).appStores.sendAndAwait({
        module: "ShowfileCommand",
        command: { type: "SaveNamedShowfile", data: name },
      }),
    deletedName,
  );
  expect(saved.outcome.type).toBe("Succeeded");

  dialog = await openShowfileDialog(page);
  const trash = dialog.getByRole("region", { name: "Recently deleted" });
  await trash
    .getByRole("button", { name: `Restore showfile ${deletedName}` })
    .click();
  const prompt = page.getByRole("dialog", {
    name: `A show named "${deletedName}" already exists`,
  });
  await expect(prompt).toContainText(
    "delete or rename the show that uses the name now",
  );
  await page.screenshot({
    path: test.info().outputPath("restore-name-taken.png"),
  });
  await prompt.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(prompt).toBeHidden();
  await expect(trash.getByText(deletedName)).toBeVisible();
  await expect(page.locator('[data-component="Toast"]')).toHaveCount(0);

  await trash
    .getByRole("button", { name: `Restore showfile ${deletedName}` })
    .click();
  await prompt.getByRole("button", { name: "Restore with new name" }).click();
  await expect(prompt).toBeHidden();
  await expect(trash).toBeHidden();
  for (const name of [deletedName, `${deletedName} (2)`]) {
    await expect(
      dialog.getByRole("button", {
        name: `Show revisions for ${name}`,
        exact: true,
      }),
    ).toBeVisible();
  }
  const toast = page.locator('[data-component="Toast"]');
  await expect(toast).toHaveCount(1);
  await expect(toast).toContainText(`Restored "${deletedName} (2)"`);
  await expect(toast).not.toContainText("Repeated");
  await page.screenshot({
    path: test.info().outputPath("restored-under-free-name.png"),
  });
});
