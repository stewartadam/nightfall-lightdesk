// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import path from "node:path";
import { expect, test } from "@playwright/test";

/** Require every published file to finish closing and syncing before rename. */
test("OPFS history", async ({ page }) => {
  await page.route("http://localhost/**", (route) =>
    route.fulfill({
      path: path.resolve(
        import.meta.dirname,
        route.request().url().endsWith("worker.js") ? "worker.js" : "page.html",
      ),
    }),
  );
  await page.goto("http://localhost/page.html");
  await expect(page.locator("pre")).toContainText("Done", { timeout: 50000 });
  const result = await page.locator("pre").innerText();
  console.log(result);
  const rows = result
    .split("\n")
    .slice(0, -1)
    .map((x) => JSON.parse(x));
  for (const row of rows) expect(row.error).toBeUndefined();
  expect(rows).toHaveLength(3);
  for (const row of rows.slice(0, 2)) {
    const files = Object.entries(row.publications);
    expect(files.length).toBeGreaterThan(0);
    for (const [file, events] of files) {
      expect(events, file).toEqual(["close", "sync", "rename"]);
    }
  }
  expect(rows[2].publications).toEqual({});
  expect(rows[2].written).toBe(0);
  expect(rows[0].written).toBeGreaterThanOrEqual(16777216);
  expect(rows[1].written).toBeGreaterThan(0);
  expect(rows[1].written).toBeLessThan(100000);
  expect(rows[1].read).toBeLessThan(100000);
  expect(rows[2].read).toBeGreaterThanOrEqual(16777216);
});
