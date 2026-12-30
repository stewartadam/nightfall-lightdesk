// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { prepareFreshBackendShowfile } from "./backend-showfile";
import { GPU_TAG } from "./gpu-gate";
import { expect, test } from "./playwright-fixtures";
import { waitForDockviewApp } from "./showfile-startup";
import { readLaserLibrary, verifyFourProjectors } from "./virtual-laser";

/** Mutate the saved pattern in memory before reloading so stale client state cannot satisfy the assertions. */
test(
  "four virtual projectors restore their layer identities and cue after disk reload",
  { tag: GPU_TAG },
  async ({ page, backendSlot }, testInfo) => {
    test.setTimeout(420000);
    await prepareFreshBackendShowfile(backendSlot.backendPort);
    await page.setViewportSize({ width: 1400, height: 900 });
    await page.addInitScript(() =>
      localStorage.setItem("nightfall-patch-panel:active-tab", "fixtures"),
    );
    await page.goto("/?startup:draftRecovery=false&e2e=1");
    await waitForDockviewApp(page);
    await verifyFourProjectors(page, testInfo, async (library) => {
      const name = "laser-roundtrip";
      const pattern = library.patterns.find((p) => p.name === "Pinpoints")!;
      const results = await page.evaluate(
        async ({ name, pattern }) => {
          const stores = (window as any).appStores;
          const save = await stores.sendAndAwait({
            module: "ShowfileCommand",
            command: { type: "SaveNamedShowfile", data: name },
          });
          const edit = await stores.sendAndAwait({
            module: "LaserLibraryCommand",
            command: { type: "SavePattern", data: { ...pattern, scale: 35 } },
          });
          return [save.outcome.type, edit.outcome.type];
        },
        { name, pattern },
      );
      expect(results).toEqual(["Succeeded", "Succeeded"]);
      await expect
        .poll(
          async () =>
            (await readLaserLibrary(page)).patterns.find(
              (p) => p.id === pattern.id,
            )?.scale,
        )
        .toBe(35);
      await page.evaluate(
        (name) =>
          (window as any).appStores.send({
            module: "ShowfileCommand",
            command: { type: "LoadNamedShowfile", data: name },
          }),
        name,
      );
      await expect
        .poll(
          async () =>
            (await readLaserLibrary(page))?.patterns.find(
              (p) => p.id === pattern.id,
            )?.scale,
          { timeout: 45000 },
        )
        .toBe(4);
      await waitForDockviewApp(page);
    });
  },
);
