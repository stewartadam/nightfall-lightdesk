// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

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

/** Cancel keeps the current show, and replacing another show leaves a restorable copy. */
test("named save asks before replacing another show", async ({
  backendSlot,
  page,
}) => {
  const source = await prepareFreshBackendShowfile(backendSlot.backendPort);
  await page.addInitScript((name) => {
    window.localStorage.setItem("nightfall.currentShowfileName", name);
  }, source);
  await page.goto("/?startup:draftRecovery=false");
  await waitForDockviewApp(page);
  const input = page.getByRole("textbox", {
    name: "Command input",
    exact: true,
  });
  const prompt = page.getByRole("dialog", { name: 'Replace "sample"?' });
  for (const action of ["Cancel", "Replace"]) {
    await input.fill("save sample");
    await input.press("Enter");
    await expect(prompt).toBeVisible();
    await expect(prompt).toContainText("Recently deleted");
    await expect(prompt.getByRole("document")).toHaveCSS("opacity", "1", {
      timeout: 20_000,
    });
    await expect(prompt.getByRole("button", { name: "Cancel" })).toBeFocused();
    await page.screenshot({
      path: test.info().outputPath("confirm-replace.png"),
    });
    await prompt.getByRole("button", { name: action, exact: true }).click();
    await expect(prompt).toBeHidden();
    await expect
      .poll(() =>
        page.evaluate(() =>
          localStorage.getItem("nightfall.currentShowfileName"),
        ),
      )
      .toBe(action === "Cancel" ? source : "sample");
    const dialog = await openShowfileDialog(page);
    const trash = dialog.getByRole("region", { name: "Recently deleted" });
    if (action === "Cancel") {
      await expect(trash).toBeHidden();
      await dialog
        .getByRole("button", { name: "Close open showfile dialog" })
        .click();
      continue;
    }
    const restore = trash.getByRole("button", {
      name: "Restore showfile sample",
    });
    await expect(restore).toBeVisible();
    await page.screenshot({
      path: test.info().outputPath("replaced-show-in-trash.png"),
    });
    await restore.click();
    await page.getByRole("button", { name: "Restore with new name" }).click();
    await expect(trash).toBeHidden();
    for (const name of [source, "sample", "sample (2)"]) {
      await expect(
        dialog.getByRole("button", {
          name: `Show revisions for ${name}`,
          exact: true,
        }),
      ).toBeVisible();
    }
    await page.screenshot({
      path: test.info().outputPath("recovered-show.png"),
    });
  }
});

/** An explicit /f saves without a dialog and still leaves the previous show recoverable. */
test("forced save replaces a quoted name without prompting", async ({
  backendSlot,
  page,
}) => {
  const source = await prepareFreshBackendShowfile(backendSlot.backendPort);
  await page.addInitScript((name) => {
    window.localStorage.setItem("nightfall.currentShowfileName", name);
  }, source);
  await page.goto("/?startup:draftRecovery=false");
  await waitForDockviewApp(page);
  const input = page.getByRole("textbox", {
    name: "Command input",
    exact: true,
  });
  for (const [command, name] of [
    ['save "foo bar"', "foo bar"],
    ["save rehearsal", "rehearsal"],
    ['save "foo bar" /f', "foo bar"],
  ]) {
    await input.fill(command);
    await input.press("Enter");
    await expect
      .poll(() =>
        page.evaluate(() =>
          localStorage.getItem("nightfall.currentShowfileName"),
        ),
      )
      .toBe(name);
    await expect(page.getByRole("dialog", { name: /Replace/ })).toBeHidden();
  }
  const dialog = await openShowfileDialog(page);
  await expect(
    dialog.getByRole("button", { name: "Restore showfile foo bar" }),
  ).toBeVisible();
  await page.screenshot({
    path: test.info().outputPath("forced-save.png"),
  });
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
