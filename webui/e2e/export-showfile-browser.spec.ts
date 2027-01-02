// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { execFileSync } from "node:child_process";
import { symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  libraryShowSync,
  readShowfileJsonSync,
} from "../../scripts/showfile-storage.mjs";
import { API_BASE } from "../lib/api-path";
import { HttpProblemCode } from "../types";
import { prepareFreshBackendShowfile } from "./backend-showfile";
import { expect, test } from "./playwright-fixtures";
import { waitForDockviewApp } from "./showfile-startup";

/** Browser downloads use the real headless backend, preserve unsaved state, and package selected assets. */
test("downloads a live showfile ZIP from the browser footer menu", async ({
  page,
  request,
  backendSlot,
}, testInfo) => {
  const exportName = "Tour-20260906-010203";
  await prepareFreshBackendShowfile(backendSlot.backendPort);
  await page.goto("/?e2e=1");
  await waitForDockviewApp(page);
  const previousId = await page.evaluate(() =>
    localStorage.getItem("nightfall.currentShowfileId"),
  );
  expect(previousId).toBeTruthy();
  const created = await page.evaluate(() =>
    (window as any).appStores.sendAndAwait({
      module: "ShowfileCommand",
      command: {
        type: "NewNamedShowfile",
        data: { name: "browser-export-test", include_sample_data: false },
      },
    }),
  );
  expect(created.outcome.type).toBe("Succeeded");
  await waitForDockviewApp(page);
  // The primary switched shows after a backup read its revision.
  const stale = await request.post(
    `http://127.0.0.1:${backendSlot.backendPort}${API_BASE}/showfiles/current/export`,
    {
      data: {
        name: "Earlier",
        expected_id: previousId,
        policy: "all_references",
      },
    },
  );
  expect(stale.status()).toBe(409);
  expect((await stale.json()).code).toBe("showfile_conflict");
  await page.clock.setFixedTime(
    await page.evaluate(() => new Date(2026, 8, 6, 1, 2, 3).getTime()),
  );
  const source = join(
    libraryShowSync(backendSlot.dataDir, "browser-export-test"),
    "draft",
  );
  const before = readShowfileJsonSync(join(source, "showfile.json"));
  writeFileSync(join(source, "extra.txt"), "showfile reference");
  const result = await page.evaluate(() =>
    (window as any).appStores.sendAndAwait({
      module: "ShowfileSettingsCommand",
      command: { type: "SetBackupRetention", data: 37 },
    }),
  );
  expect(result.outcome.type).toBe("Succeeded");
  const dialog = page.getByRole("dialog", {
    name: "Export Showfile",
    exact: true,
  });
  /** Each successful download closes the dialog, so start a fresh export for each policy. */
  async function openExport() {
    await page.locator("button[title='Menu']").click();
    const menuItems = await page.getByRole("button").allTextContents();
    expect(
      menuItems.findIndex((text) => text.trim() === "Export Showfile"),
    ).toBe(menuItems.findIndex((text) => text.includes("Save Showfile")) + 1);
    await page
      .getByRole("button", { name: "Export Showfile", exact: true })
      .click();
    await dialog.getByLabel("Export name").fill("Tour.nightfall-show");
    await expect(
      dialog.getByText("Download a ZIP", { exact: false }),
    ).toBeVisible();
  }
  for (const [label, policy] of [
    ["Showfile only", "showfile_only"],
    ["Showfile references", "showfile_references"],
    ["All references", "all_references"],
  ]) {
    await openExport();
    await dialog.getByRole("radio", { name: label, exact: true }).check();
    const downloaded = page.waitForEvent("download");
    await dialog.getByRole("button", { name: "Download Showfile" }).click();
    const download = await downloaded;
    expect(download.suggestedFilename()).toBe(
      `${exportName}.nightfall-show.zip`,
    );
    const path = testInfo.outputPath(`${policy}.zip`);
    await download.saveAs(path);
    const loaded = JSON.parse(
      execFileSync(
        "unzip",
        ["-p", path, `${exportName}.nightfall-show/showfile.json`],
        {
          encoding: "utf8",
          maxBuffer: 64 * 1024 * 1024,
        },
      ),
    );
    expect(loaded.settings.showfile.backup_retention).toBe(37);
    expect(loaded.settings.panel_layouts.layouts.length).toBeGreaterThan(0);
    const entries = execFileSync("unzip", ["-Z1", path], {
      encoding: "utf8",
    }).split("\n");
    expect(entries).toContain(`${exportName}.nightfall-show/manifest.json`);
    expect(entries.includes(`${exportName}.nightfall-show/extra.txt`)).toBe(
      policy !== "showfile_only",
    );
    expect(entries).not.toContain("export-warnings.json");
    await expect(dialog).toBeHidden();
    expect(readShowfileJsonSync(join(source, "showfile.json"))).toBe(before);
  }
  await page.screenshot({
    path: testInfo.outputPath("browser-export-complete.png"),
  });
  symlinkSync("missing-file", join(source, "omitted-link"));
  await openExport();
  const warningDownload = page.waitForEvent("download");
  await dialog.getByRole("button", { name: "Download Showfile" }).click();
  const warningZip = testInfo.outputPath("warnings.zip");
  await (await warningDownload).saveAs(warningZip);
  const warnings = JSON.parse(
    execFileSync("unzip", ["-p", warningZip, "export-warnings.json"], {
      encoding: "utf8",
    }),
  );
  expect(warnings).toHaveLength(1);
  expect(warnings[0]).toContain("Symbolic link omitted:");
  await expect(dialog).toBeHidden();
  await expect(page.getByText("Showfile exported with warnings")).toBeVisible();
  await expect(
    page.getByText("1 export warning(s).", { exact: false }),
  ).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath("browser-export-warnings.png"),
  });
  await page.getByRole("button", { name: "Open command palette" }).click();
  await page
    .getByPlaceholder("Type a command or search...")
    .fill("Export Showfile");
  await page.keyboard.press("Enter");
  await expect(dialog).toBeVisible();
  await expect(
    dialog.getByRole("radio", { name: "All references", exact: true }),
  ).toBeChecked();
});

