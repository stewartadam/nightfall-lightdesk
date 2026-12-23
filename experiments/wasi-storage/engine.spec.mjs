// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createReadStream } from "node:fs";
import { readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import path from "node:path";
import { pipeline } from "node:stream/promises";
import { gunzipSync } from "node:zlib";
import { test as base, expect } from "@playwright/test";

const recovery = process.env.WASI_RECOVERY === "1";
const test =
  process.env.WASI_PERSISTENT === "1"
    ? base.extend({
        /** Give each test a disposable profile so WebKit can open OPFS. */
        context: async ({ playwright, browserName, headless }, use) => {
          const context = await playwright[browserName].launchPersistentContext(
            "",
            { headless },
          );
          try {
            await use(context);
          } finally {
            await context.close();
          }
        },
      })
    : base;

const runtime = process.env.WASI_RUNTIME === "1";
const baseline = process.env.WASI_BASELINE;
const parity = process.env.WASI_PARITY === "1";
const matrix = parity
  ? [
      ["p3-sync", true],
      ["p1-sync", true],
      ["p3", true],
      ["p1", true],
    ]
  : [
      ["p3", false],
      ["p3", true],
      ["p1", true],
      ["p1-sync", true],
    ];
const reverse = process.env.WASI_REVERSE === "1";
if (parity && reverse) matrix.reverse();
const hosts = baseline
  ? ["bindgen", "p1-json", "p1-sync", "p3-sync"]
  : ["p1-sync", "p3-sync"];
const rotation = Number(process.env.WASI_ROTATION ?? 0);
if (!Number.isInteger(rotation) || rotation < 0 || rotation >= hosts.length)
  throw Error("WASI_ROTATION must index a runtime host");
const order = hosts.slice(rotation).concat(hosts.slice(0, rotation));
const cases = [
  ...order.map((host) => [host, "demo"]),
  ...order.toReversed().map((host) => [host, "large"]),
];
if (reverse) cases.reverse();
for (const [host, size] of runtime ? cases : []) {
  /** Compare worker throughput and command completion on freshly seeded shows. */
  base(`runtime ${host} ${size}`, async ({ page, browser }, testInfo) => {
    const stop =
      process.env.WASI_PROFILE === "1" && (await profile(browser, testInfo));
    try {
      await checkEngine(page, browser, testInfo, host, true, size);
    } finally {
      if (stop) await stop();
    }
  });
}
for (const [host, cacheDirectories] of runtime ? [] : matrix) {
  const mode = cacheDirectories ? "cached" : "uncached";
  const title = `${cacheDirectories ? "comparison" : "control"} ${host} cue saves with ${mode} directory handles`;
  /** Compare the same stored show across WASI hosts in fresh workers. */
  base(title, async ({ page, browser }, testInfo) => {
    const stop =
      process.env.WASI_PROFILE === "1" && (await profile(browser, testInfo));
    try {
      await checkEngine(page, browser, testInfo, host, cacheDirectories);
    } finally {
      if (stop) await stop();
    }
  });
}

/** Sample worker stacks in a separate run so profiling does not affect reported times. */
async function profile(browser, testInfo) {
  const session = await browser.newBrowserCDPSession();
  const events = [];
  session.on("Tracing.dataCollected", ({ value }) => {
    for (const event of value) {
      if (
        event.name.startsWith("probe-") ||
        event.name === "Profile" ||
        event.name === "ProfileChunk"
      )
        events.push(event);
    }
  });
  await session.send("Tracing.start", {
    categories: "-*,disabled-by-default-v8.cpu_profiler,blink.user_timing",
    transferMode: "ReportEvents",
    options: "record-continuously",
  });
  /** Save only CPU samples and matching benchmark marks for offline analysis. */
  return async () => {
    const done = new Promise((resolve) =>
      session.once("Tracing.tracingComplete", resolve),
    );
    await session.send("Tracing.end");
    await done;
    await session.detach();
    const file = testInfo.outputPath("worker-profile.json");
    await writeFile(file, JSON.stringify({ traceEvents: events }));
    await testInfo.attach("worker-profile", {
      path: file,
      contentType: "application/json",
    });
    expect(events.some((e) => e.name === "ProfileChunk")).toBeTruthy();
    const end = runtime ? "probe-end/runtime/cue" : "probe-end/verify/export";
    expect(events.some((e) => e.name === end)).toBeTruthy();
  };
}

/** Keep a suspended owner alive until the other tab attempts a real edit. */
async function operation(page, root, phase, options = {}) {
  return page.evaluate(
    (data) =>
      new Promise((resolve, reject) => {
        const worker = new Worker("/engine/worker.js", { type: "module" });
        const steps = [];
        worker.onerror = (e) => reject(Error(e.message));
        worker.onmessage = ({ data: result }) => {
          if (result.message) {
            if (result.message.startsWith('{"phase":'))
              steps.push(JSON.parse(result.message));
            return;
          }
          if (result.boundary && result.boundary !== "during")
            window.owner = worker;
          else worker.terminate();
          resolve({ ...result, steps });
        };
        worker.postMessage(data);
      }),
    {
      root,
      phase,
      host: "p1-sync",
      cacheDirectories: true,
      exclusive: true,
      ...options,
    },
  );
}

/** Read the exact published bytes without going through the guest or its caches. */
async function indexText(page, root) {
  return page.evaluate(async (root) => {
    let dir = await navigator.storage.getDirectory();
    for (const key of [root, "data", "nightfall-demo.nightfall-show"])
      dir = await dir.getDirectoryHandle(key);
    return (await (await dir.getFileHandle("history.json")).getFile()).text();
  }, root);
}

/** Count logical media transfers separately from snapshots, manifests and metadata. */
function media({ reads, writes }) {
  return [reads, writes].map((paths) =>
    Object.entries(paths)
      .filter(([path]) => /\/(assets|timeline-audio)\//.test(path))
      .reduce((sum, [, n]) => sum + n, 0),
  );
}

if (recovery) {
  /** Exercise worker primitives independently so one missing API cannot hide another. */
  test("P1 capabilities", async ({ page, context, browser, browserName }) => {
    const server = await serve("p1-sync");
    const other = await context.newPage();
    try {
      const url = `http://127.0.0.1:${server.address().port}/`;
      await Promise.all([page.goto(url), other.goto(url)]);
      const results = await page.evaluate(
        () =>
          new Promise((resolve, reject) => {
            const worker = new Worker("/capabilities.js");
            window.owner = worker;
            worker.onerror = (e) => reject(Error(e.message));
            worker.onmessage = (e) => resolve(e.data);
          }),
      );
      /** Request the same lock without waiting for a busy owner. */
      const acquire = () =>
        other.evaluate(() =>
          navigator.locks.request(
            "probe",
            { ifAvailable: true },
            (lock) => !!lock,
          ),
        );
      process.stdout.write(
        `${browserName} ${browser.version()} ${JSON.stringify(results)}\n`,
      );
      if (results.lock === "ok") {
        expect(await acquire()).toBe(false);
        await page.evaluate(() => window.owner.terminate());
        await expect.poll(acquire).toBe(true);
        process.stdout.write("Cross-tab lock transfer passed\n");
      }
      expect(results).toEqual({
        root: "ok",
        jspi: "ok",
        writer: "ok",
        readers: "ok",
        move: "ok",
        lock: "ok",
      });
    } finally {
      server.close();
      server.closeAllConnections();
      await other.close();
    }
  });

  /** Check the index under the next owner's lock immediately after each teardown. */
  test("writer recovery under repeated teardown", async ({ page, context }) => {
    const server = await serve("p1-sync");
    const other = await context.newPage();
    const root = `probe-${crypto.randomUUID()}`;
    try {
      const url = `http://127.0.0.1:${server.address().port}/`;
      await Promise.all([page.goto(url), other.goto(url)]);
      let previous = JSON.stringify({ sequence: 0 });
      await page.evaluate(
        async ({ root, previous }) => {
          const dir = await (
            await navigator.storage.getDirectory()
          ).getDirectoryHandle(root, { create: true });
          const writer = await (
            await dir.getFileHandle("history.json", { create: true })
          ).createWritable();
          await writer.write(previous);
          await writer.close();
        },
        { root, previous },
      );
      let promoted = 0;
      for (let sequence = 1; sequence <= 100; sequence++) {
        const candidate = JSON.stringify({
          sequence,
          padding: "x".repeat(sequence % 2 ? 65536 : 8),
        });
        const result = await operation(page, root, "race", { candidate });
        expect(result.error).toBeUndefined();
        expect(result.boundary).toBe("during");
        const current = await other.evaluate(
          (root) =>
            navigator.locks.request(root, async () => {
              const dir = await (
                await navigator.storage.getDirectory()
              ).getDirectoryHandle(root);
              return (
                await (await dir.getFileHandle("history.json")).getFile()
              ).text();
            }),
          root,
        );
        expect([previous, candidate]).toContain(current);
        if (current === candidate) promoted++;
        previous = current;
      }
      process.stdout.write(`Promoted ${promoted}/100 during teardown\n`);
    } finally {
      server.close();
      server.closeAllConnections();
      await other.close();
    }
  });
}

for (const interrupt of recovery ? ["before", "during", "after"] : []) {
  /** Prove exclusion, lock release and recovery on each side of index publication. */
  test(`writer recovery ${interrupt} index move`, async ({
    page,
    context,
  }, info) => {
    const server = await serve("p1-sync");
    const other = await context.newPage();
    const root = `probe-${crypto.randomUUID()}`;
    const records = [];
    /** Retain path counters even if an assertion fails. */
    async function run(tab, phase, options) {
      const result = await operation(tab, root, phase, options);
      records.push(result);
      expect(result.error).toBeUndefined();
      if (!options?.interrupt) expect(result.done).toBe(true);
      return result;
    }
    try {
      const url = `http://127.0.0.1:${server.address().port}/`;
      await Promise.all([page.goto(url), other.goto(url)]);
      await run(page, "convert");
      const old = await indexText(other, root);
      const paused = await run(page, "edit", { interrupt });
      expect(paused.boundary).toBe(interrupt);
      expect(media(paused)).toEqual([0, 0]);
      const previous = JSON.parse(old).saved;
      const staged = JSON.parse(paused.staged);
      expect(staged.saved).toEqual(previous);
      const next = JSON.parse(paused.candidate).saved;
      expect(next.at(-1)).toBe(staged.draft);
      expect(next.slice(0, -1)).toEqual(previous);
      expect(next.at(-1)).not.toBe(previous.at(-1));
      if (interrupt !== "during") {
        const denied = await operation(other, root, "edit");
        expect(denied.error).toContain("writer busy");
        expect(denied.steps).toEqual([]);
        expect(await indexText(other, root)).toBe(
          interrupt === "before" ? paused.staged : paused.candidate,
        );
        if (interrupt === "before")
          await page.evaluate(() => window.owner.terminate());
        else await page.close();
      }
      await expect
        .poll(() =>
          other.evaluate(
            async (root) =>
              !(await navigator.locks.query()).held.some(
                (lock) => lock.name === root,
              ),
            root,
          ),
        )
        .toBe(true);
      const expected = await indexText(other, root);
      expect([paused.staged, paused.candidate]).toContain(expected);
      const promoted = expected === paused.candidate;
      if (interrupt !== "during") expect(promoted).toBe(interrupt === "after");
      process.stdout.write(`${interrupt} move promoted=${promoted}\n`);
      await run(other, "recover", { expectedCue: promoted ? 5 : 1 });
      expect(await indexText(other, root)).toBe(expected);
      if (!promoted) {
        const retry = await run(other, "edit");
        expect(media(retry.steps.find((s) => s.name === "save"))).toEqual([
          0, 0,
        ]);
        await run(other, "recover", { expectedCue: 5 });
      }
    } finally {
      const body = JSON.stringify(records);
      await info.attach("recovery", { body, contentType: "application/json" });
      for (const record of records)
        for (const step of record.steps)
          process.stdout.write(
            `${step.phase} ${step.name} media ${media(step)}\n`,
          );
      server.close();
      server.closeAllConnections();
      await other.close();
    }
  });
}

/** Serve a private origin for each test, shared by its tabs and workers. */
async function serve(host) {
  const out = path.join(import.meta.dirname, "out");
  // Serve all main modules uncompressed. Keep package decompression out of startup.
  const pkg =
    host === "bindgen" && path.resolve(baseline, "nightfall_browser_runtime");
  const wasm = pkg && gunzipSync(await readFile(`${pkg}_bg.wasm.gz`));
  /** Stream WASM directly instead of copying it through the test protocol. */
  const server = createServer(async (request, response) => {
    const { pathname } = new URL(request.url, "http://localhost");
    if (pathname === "/capabilities.js") {
      response.setHeader("Content-Type", "application/javascript");
      return response.end(
        await readFile(path.join(import.meta.dirname, "capabilities.js")),
      );
    }
    if (pathname === "/")
      return response
        .writeHead(200, { "Content-Type": "text/html" })
        .end("<!doctype html>");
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
      if (pkg && pathname === "/engine/bindgen.wasm") return response.end(wasm);
      if (pkg && pathname === "/engine/bindgen.js")
        return await pipeline(createReadStream(`${pkg}.js`), response);
      await pipeline(createReadStream(path.join(out, pathname)), response);
    } catch {
      response.destroy();
    }
  });
  await new Promise((resolve, reject) =>
    server.once("error", reject).listen(0, "127.0.0.1", resolve),
  );
  return server;
}

/** Exercise the revised engine in separate conversion, edit and verification workers. */
async function checkEngine(
  page,
  browser,
  testInfo,
  host,
  cacheDirectories,
  size,
) {
  const server = await serve(host);
  const log = page.locator("#log");
  try {
    const url = new URL(
      `http://127.0.0.1:${server.address().port}/engine.html?host=${host}`,
    );
    const memory = !size && !parity && host !== "p1-sync";
    if (parity) url.searchParams.set("parity", "1");
    if (memory) url.searchParams.set("memory", "1");
    if (cacheDirectories) url.searchParams.set("cache", "1");
    if (size) url.searchParams.set("runtime", size);
    if (size && process.env.WASI_SMALL_TRACK === "1")
      url.searchParams.set("smallTrack", "1");
    await page.goto(url.href);
    await expect(log).toContainText("Done", { timeout: 560000 });
    const lines = (await log.innerText()).split("\n");
    expect(lines).toContain("PASS");
    if (size) {
      const report = JSON.parse(
        lines.find((line) => line.startsWith('{"runtime":')),
      );
      expect(report.host).toBe(host);
      if (host.endsWith("-sync")) {
        const open = JSON.parse(
          lines.find((line) => line.startsWith('{"phase":')),
        );
        const bytes = process.env.WASI_SMALL_TRACK === "1" ? 1 : 16 << 20;
        for (const paths of [open.reads, open.writes]) {
          const track = Object.keys(paths).find((path) =>
            path.endsWith("/lofi.mp3"),
          );
          expect(paths[track]).toBe(bytes);
        }
      }
      expect(report.wasmBytes).toBeGreaterThan(0);
      expect(report.compileMs).toBeGreaterThan(0);
      expect(report.fixtures).toBe(size === "demo" ? 56 : 112);
      expect(report.elements).toBe(size === "demo" ? 2646 : 5292);
      expect(report.pagesEnd).toBeGreaterThan(0);
      for (const stage of ["idle", "cue", "fx", "selection", "programmer"]) {
        expect(report[stage].p95).toBeGreaterThan(0);
        expect(report[stage].samples.length).toBe(
          stage === "selection" || stage === "programmer" ? 40 : 160,
        );
      }
      expect(report.idle.deltas).toBe(0);
      expect(report.cue.deltas).toBeGreaterThan(10);
      expect(report.fx.deltas).toBeGreaterThan(80);
      return;
    }
    const steps = new Map();
    for (const line of lines) {
      if (!line.startsWith('{"phase":')) continue;
      const step = JSON.parse(line);
      steps.set(`${step.phase}/${step.name}`, step);
    }
    expect([...steps.keys()]).toEqual([
      "convert/open",
      "convert/convert",
      ...(memory
        ? ["memory/open", "memory/cue 1.1 to 1.5", "memory/save"]
        : []),
      "edit/open",
      "edit/cue 1.1 to 1.5",
      "edit/save",
      "verify/reload",
      "verify/read saved snapshot",
      "verify/GDTF",
      "verify/export",
      ...(parity
        ? Array.from({ length: 14 }, (_, i) => `verify/repeat ${i}`)
        : []),
    ]);
    for (const backend of memory ? ["memory", "edit"] : ["edit"]) {
      const save = steps.get(`${backend}/save`);
      expect(save.host).toBe(host);
      const published = Object.entries(save.publications).filter(([, events]) =>
        events.includes("rename"),
      );
      // Snapshot, revision, staged index and final index use history's sync barrier.
      expect(
        published.filter(([, events]) => events.includes("sync")),
      ).toHaveLength(4);
      expect(published).toHaveLength(7);
      for (const [file, events] of published) {
        if (!events.includes("sync")) {
          expect(events, file).toEqual(["close", "rename"]);
          continue;
        }
        expect(events, file).toEqual(
          host.startsWith("p3")
            ? ["close", "sync", "rename"]
            : ["sync", "close", "rename"],
        );
      }
      expect(
        save.calls[host.endsWith("-sync") ? "accessHandle" : "createWritable"],
      ).toBeGreaterThan(0);
      expect(
        Object.values(save.writes).reduce((sum, n) => sum + n, 0),
      ).toBeLessThan(3 << 20);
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
