// SPDX-License-Identifier: MPL-2.0

import { createReadStream } from "node:fs";
import { createServer } from "node:http";
import path from "node:path";
import { pipeline } from "node:stream/promises";
import { expect, test } from "@playwright/test";

/** Exercise the revised engine in separate conversion, edit and verification workers. */
test("a cue edit reuses the saved track across engine restarts", async ({
  page,
}, testInfo) => {
  const out = path.join(import.meta.dirname, "out");
  /** Stream the large debug WASM directly instead of copying it through the test protocol. */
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
    await page.goto(`http://127.0.0.1:${server.address().port}/engine.html`);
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
      "edit/open",
      "edit/cue 1.1 to 1.5",
      "edit/save",
      "verify/reload",
      "verify/read saved snapshot",
      "verify/GDTF",
      "verify/export",
    ]);
    const save = steps.get("edit/save");
    expect(Object.keys(save.writes).length).toBeGreaterThan(0);
  } finally {
    server.close();
    server.closeAllConnections();
    if (!page.isClosed()) {
      const body = await log.innerText({ timeout: 2000 }).catch(() => "");
      await testInfo.attach("engine-io", { body, contentType: "text/plain" });
      process.stdout.write(`${body}\n`);
    }
  }
});
