// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createReadStream } from "node:fs";
import { createServer } from "node:http";
import path from "node:path";
import { pipeline } from "node:stream/promises";
import { expect, test } from "@playwright/test";

for (const cacheDirectories of [false, true]) {
  const mode = cacheDirectories ? "cached" : "uncached";
  /** Compare both host configurations using the same generated engine and fresh workers. */
  test(`cue saves with ${mode} directory handles`, async ({
    page,
    browser,
  }, testInfo) => {
    await checkEngine(page, browser, testInfo, cacheDirectories);
  });
}

/** Exercise the revised engine in separate conversion, edit and verification workers. */
async function checkEngine(page, browser, testInfo, cacheDirectories) {
  const out = path.join(import.meta.dirname, "out");
  /** Stream WASM directly instead of copying it through the test protocol. */
  const server = createServer(async (request, response) => {
    const { pathname } = new URL(request.url, "http://localhost");
    if (
      !/^\/(engine\.html|engine\/[\w.-]+\.(wasm|js|json|gz|gdtf))$/.test(
        pathname,
      )
    )
      return response.writeHead(404).end();
    const types = {
      ".html": "text/html",
      ".js": "text/javascript",
      ".wasm": "application/wasm",
    };
    response.setHeader(
      "Content-Type",
      types[path.extname(pathname)] ?? "application/octet-stream",
    );
    try {
      await pipeline(createReadStream(path.join(out, pathname)), response);
    } catch {
      response.destroy();
    }
  });
  await new Promise((resolve, reject) =>
    server.once("error", reject).listen(0, "127.0.0.1", resolve),
  );
  const log = page.locator("#log");
  try {
    const url = new URL(
      `http://127.0.0.1:${server.address().port}/engine.html?memory`,
    );
    if (cacheDirectories) url.searchParams.set("cache", "1");
    await page.goto(url.href);
    await expect(log).toContainText("Done", { timeout: 560000 });
    const lines = (await log.innerText()).split("\n");
    expect(lines).toContain("PASS");
    const steps = new Map();
    for (const line of lines) {
      if (!line.startsWith('{"phase":')) continue;
      const step = JSON.parse(line);
      steps.set(`${step.phase}/${step.name}`, step);
    }
    expect([...steps.keys()]).toEqual([
      "convert/open",
      "convert/convert",
      "memory/open",
      "memory/cue 1.1 to 1.5",
      "memory/save",
      "edit/open",
      "edit/cue 1.1 to 1.5",
      "edit/save",
      "verify/reload",
      "verify/read saved snapshot",
      "verify/GDTF",
      "verify/export",
    ]);
    for (const backend of ["memory", "edit"]) {
      const save = steps.get(`${backend}/save`);
      expect(save.calls.write).toBeGreaterThan(0);
      expect(save.calls.read).toBeGreaterThan(0);
      expect(save.calls.jspiPromise).toBeGreaterThan(0);
      expect(save.cacheDirectories).toBe(cacheDirectories);
      expect((save.calls.directoryHit ?? 0) > 0).toBe(cacheDirectories);
      const stages = save.stages.map(([name]) => name);
      expect(stages.filter((name) => name === "encode snapshot")).toHaveLength(
        1,
      );
      expect(stages).not.toContain("serialize");
      expect(save.stages[0][0]).toBe("dispatch");
      expect(stages).toEqual(
        expect.arrayContaining([
          "hash",
          "draft",
          "stage revision",
          "publish",
          "discovery",
          "reuse hash",
        ]),
      );
    }
  } finally {
    server.close();
    server.closeAllConnections();
    if (!page.isClosed()) {
      const output = await log.innerText({ timeout: 2000 }).catch(() => "");
      const body = `Chromium ${browser.version()}\n${output}`;
      await testInfo.attach("engine-io", { body, contentType: "text/plain" });
      process.stdout.write(`${body}\n`);
    }
  }
}
