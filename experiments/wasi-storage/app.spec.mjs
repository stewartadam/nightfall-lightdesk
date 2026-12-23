// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { readFileSync } from "node:fs";
import {
  expect,
  frontendOnlyTest as test,
} from "../../webui/e2e/playwright-fixtures.ts";
import { runtimeFixture } from "./responsiveness.js";

const base = "/demo/app/probe/";
const show = "nightfall-demo.nightfall-show";
const fixture = runtimeFixture(
  readFileSync(`webui/public/${show}/showfile.json.gz`),
  "demo",
);
const hosts = ["bindgen", "p1-json", "p1-sync"];

/** Seed a standalone show before navigation so first-visit provisioning is excluded. */
async function seed(page) {
  await page.goto(`${base}bootstrap-appearance.js`);
  await page.evaluate(
    async ({ show, compressed }) => {
      const root = await navigator.storage.getDirectory();
      const data = await root.getDirectoryHandle("data", { create: true });
      const folder = await data.getDirectoryHandle(show, { create: true });
      /** Write the immutable demo inputs before the worker takes ownership. */
      async function write(dir, name, bytes) {
        const file = await dir.getFileHandle(name, { create: true });
        const writer = await file.createWritable();
        await writer.write(bytes);
        await writer.close();
      }
      // Fetch can transparently decompress responses served with Content-Encoding.
      await write(
        folder,
        "showfile.json.gz",
        Uint8Array.fromBase64(compressed),
      );
      const audio = await folder.getDirectoryHandle("timeline-audio", {
        create: true,
      });
      for (const [id, name, size] of [
        ["098145c1934b4ed6b20078df6c6da180", "lofi.mp3", 16 << 20],
        ["87db6c536c244243894b725cef5e6301", "rap.mp3", 1],
      ]) {
        const track = await audio.getDirectoryHandle(id, { create: true });
        await write(track, name, new Uint8Array(size).fill(37));
      }
    },
    { show, compressed: fixture.bytes.toString("base64") },
  );
}

/** Measure actual worker responses with the standard page delivery and renderer running. */
async function exercise({ selections, assertion }) {
  const stores = window.appStores;
  const ref = { type: "Single", data: 1 };
  const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  /** Time the normal command round trip, rejecting failed edits. */
  async function send(type, data = ref) {
    const start = performance.now();
    const result = await stores.sendAndAwait({
      module: data === ref ? "ClipCommand" : "ProgrammerCommand",
      command: { type, data },
    });
    if (result.outcome.type !== "Succeeded")
      throw Error(JSON.stringify(result));
    return performance.now() - start;
  }
  /** Capture unsmoothed submission windows and page callback intervals during fades. */
  async function phase(edit) {
    const raf = [];
    const windows = [];
    const go = [];
    const select = [];
    const red = [];
    const start = performance.now();
    let previous = start;
    let handle;
    /** Observe main thread responsiveness separately from the renderer. */
    function frame() {
      const now = performance.now();
      raf.push(now - previous);
      previous = now;
      handle = requestAnimationFrame(frame);
    }
    handle = requestAnimationFrame(frame);
    let updates = 0;
    const unsubscribe = stores.parameterUpdateTimestamp.listen(() => updates++);
    const off = stores.visualizerStats.listen((stats) => {
      if (stats?.framePacing)
        windows.push([
          performance.now(),
          stats.framePacing.frames,
          stats.framePacing.over25Ms,
        ]);
    });
    try {
      for (let i = 0; i < 12; i++) {
        const next = performance.now() + 1000;
        go.push(await send("GoClip"));
        if (edit) {
          select.push(
            await send("SetProgrammerSpatialSelection", selections[i % 2]),
          );
          red.push(
            await send("AddProgrammerInstructionWithActiveSelection", {
              ...assertion,
              values: {
                Red: {
                  type: "Inline",
                  data: {
                    type: "AbsolutePercent",
                    data: { value: (i + 1) / 13 },
                  },
                },
              },
            }),
          );
        }
        await wait(Math.max(0, next - performance.now()));
      }
    } finally {
      off();
      unsubscribe();
      cancelAnimationFrame(handle);
    }
    return {
      from: performance.timeOrigin + start,
      to: performance.timeOrigin + performance.now(),
      raf,
      windows,
      go,
      select,
      red,
      updates,
    };
  }
  await send("StartClip");
  try {
    for (let i = 0; i < 6; i++) {
      await wait(1000);
      await send("GoClip");
    }
    return [await phase(false), await phase(true)];
  } finally {
    await send("StopClip");
  }
}

