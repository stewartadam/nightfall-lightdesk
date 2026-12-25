// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { readFile } from "node:fs/promises";
import { stripTypeScriptTypes } from "node:module";
import type { Page } from "@playwright/test";
import { expect, frontendOnlyTest as test } from "./playwright-fixtures";

/** Serve the actual storage module on a blank origin without starting the full demo. */
async function prepare(page: Page) {
  const module = await readFile(
    new URL("../lib/demo-opfs.ts", import.meta.url),
    "utf8",
  );
  const worker = await readFile(
    new URL("fixtures/demo-opfs-worker.ts", import.meta.url),
    "utf8",
  );
  await page.route("**/demo-opfs-test", (route) =>
    route.fulfill({ contentType: "text/html", body: "<!doctype html>" }),
  );
  await page.route("**/demo-opfs-worker.js", (route) =>
    route.fulfill({
      contentType: "application/javascript",
      body: stripTypeScriptTypes(worker),
    }),
  );
  await page.route("**/lib/demo-opfs", (route) =>
    route.fulfill({
      contentType: "application/javascript",
      body: stripTypeScriptTypes(module),
    }),
  );
  await page.goto("/demo-opfs-test");
}

/** Hold the owning worker until its tab closes. All other workers exit after responding. */
async function run(page: Page, root: string, action: string) {
  return page.evaluate(
    ({ root, action }) =>
      new Promise((resolve, reject) => {
        const worker = new Worker("/e2e/fixtures/demo-opfs-worker.js", {
          type: "module",
        });
        worker.onerror = (event) => reject(Error(event.message));
        worker.onmessage = (event) => {
          if (action !== "hold" && action !== "stage") worker.terminate();
          resolve(event.data);
        };
        worker.postMessage({ root, action });
      }),
    { root, action },
  );
}

/** A second tab cannot write until the owning worker and its handle have gone away. */
test("demo OPFS transfers ownership and shares overlapping readers", async ({
  page,
  context,
}) => {
  const second = await context.newPage();
  const root = crypto.randomUUID();
  await Promise.all([prepare(page), prepare(second)]);
  expect(await run(page, root, "hold")).toBe("ready");
  expect(await run(second, root, "read")).toMatch(/in use in another tab/);
  await page.close();
  await expect
    .poll(() => run(second, root, "read"))
    .toEqual({
      first: [10, 20],
      second: [30, 40],
      remaining: [30, 40],
      busy: true,
      readonly: true,
    });
  expect(await run(second, root, "replace")).toBe("saved");
  expect(await run(second, root, "verify")).toEqual([5, 6]);
});

/** A tab closing between the two cross-folder moves leaves the manifest unpublished. */
test("demo OPFS publishes the manifest last across writer takeover", async ({
  page,
  context,
}) => {
  const second = await context.newPage();
  const root = crypto.randomUUID();
  await Promise.all([prepare(page), prepare(second)]);
  expect(await run(page, root, "stage")).toBe("staged");
  await page.close();
  await expect
    .poll(() => run(second, root, "publish"))
    .toEqual(["showfile.json.gz", "manifest.json"]);
});
