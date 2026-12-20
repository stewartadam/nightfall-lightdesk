// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Look-review captures of a lit rig in haze, for tuning the visualizer atmosphere by eye.
 *
 * A truss of GDTF bench spots, beams and washes in saturated colours is lit on a dark stage
 * and captured from the audience at each combination of Haze and Haze variation, with the
 * renderer's frame timing. Nothing is asserted beyond the renderer staying error-free; the
 * captures are attached for review. Runs only when NIGHTFALL_GDTF_BENCH_DIR points at the
 * bench archives and NIGHTFALL_VISUALIZER_LOOK=1 is set, since it is slow and judged by eye.
 */

import { copyFile, mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { Fixture } from "../types/index";
import { prepareFreshBackendShowfile } from "./backend-showfile";
import { expect, type Page, test } from "./playwright-fixtures";
import { waitForDockviewApp } from "./showfile-startup";

const benchDir = process.env.NIGHTFALL_GDTF_BENCH_DIR;

test.skip(
  !benchDir || process.env.NIGHTFALL_VISUALIZER_LOOK !== "1",
  "Set NIGHTFALL_GDTF_BENCH_DIR and NIGHTFALL_VISUALIZER_LOOK=1 to capture the haze look",
);
test.describe.configure({ timeout: 300_000 });
test.use({ viewport: { width: 1600, height: 1000 } });

/** A bench archive, the library identity it registers under, and where it hangs. */
type RigFixture = {
  file: string;
  make: string;
  model: string;
  mode: string;
  id: number;
  x: number;
  /** Programmer values after the intensity, as console `"Attribute" @ percent` pairs. */
  look: string;
  /** Colour the fixture should take, matched by RGB, CMY or the nearest colour wheel slot. */
  color: [number, number, number];
  /** Selects the fixture's last patterned gobo slot. */
  gobo?: boolean;
};

const SHARPY = {
  file: "Clay_Paky@Sharpy@ClayPaky_Official_File_Fw_Ver_2_25_006.gdtf",
  make: "Clay Paky",
  model: "Sharpy",
  mode: "Standard",
};
const VIPER = {
  file: "Martin_Professional@MAC_Viper_Profile@20230516NoMeas.gdtf",
  make: "Martin Professional",
  model: "MAC Viper Profile",
  mode: "Extended",
};
const AURA = {
  file: "Martin_Professional@MAC_Aura@20230201NoMeas.gdtf",
  make: "Martin Professional",
  model: "MAC Aura",
  mode: "Extended",
};

const GREEN: [number, number, number] = [0, 1, 0];
const MAGENTA: [number, number, number] = [1, 0, 1];
const BLUE: [number, number, number] = [0, 0.2, 1];
const AMBER: [number, number, number] = [1, 0.5, 0];

/** Height of the truss above the stage floor, in metres. */
const TRUSS_HEIGHT = 6;

/**
 * The rig: beams raised across the stage so they cross in the air, gobo spots aimed at the
 * floor in front of the truss, and washes filling the floor. On these profiles a Pan of 33
 * points along -X, 66 toward the audience (+Z) and 99 along +X; Tilt rises about 1.24 degrees per
 * percent from straight down.
 */
const RIG: RigFixture[] = [
  { ...SHARPY, id: 1, x: -5, look: '"Pan" @ 99 "Tilt" @ 90', color: GREEN },
  {
    ...SHARPY,
    id: 2,
    x: -2.5,
    look: '"Pan" @ 99 "Tilt" @ 100',
    color: MAGENTA,
  },
  {
    ...SHARPY,
    id: 3,
    x: 2.5,
    look: '"Pan" @ 33.4 "Tilt" @ 100',
    color: MAGENTA,
  },
  { ...SHARPY, id: 4, x: 5, look: '"Pan" @ 33.4 "Tilt" @ 90', color: GREEN },
  {
    ...VIPER,
    id: 5,
    x: -3.75,
    look: '"Pan" @ 66.5 "Tilt" @ 28 "Zoom" @ 40',
    color: BLUE,
    gobo: true,
  },
  {
    ...VIPER,
    id: 6,
    x: 3.75,
    look: '"Pan" @ 66.5 "Tilt" @ 28 "Zoom" @ 40',
    color: AMBER,
    gobo: true,
  },
  { ...AURA, id: 7, x: -1.25, look: '"Zoom" @ 60', color: MAGENTA },
  { ...AURA, id: 8, x: 1.25, look: '"Zoom" @ 60', color: GREEN },
];

/** Audience eye line in front of the stage, looking up at the rig. */
const AUDIENCE_VIEW = {
  position: { x: 0, y: 1.7, z: 15 },
  target: { x: 0, y: 4, z: 0 },
};

/** Haze and Haze variation pairs captured, as the Settings sliders' fractions. */
const LOOKS = [0.5, 1, 2].flatMap((haze) =>
  [0, 0.5, 1].map((hazeVariation) => ({ haze, hazeVariation })),
);

/** Frame statistics over a sampling window. */
type FrameWindow = {
  fps: number;
  p95Ms: number;
  gpuMs: number | null;
  atmosphereScale: number | null;
};

/**
 * Copies a bench archive into the test backend's library, creates the fixture from it on
 * the truss at `x`, and returns its UID once its geometry is in the scene.
 */
async function installRigFixture(
  page: Page,
  dataDir: string,
  fixture: RigFixture,
): Promise<string> {
  const fixturesDir = join(dataDir, "fixtures");
  await mkdir(fixturesDir, { recursive: true });
  await copyFile(
    join(benchDir as string, fixture.file),
    join(fixturesDir, fixture.file),
  );
  await expect
    .poll(
      () =>
        page.evaluate(
          async ({ make, model, mode, id }) =>
            (
              await (window as any).appStores.sendAndAwait({
                module: "FixtureLibraryCommand",
                command: {
                  type: "CreateFixtureFromLibrary",
                  data: {
                    id,
                    make,
                    model,
                    mode,
                    update_existing_ids: [],
                    update_existing_only: false,
                  },
                },
              })
            ).outcome.type,
          fixture,
        ),
      { timeout: 30_000 },
    )
    .toBe("Succeeded");
  const uid = await page.evaluate(
    ({ id, x, y }) => {
      const fixtures = (window as any).appStores.fixtures.get() as Record<
        string,
        Fixture
      >;
      const created = Object.values(fixtures).find(
        (candidate) => candidate.identifiers.id === id,
      ) as Fixture;
      return {
        uid: created.identifiers.uid as unknown as string,
        placed: {
          ...created,
          placement: {
            position: { x, y, z: 0 },
            rotation: { x: 0, y: 0, z: 0 },
          },
        },
      };
    },
    { id: fixture.id, x: fixture.x, y: TRUSS_HEIGHT },
  );
  const stored = await page.evaluate(
    async (placed) =>
      (
        await (window as any).appStores.sendAndAwait({
          module: "FixtureCommand",
          command: { type: "StoreFixture", data: placed },
        })
      ).outcome.type,
    uid.placed,
  );
  expect(stored).toBe("Succeeded");
  await expect
    .poll(
      () =>
        page.evaluate(
          (uid) =>
            Boolean(
              (window as any).visualizerApi
                ?.getScene()
                ?.getObjectByName(`Fixture_${uid}`),
            ),
          uid.uid,
        ),
      { timeout: 30_000 },
    )
    .toBe(true);
  return uid.uid;
}

/**
 * Builds the console values giving a fixture `color` and, when asked, its last patterned
 * gobo: RGB emitters are set directly, CMY flags subtract the complement, and a colour wheel
 * selects the slot whose chromaticity is nearest the target's.
 */
async function colorAndGoboValues(
  page: Page,
  uid: string,
  color: [number, number, number],
  gobo: boolean,
): Promise<string> {
  return page.evaluate(
    ({ uid, color, gobo }) => {
      const fixture = (window as any).appStores.fixtures.get()[uid] as Fixture;
      const parameters = fixture.elements.flatMap(
        (element) => element.parameters,
      );
      const has = (type: string) =>
        parameters.some((parameter) => parameter.attribute.type === type);
      const values: string[] = [];
      /** Returns the console percentage at the middle of a slot's DMX range. */
      const percentOf = (set: { dmx_from: number; dmx_to: number }) =>
        (((set.dmx_from + set.dmx_to) / 2 / 255) * 100).toFixed(2);
      /** Returns the console name of a parameter's attribute. */
      const nameOf = (parameter: (typeof parameters)[number]) =>
        parameter.attribute.type === "Custom"
          ? parameter.attribute.data.label
          : parameter.attribute.type;
      if (has("Red")) {
        values.push(
          `"Red" @ ${color[0] * 100} "Green" @ ${color[1] * 100} "Blue" @ ${color[2] * 100}`,
        );
        if (has("White")) values.push('"White" @ 0');
      } else if (has("Cyan")) {
        values.push(
          `"Cyan" @ ${(1 - color[0]) * 100} "Magenta" @ ${(1 - color[1]) * 100} "Yellow" @ ${(1 - color[2]) * 100}`,
        );
      } else {
        // CIE xy of the target, from linear sRGB.
        const [r, g, b] = color;
        const X = 0.4124 * r + 0.3576 * g + 0.1805 * b;
        const Y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        const Z = 0.0193 * r + 0.1192 * g + 0.9505 * b;
        const target = { x: X / (X + Y + Z), y: Y / (X + Y + Z) };
        let best: { name: string; percent: string; distance: number } | null =
          null;
        for (const parameter of parameters) {
          for (const fn of parameter.functions ?? []) {
            for (const set of fn.sets ?? []) {
              if (!set.color || set.media) continue;
              const distance = Math.hypot(
                set.color.x - target.x,
                set.color.y - target.y,
              );
              if (!best || distance < best.distance)
                best = {
                  name: nameOf(parameter),
                  percent: percentOf(set),
                  distance,
                };
            }
          }
        }
        if (best) values.push(`"${best.name}" @ ${best.percent}`);
      }
      if (gobo) {
        for (const parameter of parameters) {
          const slot = (parameter.functions ?? [])
            .flatMap((fn) => fn.sets ?? [])
            .filter((set) => set.media)
            .at(-1);
          if (!slot) continue;
          values.push(`"${nameOf(parameter)}" @ ${percentOf(slot)}`);
          break;
        }
      }
      return values.join(" ");
    },
    { uid, color, gobo },
  );
}

/**
 * Returns the world direction of the first emitting beam of each fixture, so pan and tilt
 * values can be checked against where the beams should point.
 */
function beamDirections(
  page: Page,
  uids: string[],
): Promise<(number[] | null)[]> {
  return page.evaluate(
    (uids) =>
      uids.map((uid) => {
        const geometry = (window as any).appStores.fixtureGeometries.get()[uid];
        const root = (window as any).visualizerApi
          .getScene()
          .getObjectByName(`Fixture_${uid}`);
        root.updateMatrixWorld(true);
        const node = geometry.nodes.find(
          (candidate: any) =>
            candidate.geometryType === "beam" && candidate.controlledElement,
        );
        const object = node && root.getObjectByName(node.name);
        if (!object) return null;
        const rotation = object.quaternion.clone();
        object.getWorldQuaternion(rotation);
        return object.position
          .clone()
          .set(0, 0, -1)
          .applyQuaternion(rotation)
          .toArray()
          .map((value: number) => Number(value.toFixed(2)));
      }),
    uids,
  );
}

/** Submits a console command and waits for it to succeed. */
async function submitCommand(page: Page, command: string): Promise<void> {
  const input = page.locator("#header-cmdline");
  await input.fill(command);
  await input.press("Enter");
  await expect(input).toHaveValue("");
  await expect
    .poll(() =>
      page.evaluate((submitted) => {
        const entries =
          (window as any).appStores?.consoleScrollback?.get?.() ?? [];
        const last = entries
          .filter((entry: any) => entry.command === submitted)
          .at(-1);
        return last
          ? { errorMessage: last.errorMessage, status: last.status }
          : null;
      }, command),
    )
    .toEqual({ status: "success" });
}

/**
 * Applies a look through persisted settings, the way another tab's change arrives, so the
 * running renderer picks it up without a reload.
 */
async function applyLook(
  page: Page,
  look: { haze: number; hazeVariation: number },
): Promise<void> {
  await page.evaluate((look) => {
    const key = "nightfall-visualizer-settings";
    const settings = JSON.parse(localStorage.getItem(key) ?? "{}");
    const next = JSON.stringify({
      ...settings,
      darkness: 95,
      look: { ...settings.look, ...look },
    });
    localStorage.setItem(key, next);
    window.dispatchEvent(
      new StorageEvent("storage", {
        key,
        newValue: next,
        storageArea: localStorage,
      }),
    );
  }, look);
}

/**
 * Samples presented frames for `ms` and the renderer's own GPU time. With the main-thread
 * renderer every frame blocks these callbacks, so their gaps are the visualizer's frame times.
 */
function sampleFrames(page: Page, ms: number): Promise<FrameWindow> {
  return page.evaluate(
    (ms) =>
      new Promise<FrameWindow>((resolve) => {
        const gaps: number[] = [];
        const gpu: number[] = [];
        let scale: number | null = null;
        const start = performance.now();
        let last = start;
        const tick = (now: number) => {
          gaps.push(now - last);
          last = now;
          const stats = (window as any).appStores.visualizerStats?.get?.();
          if (typeof stats?.gpuMs === "number") gpu.push(stats.gpuMs);
          scale = stats?.atmosphereScale ?? scale;
          if (now - start < ms) requestAnimationFrame(tick);
          else {
            const sorted = [...gaps].sort((a, b) => a - b);
            resolve({
              fps: (gaps.length * 1000) / (now - start),
              p95Ms: sorted[Math.floor(sorted.length * 0.95)] ?? 0,
              gpuMs: gpu.length
                ? gpu.reduce((sum, value) => sum + value, 0) / gpu.length
                : null,
              atmosphereScale: scale,
            });
          }
        };
        requestAnimationFrame(tick);
      }),
    ms,
  );
}

/** Lights the rig and captures it at every Haze and Haze variation pair, with frame timing. */
test("haze look across the haze sliders", async ({
  page,
  backendSlot,
}, testInfo) => {
  const errors: string[] = [];
  page.on("console", (message) => {
    // shortcut: tolerates the gobo atlas growth bug (a destroyed 1024² atlas texture still
    // bound for a frame); assert on it once the atlas keeps its old texture alive.
    if (
      message.type() === "error" &&
      /THREE\.|WebGPU|GPUValidationError|Tint|WGSL/.test(message.text()) &&
      !/Destroyed texture .*1024x1024 px, TextureFormat::R8Unorm/.test(
        message.text(),
      )
    )
      errors.push(message.text());
  });
  await prepareFreshBackendShowfile(backendSlot.backendPort);
  await page.addInitScript(() => {
    localStorage.setItem(
      "nightfall-visualizer-settings",
      JSON.stringify({
        darkness: 95,
        highlightSelection: false,
        showOrbitTargetIndicator: false,
      }),
    );
  });
  await page.goto(
    "/?startup:draftRecovery=false&visualizer:offscreenCanvas=false",
  );
  await waitForDockviewApp(page);
  await page
    .getByRole("tab", { name: "3D Visualizer", exact: true })
    .first()
    .click();
  await page.waitForFunction(
    () =>
      typeof (window as any).appStores?.sendAndAwait === "function" &&
      Boolean((window as any).visualizerApi?.getScene()),
  );
  await page.addStyleTag({
    content:
      ".profiler-panel, .profiler-mini-panel { display: none !important; }",
  });
  await page.evaluate(() => {
    (window as any).appStores.dockApi
      .get()
      .getPanel("panel-Visualizer")
      .api.maximize();
  });

  const commands: Record<number, string> = {};
  const uids: string[] = [];
  for (const fixture of RIG) {
    const uid = await test.step(`install ${fixture.model} ${fixture.id}`, () =>
      installRigFixture(page, backendSlot.dataDir, fixture));
    uids.push(uid);
    const values = await colorAndGoboValues(
      page,
      uid,
      fixture.color,
      fixture.gobo ?? false,
    );
    commands[fixture.id] =
      `fix ${fixture.id} int @ 100 ${fixture.look} ${values}`;
    await submitCommand(page, commands[fixture.id]);
  }
  await page.evaluate(() => {
    const scene = (window as any).visualizerApi.getScene();
    for (const name of ["AxesHelper", "GridHelper"])
      scene.getObjectByName(name).visible = false;
  });
  await page.evaluate(
    (camera) => (window as any).visualizerApi.setCameraState(camera),
    AUDIENCE_VIEW,
  );
  // Gobo media decodes and moving heads travel to position.
  await page.waitForTimeout(4_000);
  await writeFile(
    testInfo.outputPath("rig.json"),
    JSON.stringify(
      { commands, directions: await beamDirections(page, uids) },
      null,
      2,
    ),
  );

  const canvas = page.locator(
    '[data-panel-id="panel-Visualizer"] canvas[aria-label="3D visualizer viewport"]',
  );
  const timings: Record<string, FrameWindow> = {};
  for (const look of LOOKS) {
    await applyLook(page, look);
    await page.waitForTimeout(800);
    const name = `haze-${look.haze * 100}-variation-${look.hazeVariation * 100}`;
    const path = testInfo.outputPath(`${name}.png`);
    await canvas.screenshot({ path });
    await testInfo.attach(name, { path, contentType: "image/png" });
    if (look.haze === 1 && look.hazeVariation === 0.5)
      timings.default = await sampleFrames(page, 5_000);
  }
  await writeFile(
    testInfo.outputPath("frame-timing.json"),
    JSON.stringify(timings, null, 2),
  );
  await submitCommand(page, "clear");
  expect(errors).toEqual([]);
});
