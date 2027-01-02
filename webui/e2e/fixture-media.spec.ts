// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Checks that the visualizer loads the mesh from the active fixture archive
 * and reuses it when the same profile loads again.
 */

import { createHash } from "node:crypto";
import { writeFile } from "node:fs/promises";
import { API_BASE } from "../lib/api-path";
import { boxGlb } from "./archive-fixture";
import { testGdtfArchive } from "./gdtf-archive";
import { installBenchFixture, openBenchVisualizer } from "./gdtf-bench-support";
import { expect, test } from "./playwright-fixtures";

/** Exercise an actual archive mesh through the native renderer on a fresh and a warm load. */
test("fixture media loads a box from the active profile", async ({
  page,
  backendSlot,
}, testInfo) => {
  const requests: string[] = [];
  const responses: string[] = [];
  page.on("response", (response) => {
    if (response.url().includes("/gdtf/"))
      responses.push(`${response.url()} ${response.status()}`);
  });
  page.on("request", (request) => {
    const path = new URL(request.url()).pathname;
    if (path.startsWith(`${API_BASE}/gdtf/`)) requests.push(path);
  });
  await openBenchVisualizer(page, backendSlot.backendPort);
  const fixture = {
    file: "Bench@Box.gdtf",
    make: "Bench",
    model: "Box",
    mode: "Standard",
  };
  const bytes = testGdtfArchive({
    manufacturer: fixture.make,
    model: fixture.model,
    fixtureTypeId: "95d5f118-88e3-4419-a8b2-5c2df451d661",
    resources: {
      "models/gltf/Body.glb": boxGlb([-0.15, -0.15, -0.15], [0.15, 0.15, 0.15]),
    },
  });
  const results = [];
  for (const id of [1, 2]) {
    const count = requests.length;
    const uid = await installBenchFixture(
      page,
      backendSlot.dataDir,
      fixture,
      id,
      bytes,
    );
    await expect
      .poll(
        () =>
          page.evaluate(
            (uid) => (window as any).appStores.fixtureGeometries.get()[uid],
            uid,
          ),
        { timeout: 12000 },
      )
      .toMatchObject({
        media: {
          models: { Body: [{ format: "glb", url: expect.any(String) }] },
        },
      });
    await expect
      .poll(() => responses, { timeout: 12000 })
      .toContainEqual(expect.stringMatching(/ 200$/));
    await page.waitForFunction(
      (uid) =>
        Boolean(
          (window as any).visualizerApi
            .getScene()
            .getObjectByName(`Fixture_${uid}`)
            ?.getObjectByName("Body_mesh"),
        ),
      uid,
    );
    results.push({ requests: requests.length - count });
  }
  const revision = createHash("sha256").update(bytes).digest("hex");
  expect(requests).toEqual([
    `${API_BASE}/gdtf/${revision}/models/gltf/Body.glb`,
  ]);
  expect(results).toEqual([{ requests: 1 }, { requests: 0 }]);
  await writeFile(
    testInfo.outputPath("requests.json"),
    JSON.stringify(results),
  );
  await testInfo.attach("fixture-media-loads", {
    body: JSON.stringify(results),
    contentType: "application/json",
  });
  await page.screenshot({ path: testInfo.outputPath("fixture-model.png") });
});