for (let rotation = 0; rotation < hosts.length; rotation++) {
  for (const host of hosts.slice(rotation).concat(hosts.slice(0, rotation))) {
    /** Compare one fresh demo session with the same visualizer and deterministic edits. */
    test(`rotation ${rotation} ${host}`, async ({ page }, info) => {
      page.on("pageerror", (error) => process.stderr.write(`${error}\n`));
      page.on("console", (message) => {
        if (message.type() === "error")
          process.stderr.write(`${message.text().slice(0, 400)}\n`);
      });
      await page.addInitScript((host) => {
        window.Worker = class extends Worker {
          /** Select the experiment engine without changing the visualizer worker. */
          constructor(url, options) {
            super(
              url,
              String(url).includes("engine-runtime")
                ? { ...options, name: host }
                : options,
            );
          }
        };
      }, host);
      if (host === "p1-sync") await seed(page);
      await page.goto(
        base +
          "index.html?e2e=1&startup:draftRecovery=false&visualizer:offscreenCanvas=true&visualizer:framePacing=true&visualizer:beamQuality=low",
      );
      await page.waitForFunction(
        () => {
          const stores = window.appStores;
          return (
            stores?.dockApi.get() &&
            Object.keys(stores.fixtures.get()).length === 56 &&
            Object.keys(stores.clips.get()).length > 0
          );
        },
        null,
        { timeout: 150000 },
      );
      const synced = await page.evaluate(() => performance.now());
      await page.waitForTimeout(3000);
      await page.evaluate(() => {
        const api = window.appStores.dockApi.get();
        const panel =
          api.getPanel("panel-Visualizer") ??
          api.addPanel({
            id: "panel-Visualizer",
            component: "Visualizer",
            title: "3D Visualizer",
            params: {},
          });
        panel.api.setActive();
        panel.focus();
      });
      const canvas = page.locator(
        'canvas[aria-label="3D visualizer viewport"]',
      );
      await expect(canvas).toBeVisible({ timeout: 60000 });
      await page.waitForFunction(
        () => window.appStores.visualizerStats.get()?.framePacing?.frames > 0,
        null,
        { timeout: 100000 },
      );
      const ready = await page.evaluate(() => performance.now());
      const worker = page
        .workers()
        .find((w) => w.url().includes("engine-runtime"));
      const phases = await page.evaluate(exercise, {
        selections: fixture.selections,
        assertion: fixture.assertion,
      });
      const engine = await worker.evaluate(() => ({
        host: self.probe.host,
        init: self.probe.init,
        pages: self.probe.memory.buffer.byteLength / 65536,
        ticks: self.probe.ticks,
      }));
      expect(engine.host).toBe(host);
      const stats = await page.evaluate(() =>
        window.appStores.visualizerStats.get(),
      );
      const size = await canvas.boundingBox();
      for (const phase of phases) {
        phase.ticks = engine.ticks.filter(
          ([t]) => t >= phase.from && t < phase.to,
        );
        expect(phase.ticks.length).toBeGreaterThan(12);
        expect(phase.windows.length).toBeGreaterThan(1);
        expect(phase.updates).toBeGreaterThan(0);
      }
      delete engine.ticks;
      const body = JSON.stringify({
        rotation,
        ...engine,
        synced,
        ready,
        size,
        mode: stats.renderMode,
        phases,
      });
      await info.attach("app-samples", {
        body,
        contentType: "application/json",
      });
      process.stdout.write(`${body}\n`);
      if (rotation === 0)
        await page.screenshot({ path: info.outputPath("visualizer.png") });
    });
  }
}