/** HTTP errors leave the browser export dialog usable, and invalid names are rejected by the backend. */
test("browser export reports backend failures and can retry", async ({
  page,
  request,
  backendSlot,
}, testInfo) => {
  await prepareFreshBackendShowfile(backendSlot.backendPort);
  const invalid = await request.post(
    `http://127.0.0.1:${backendSlot.backendPort}${API_BASE}/showfiles/current/export`,
    {
      data: { name: "../outside", policy: "showfile_only" },
    },
  );
  expect(invalid.status()).toBe(400);
  await page.goto("/?e2e=1");
  await waitForDockviewApp(page);
  await page.locator("button[title='Menu']").click();
  await page
    .getByRole("button", { name: "Export Showfile", exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Export Showfile",
    exact: true,
  });
  await page.route(`**${API_BASE}/showfiles/current/export`, (route) =>
    route.fulfill({
      status: 503,
      contentType: "application/problem+json",
      json: {
        status: 503,
        title: "Service Unavailable",
        code: HttpProblemCode.ServiceUnavailable,
        detail: "No showfile is available to export",
      },
    }),
  );
  await dialog.getByRole("button", { name: "Download Showfile" }).click();
  await expect(dialog.getByRole("alert")).toContainText(
    "No showfile is available to export",
  );
  await expect(
    dialog.getByRole("button", { name: "Download Showfile" }),
  ).toBeEnabled();
  await page.setViewportSize({ width: 900, height: 600 });
  await dialog
    .getByRole("button", { name: "Download Showfile" })
    .scrollIntoViewIfNeeded();
  await page.screenshot({
    path: testInfo.outputPath("browser-export-error.png"),
  });
  await page.unroute(`**${API_BASE}/showfiles/current/export`);
  const downloaded = page.waitForEvent("download");
  await dialog.getByRole("button", { name: "Download Showfile" }).click();
  await downloaded;
  await expect(dialog.getByRole("alert")).toHaveCount(0);
  await expect(dialog).toBeHidden();
});
