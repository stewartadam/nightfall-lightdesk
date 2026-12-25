// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import type { Page } from "@playwright/test";
import { build } from "vite";
import { expect, frontendOnlyTest as test } from "./playwright-fixtures";

test.skip(
  process.env.NIGHTFALL_DEMO_WASI !== "1",
  "Requires the WASI target and JSPI",
);
test.setTimeout(240_000);

/** Get Cargo's actual output paths regardless of the target directory layout. */
function compile(args: string[]): string[] {
  const output = execFileSync(
    "cargo",
    [
      ...args,
      "--locked",
      "--target",
      "wasm32-wasip1",
      "-p",
      "nightfall-showfile-history",
      "--features",
      "browser-opfs",
      "--message-format=json-render-diagnostics",
    ],
    { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 },
  );
  return output
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line).executable)
    .filter(Boolean);
}

/** Bundle the real storage host and its dependencies for a worker on the test origin. */
async function prepare(page: Page, binaries: string[]) {
  const result = await build({
    configFile: false,
    logLevel: "error",
    build: {
      write: false,
      minify: false,
      lib: {
        entry: fileURLToPath(
          new URL("fixtures/demo-wasi-worker.ts", import.meta.url),
        ),
        formats: ["es"],
      },
    },
  });
  const bundle = Array.isArray(result) ? result[0] : result;
  if (!("output" in bundle)) throw new Error("Expected a worker build");
  const worker = bundle.output[0].code;
  await page.route("**/storage-test", (route) =>
    route.fulfill({ contentType: "text/html", body: "<!doctype html>" }),
  );
  await page.route("**/history-worker.js", (route) =>
    route.fulfill({ contentType: "application/javascript", body: worker }),
  );
  for (const [i, path] of binaries.entries()) {
    await page.route(`**/history-${i}.wasm`, (route) =>
      route.fulfill({ contentType: "application/wasm", path }),
    );
  }
  await page.goto("/storage-test");
}

/** Every invocation uses a new engine worker and reacquires the writer lock. */
async function run(page: Page, root: string, index: number, args: string[]) {
  const result = await page.evaluate(
    ({ root, index, args }) =>
      new Promise<{ ok: boolean; output: string }>((resolve, reject) => {
        const worker = new Worker("/history-worker.js", { type: "module" });
        worker.onerror = (event) => reject(new Error(event.message));
        worker.onmessage = (event) => {
          worker.terminate();
          resolve(event.data);
        };
        worker.postMessage({
          root,
          url: `/history-${index}.wasm`,
          args,
        });
      }),
    { root, index, args },
  );
  expect(result.ok, result.output).toBe(true);
  if (["interrupt", "dispatch", "unacknowledged"].includes(args[0])) {
    // Worker termination is asynchronous. Wait for actual lock release before takeover.
    await page.evaluate(
      (name) => navigator.locks.request(`nightfall-demo:${name}`, () => {}),
      root,
    );
  }
  return result.output;
}

/** Run the same Rust history assertions against actual OPFS instead of an in-memory tree. */
test("WASI history tests run on OPFS", async ({ page }) => {
  const binaries = compile(["test", "--no-run", "--lib", "--test", "history"]);
  expect(binaries).toHaveLength(2);
  await prepare(page, binaries);
  for (const index of binaries.keys()) {
    const output = await run(page, crypto.randomUUID(), index, [
      "--test-threads=1",
      "--nocapture",
    ]);
    expect(output).toContain("test result: ok");
  }
});

/** A save racing termination can have either outcome, but cannot supersede the next edit. */
test("WASI reopens after termination at manifest dispatch", async ({
  page,
}, testInfo) => {
  const binaries = compile(["build", "--example", "browser_session"]);
  expect(binaries).toHaveLength(1);
  await prepare(page, binaries);
  const root = crypto.randomUUID();
  await run(page, root, 0, ["seed"]);
  expect(await run(page, root, 0, ["dispatch"])).toBe("dispatch");
  const observed = await run(page, root, 0, ["edited", "dispatch"]);
  expect(observed.trim()).toMatch(/^(seed|dispatch)$/);
  testInfo.annotations.push({ type: "reopened", description: observed.trim() });
  await run(page, root, 0, ["verify"]);
});

/** Lose a worker or fail a manifest move, then recover from another worker and save. */
test("WASI reopens the last published save after quota failure or worker loss", async ({
  page,
}) => {
  const binaries = compile(["build", "--example", "browser_session"]);
  expect(binaries).toHaveLength(1);
  await prepare(page, binaries);
  for (const fault of ["quota", "interrupt", "unacknowledged"]) {
    const root = crypto.randomUUID();
    await run(page, root, 0, ["seed"]);
    expect(await run(page, root, 0, [fault])).toContain(fault);
    await run(page, root, 0, ["edited", fault]);
    await run(page, root, 0, ["verify"]);
  }
});
