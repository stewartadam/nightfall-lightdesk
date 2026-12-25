// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Visual and numeric checks of real GDTF bench archives in the native visualizer.
 *
 * Manufacturer archives cannot be committed, so this suite runs only when
 * NIGHTFALL_GDTF_BENCH_DIR points at a directory holding the bench archives.
 * When it is set, a missing archive fails the test rather than skipping it.
 */

import { existsSync } from "node:fs";
import { copyFile, mkdir } from "node:fs/promises";
import { join } from "node:path";
import type { Fixture, FixtureGeometry } from "../types/index";
import { prepareFreshBackendShowfile } from "./backend-showfile";
import { expect, type Page, test } from "./playwright-fixtures";
import { type DecodedPng, decodePng, pixelLuma } from "./png-decode";
import { waitForDockviewApp } from "./showfile-startup";

const benchDir = process.env.NIGHTFALL_GDTF_BENCH_DIR;

test.skip(!benchDir, "NIGHTFALL_GDTF_BENCH_DIR is not set");
test.describe.configure({ timeout: 180_000 });

// Stop any running playback left behind so it does not affect later tests.
test.afterEach(async ({ page }) => {
  if (!page.isClosed()) await submitCommand(page, "clear").catch(() => {});
});

/** A bench archive and the library identity it registers under. */
type BenchFixture = {
  file: string;
  make: string;
  model: string;
  mode: string;
};

const SHARPY: BenchFixture = {
  file: "Clay_Paky@Sharpy@ClayPaky_Official_File_Fw_Ver_2_25_006.gdtf",
  make: "Clay Paky",
  model: "Sharpy",
  mode: "Standard",
};
const HYDRABEAM: BenchFixture = {
  file: "Cameo@Hydrabeam_400@1.0.0.3.gdtf",
  make: "Cameo",
  model: "HYDRABEAM 100 RGBW",
  mode: "19 CH",
};
const MAGIC_PANEL: BenchFixture = {
  file: "Ayrton@MagicPanel_FX@V2.7_Add_RDM_Personality.gdtf",
  make: "Ayrton",
  model: "MagicPanel FX",
  mode: "Extended",
};
const MAC_VIPER: BenchFixture = {
  file: "Martin_Professional@MAC_Viper_Profile@20230516NoMeas.gdtf",
  make: "Martin Professional",
  model: "MAC Viper Profile",
  mode: "Extended",
};
/** Moving head whose pixel ring and liquid effect sit on DMX breaks 2 and 3. */
const ARGO_6_FX: BenchFixture = {
  file: "Ayrton@Argo_6_FX@V1.81_Corrected_Factory_Tilt.gdtf",
  make: "Ayrton",
  model: "Argo 6 FX",
  mode: "Extended_Pixel_2_+_Liquid",
};
const STATIC_BENCH: BenchFixture[] = [
  {
    file: "Martin_Professional@MAC_Aura@20230201NoMeas.gdtf",
    make: "Martin Professional",
    model: "MAC Aura",
    mode: "Extended",
  },
  {
    file: "ACME@Pixel_Line_IP@Release-05.gdtf",
    make: "ACME",
    model: "Pixel Line IP",
    mode: "117 Channel",
  },
  {
    file: "Astera_LED_Technology@FP1_Titan_Tube@tested_by_Astera__V3.gdtf",
    make: "Astera LED Technology",
    model: "FP1 Titan Tube",
    mode: "41: RGB*RGB*",
  },
];

/**
 * Opens a blank show with the main-thread visualizer so scene nodes are
 * inspectable.
 */
test.beforeEach(async ({ backendSlot, page }) => {
  await prepareFreshBackendShowfile(backendSlot.backendPort);
  // Drifting haze clouds differ from frame to frame; even haze keeps captures comparable.
  await page.addInitScript(() => {
    localStorage.setItem(
      "nightfall-visualizer-settings",
      JSON.stringify({ look: { hazeVariation: 0 } }),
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
});

/**
 * Copies a bench archive into the test backend's library, creates a fixture
 * from it at 4 m height, and returns its UID once its geometry has arrived.
 */
async function installBenchFixture(
  page: Page,
  dataDir: string,
  fixture: BenchFixture,
  id: number,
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
          async ({ make, model, mode, id }) => {
            const result = await (window as any).appStores.sendAndAwait({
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
            });
            return result.outcome.type;
          },
          { ...fixture, id },
        ),
      { timeout: 30_000 },
    )
    .toBe("Succeeded");

  const uid = await page.evaluate((id) => {
    const fixtures = (window as any).appStores.fixtures.get() as Record<
      string,
      Fixture
    >;
    return Object.values(fixtures).find((f) => f.identifiers.id === id)
      ?.identifiers.uid as unknown as string;
  }, id);
  const placed = await page.evaluate((uid) => {
    const fixture = (window as any).appStores.fixtures.get()[uid] as Fixture;
    return {
      ...fixture,
      placement: {
        position: { x: 0, y: 4, z: 0 },
        rotation: { x: 0, y: 0, z: 0 },
      },
    };
  }, uid);
  const stored = await page.evaluate(async (fixture) => {
    const result = await (window as any).appStores.sendAndAwait({
      module: "FixtureCommand",
      command: { type: "StoreFixture", data: fixture },
    });
    return result.outcome.type;
  }, placed);
  expect(stored).toBe("Succeeded");
  // Large archives (e.g. the Argo 6 FX's 318 referenced pixels) take several
  // seconds to reach the scene when the suite runs its tests in parallel.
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
          uid,
        ),
      { timeout: 30_000 },
    )
    .toBe(true);
  return uid;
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

/** Returns world beam directions (local -Z) of every emitting beam node, keyed by node name. */
async function beamDirections(
  page: Page,
  uid: string,
): Promise<Record<string, [number, number, number]>> {
  return page.evaluate((uid) => {
    const geometry = (window as any).appStores.fixtureGeometries.get()[
      uid
    ] as FixtureGeometry;
    const root = (window as any).visualizerApi
      .getScene()
      .getObjectByName(`Fixture_${uid}`);
    root.updateMatrixWorld(true);
    const directions: Record<string, [number, number, number]> = {};
    for (const node of geometry.nodes) {
      if (node.geometryType !== "beam" || !node.controlledElement) continue;
      const object = root.getObjectByName(node.name);
      if (!object) continue;
      const rotation = object.quaternion.clone();
      object.getWorldQuaternion(rotation);
      const direction = object.position.clone().set(0, 0, -1);
      direction.applyQuaternion(rotation);
      directions[node.name] = direction
        .toArray()
        .map((value: number) => Number(value.toFixed(3)) + 0);
    }
    return directions;
  }, uid);
}

/**
 * Returns how many archive meshes are still missing: nodes whose model names a
 * mesh file the archive provides but which still show a primitive fallback.
 */
async function missingMeshCount(page: Page, uid: string): Promise<number> {
  return page.evaluate((uid) => {
    const geometry = (window as any).appStores.fixtureGeometries.get()[
      uid
    ] as FixtureGeometry;
    const resources = geometry.meshResources ?? {};
    const root = (window as any).visualizerApi
      .getScene()
      .getObjectByName(`Fixture_${uid}`);
    return geometry.nodes.filter((node) => {
      // Emitting beams render as emitter meshes rather than archive models.
      if (node.geometryType === "beam" && node.controlledElement) return false;
      const file = node.model?.meshFile;
      if (!file || !resources[file]) return false;
      return !root.getObjectByName(`${node.name}_mesh`);
    }).length;
  }, uid);
}

/**
 * Returns whether a canvas capture can be compared on this platform.
 *
 * Baselines are recorded per platform and only some platforms have reviewed
 * ones committed. Without a baseline the comparison would fail for the
 * missing snapshot rather than check the render, so it is skipped with an
 * annotation, unless `--update-snapshots` asks for new baselines to be
 * recorded.
 */
function hasReviewedBaseline(
  testInfo: import("@playwright/test").TestInfo,
  name: string,
): boolean {
  const { updateSnapshots } = testInfo.config;
  if (updateSnapshots === "all" || updateSnapshots === "changed") return true;
  const baseline = testInfo.snapshotPath(`${name}.png`, { kind: "screenshot" });
  if (existsSync(baseline)) return true;
  testInfo.annotations.push({
    type: "skip-screenshot-comparison",
    description: `No reviewed ${process.platform} baseline for ${name}.png; record one with --update-snapshots`,
  });
  return false;
}

/**
 * Attaches a screenshot of the visualizer canvas from a fixed close-up
 * viewpoint of the fixture hanging at 4 m, so captures are comparable.
 *
 * With NIGHTFALL_GDTF_BENCH_SCREENSHOTS set, captures marked `compare` are
 * also compared with the reviewed per-platform baseline when this platform
 * has one (`--update-snapshots` records new ones, which must be reviewed
 * before committing). Only unlit
 * captures are compared: volumetric beams and floor lighting are not
 * pixel-stable between runs, so lit captures are attached for review only.
 */
async function attachCanvas(
  page: Page,
  name: string,
  testInfo: import("@playwright/test").TestInfo,
  options: {
    compare?: boolean;
    /** Camera state overriding the default fixture close-up. */
    camera?: {
      position: { x: number; y: number; z: number };
      target: { x: number; y: number; z: number };
    };
  } = {},
): Promise<void> {
  await page.evaluate(
    (camera) => (window as any).visualizerApi.setCameraState(camera),
    options.camera ?? {
      position: { x: 1.1, y: 4.4, z: 1.4 },
      target: { x: 0, y: 3.8, z: 0 },
    },
  );
  // Let camera damping settle, then wait for two presented frames.
  await page.waitForTimeout(500);
  await page.evaluate(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );
  const canvas = page.locator(
    '[data-panel-id="panel-Visualizer"] canvas[aria-label="3D visualizer viewport"]',
  );
  const path = testInfo.outputPath(`${name}.png`);
  await canvas.screenshot({ path });
  await testInfo.attach(name, { path, contentType: "image/png" });
  if (
    options.compare &&
    process.env.NIGHTFALL_GDTF_BENCH_SCREENSHOTS &&
    hasReviewedBaseline(testInfo, name)
  ) {
    await expect.soft(canvas).toHaveScreenshot(`${name}.png`, {
      maxDiffPixelRatio: 0.02,
      mask: [
        page
          .locator('[data-panel-id="panel-Visualizer"]')
          .getByText(/^\d+ FPS$/),
      ],
    });
  }
}

/** Verifies the Sharpy hangs its beam downward and tilts it about the head. */
test("Sharpy beam hangs down at rest and tilts to horizontal", async ({
  page,
  backendSlot,
}, testInfo) => {
  const uid = await installBenchFixture(page, backendSlot.dataDir, SHARPY, 1);

  await expect.poll(() => missingMeshCount(page, uid)).toBe(0);
  await attachCanvas(page, "sharpy-body", testInfo, { compare: true });
  await submitCommand(page, "fix 1 int @ 100");
  await expect
    .poll(async () => Object.values(await beamDirections(page, uid)))
    .toEqual([[0, -1, 0]]);
  await expect.poll(() => missingMeshCount(page, uid)).toBe(0);
  await attachCanvas(page, "sharpy-rest", testInfo);

  await submitCommand(page, "fix 1 tilt @ 50");
  // The rendered tilt must equal the engine's logical tilt output in degrees.
  const tiltOutput = async () =>
    page.evaluate((uid) => {
      const fixture = (window as any).appStores.fixtures.get()[uid] as Fixture;
      const index = fixture.elements.findIndex((element) =>
        element.parameters.some((p) => p.attribute.type === "Tilt"),
      );
      return (window as any).appStores.getParametersImmediate().get(uid)?.[
        index
      ]?.Tilt as number | undefined;
    }, uid);
  await expect.poll(tiltOutput).not.toBe(0);
  const expectedDegrees = Math.abs((await tiltOutput()) ?? 0);
  await expect
    .poll(async () => {
      const [direction] = Object.values(await beamDirections(page, uid));
      const fromDown = (Math.acos(-(direction?.[1] ?? -1)) * 180) / Math.PI;
      return Math.abs(fromDown - expectedDegrees) < 1;
    })
    .toBe(true);
  testInfo.annotations.push({
    type: "tilt-degrees",
    description: `${expectedDegrees}`,
  });
  await attachCanvas(page, "sharpy-tilted", testInfo);
  await submitCommand(page, "clear");
});

/**
 * Verifies a selected, lit Sharpy outlines only its body: every volumetric
 * beam and emitter mesh in the fixture group is flagged out of the selection
 * outline, and the capture is attached for visual review of the outline.
 */
test("Sharpy selection outline excludes its beam", async ({
  page,
  backendSlot,
}, testInfo) => {
  const uid = await installBenchFixture(page, backendSlot.dataDir, SHARPY, 1);
  await expect.poll(() => missingMeshCount(page, uid)).toBe(0);

  await submitCommand(page, "fix 1 int @ 100");
  await submitCommand(page, "fix 1");
  await expect
    .poll(() =>
      page.evaluate(
        (uid) =>
          ((window as any).appStores.programmerSelection.get() as string[])
            .map(String)
            .includes(String(uid)),
        uid,
      ),
    )
    .toBe(true);

  const lightMeshes = () =>
    page.evaluate((uid) => {
      const root = (window as any).visualizerApi
        .getScene()
        .getObjectByName(`Fixture_${uid}`);
      let beams = 0;
      const unflagged: string[] = [];
      root.traverse((child: any) => {
        if (!child.isMesh) return;
        const isBeam = child.name.startsWith("Beam_");
        if (isBeam) beams++;
        const isLightMesh = isBeam || child.name.endsWith("_emitter");
        if (isLightMesh && child.userData.excludeFromSelection !== true) {
          unflagged.push(child.name);
        }
      });
      return { hasBeam: beams > 0, unflagged };
    }, uid);
  await expect.poll(async () => (await lightMeshes()).hasBeam).toBe(true);
  expect((await lightMeshes()).unflagged).toEqual([]);

  await attachCanvas(page, "sharpy-selected-lit", testInfo);
  await submitCommand(page, "clear");
});

/** Verifies moving one Hydrabeam head leaves its sibling heads' beams unchanged. */
test("Hydrabeam heads tilt independently", async ({
  page,
  backendSlot,
}, testInfo) => {
  const uid = await installBenchFixture(
    page,
    backendSlot.dataDir,
    HYDRABEAM,
    2,
  );
  await page.waitForTimeout(1500);
  await attachCanvas(page, "hydrabeam-body", testInfo, { compare: true });
  const tiltElement = await page.evaluate((uid) => {
    const fixture = (window as any).appStores.fixtures.get()[uid] as Fixture;
    return (
      fixture.elements.findIndex((element) =>
        element.parameters.some(
          (parameter) => parameter.attribute.type === "Tilt",
        ),
      ) + 1
    );
  }, uid);
  expect(tiltElement).toBeGreaterThan(0);

  await submitCommand(page, "fix 2 int @ 100");
  await expect
    .poll(async () => Object.keys(await beamDirections(page, uid)).length)
    .toBeGreaterThan(1);
  const rest = await beamDirections(page, uid);
  await attachCanvas(page, "hydrabeam-rest", testInfo);

  await submitCommand(page, `fix 2.${tiltElement} tilt @ 60`);
  const changedBeams = async () => {
    const moved = await beamDirections(page, uid);
    return Object.keys(moved).filter(
      (name) => JSON.stringify(moved[name]) !== JSON.stringify(rest[name]),
    );
  };
  await expect
    .poll(async () => (await changedBeams()).length)
    .toBeGreaterThan(0);
  const changed = await changedBeams();
  testInfo.annotations.push({
    type: "moved-beams",
    description: changed.join(", "),
  });
  expect(changed.length).toBeLessThan(Object.keys(rest).length);
  await attachCanvas(page, "hydrabeam-one-head-tilted", testInfo);
  await submitCommand(page, "clear");
});

/** Verifies every MagicPanel pixel instance renders an emitter. */
test("MagicPanel expands its referenced pixels", async ({
  page,
  backendSlot,
}, testInfo) => {
  const uid = await installBenchFixture(
    page,
    backendSlot.dataDir,
    MAGIC_PANEL,
    3,
  );
  await expect.poll(() => missingMeshCount(page, uid)).toBe(0);
  await page.waitForTimeout(1500);
  await attachCanvas(page, "magicpanel-body", testInfo, { compare: true });
  await submitCommand(page, "fix 3 int @ 100 red @ 100 green @ 50");
  await expect
    .poll(async () => Object.keys(await beamDirections(page, uid)).length)
    .toBeGreaterThanOrEqual(25);
  await page.waitForTimeout(1500);
  await attachCanvas(page, "magicpanel-lit", testInfo);
  await submitCommand(page, "clear");
});

for (const fixture of STATIC_BENCH) {
  /** Captures the bench fixture lit at full so reviewers can inspect geometry and emitters. */
  test(`${fixture.model} renders its bench mode`, async ({
    page,
    backendSlot,
  }, testInfo) => {
    const uid = await installBenchFixture(
      page,
      backendSlot.dataDir,
      fixture,
      10,
    );
    await expect.poll(() => missingMeshCount(page, uid)).toBe(0);
    await page.waitForTimeout(1000);
    await attachCanvas(page, `${fixture.model}-body`, testInfo, {
      compare: true,
    });
    await submitCommand(
      page,
      "fix 10 int @ 100 red @ 100 green @ 100 blue @ 100",
    );
    await expect
      .poll(async () => Object.keys(await beamDirections(page, uid)).length)
      .toBeGreaterThan(0);
    await page.waitForTimeout(1500);
    await attachCanvas(page, `${fixture.model}-lit`, testInfo);
    await submitCommand(page, "clear");
  });
}

/** Verifies selecting a Sharpy color wheel slot tints its emitter with the slot's color. */
test("Sharpy color wheel slot tints the emitter", async ({
  page,
  backendSlot,
}, testInfo) => {
  const uid = await installBenchFixture(page, backendSlot.dataDir, SHARPY, 1);
  const choice = await page.evaluate((uid) => {
    const fixture = (window as any).appStores.fixtures.get()[uid] as Fixture;
    for (const element of fixture.elements) {
      for (const parameter of element.parameters) {
        if (parameter.attribute.type !== "Custom") continue;
        for (const fn of parameter.functions ?? []) {
          const slot = fn.sets?.find(
            (set) => set.color && Math.abs(set.color.x - 0.3127) > 0.05,
          );
          if (!slot) continue;
          const midpoint = (slot.dmx_from + slot.dmx_to) / 2;
          return {
            attribute: parameter.attribute.data.label,
            percent: (midpoint / 255) * 100,
            slot: slot.name,
          };
        }
      }
    }
    return null;
  }, uid);
  expect(choice).not.toBeNull();
  testInfo.annotations.push({ type: "slot", description: choice?.slot });

  await submitCommand(
    page,
    `fix 1 int @ 100 "${choice?.attribute}" @ ${choice?.percent.toFixed(2)}`,
  );
  await expect
    .poll(() =>
      page.evaluate((uid) => {
        const root = (window as any).visualizerApi
          .getScene()
          .getObjectByName(`Fixture_${uid}`);
        const emitter = root.getObjectByName("Beam_emitter");
        const { r, g, b } = emitter.material.color;
        // Filters keep their measured luminance, so compare saturation
        // rather than absolute channel spread.
        const peak = Math.max(r, g, b);
        return peak > 0 && (peak - Math.min(r, g, b)) / peak > 0.3;
      }, uid),
    )
    .toBe(true);
  await attachCanvas(page, "sharpy-color-wheel", testInfo);
});

/** A gobo wheel slot of a fixture and the programmer values that select it. */
type GoboChoice = {
  attribute: string;
  percent: number;
  openPercent: number;
  slot: string;
  media: string;
};

/**
 * Finds the last image slot of the fixture's first gobo parameter (a
 * patterned gobo rather than a beam reducer) and that parameter's open slot.
 */
async function findGoboSlot(page: Page, uid: string): Promise<GoboChoice> {
  const choice = await page.evaluate((uid) => {
    const fixture = (window as any).appStores.fixtures.get()[uid] as Fixture;
    for (const element of fixture.elements) {
      for (const parameter of element.parameters) {
        const label =
          parameter.attribute.type === "Custom"
            ? parameter.attribute.data.label
            : parameter.attribute.type;
        for (const fn of parameter.functions ?? []) {
          const slot = fn.sets?.filter((set) => set.media).at(-1);
          if (!slot) continue;
          const open = (parameter.functions ?? [])
            .flatMap((candidate) => candidate.sets ?? [])
            .find((set) => !set.media && /open/i.test(set.name));
          /** Returns the programmer percentage at the middle of a set's DMX range. */
          const percentOf = (set: { dmx_from: number; dmx_to: number }) =>
            ((set.dmx_from + set.dmx_to) / 2 / 255) * 100;
          return {
            attribute: label,
            percent: percentOf(slot),
            openPercent: open ? percentOf(open) : 0,
            slot: slot.name,
            media: slot.media as string,
          };
        }
      }
    }
    return null;
  }, uid);
  expect(choice).not.toBeNull();
  return choice as GoboChoice;
}

/**
 * Returns whether any aperture of the fixture projects a gobo: the clustered
 * surface light the optical batch publishes per aperture carries the address
 * of the gobo image or stack it samples, 0 for an open beam (stacked masks use
 * negative stack-table addresses).
 */
function projectsGobo(page: Page, uid: string): Promise<boolean> {
  return page.evaluate((uid) => {
    let projecting = false;
    (window as any).visualizerApi.getScene().traverse((object: any) => {
      if (
        object.name?.startsWith(`OpticalSurface:${uid}:`) &&
        object.visible &&
        object.goboSlot !== 0
      ) {
        projecting = true;
      }
    });
    return projecting;
  }, uid);
}

/** Camera position and orbit target for a visualizer capture. */
type CameraState = {
  position: { x: number; y: number; z: number };
  target: { x: number; y: number; z: number };
};

/**
 * Captures the visualizer canvas from `camera` with the atmospheric beam
 * batches masked, so only the light the clustered surface lights put on the
 * floor shows.
 *
 * The `EmitterVolumes` and `EmitterBeams` draws in the atmosphere scene are
 * drawn with color writes disabled rather than hidden, since the batch owns
 * their visibility; the surface lights that light the floor are unaffected.
 * The capture is attached as `name` for review. Main-thread renderer only.
 */
async function captureFloorLight(
  page: Page,
  camera: CameraState,
  testInfo: import("@playwright/test").TestInfo,
  name: string,
): Promise<DecodedPng> {
  const maskCones = (masked: boolean) =>
    page.evaluate(async (masked) => {
      const { getOpticalRenderContext } = (
        await window.__nightfallHarness.load("visualizer")
      ).opticalRenderContext;
      const scene = (window as any).visualizerApi.getScene();
      getOpticalRenderContext(scene)?.scene.traverse((object: any) => {
        if (
          (object.name === "EmitterVolumes" ||
            object.name === "EmitterBeams") &&
          object.material
        ) {
          object.material.colorWrite = !masked;
          object.material.needsUpdate = true;
        }
      });
    }, masked);
  await maskCones(true);
  try {
    await page.evaluate(
      (camera) => (window as any).visualizerApi.setCameraState(camera),
      camera,
    );
    await page.waitForTimeout(500);
    await page.evaluate(
      () =>
        new Promise<void>((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
        ),
    );
    const path = testInfo.outputPath(`${name}.png`);
    const png = await page
      .locator(
        '[data-panel-id="panel-Visualizer"] canvas[aria-label="3D visualizer viewport"]',
      )
      .screenshot({ path });
    await testInfo.attach(name, { path, contentType: "image/png" });
    return decodePng(png);
  } finally {
    await maskCones(false);
  }
}

/** How a gobo shapes the floor spot, relative to the open beam. */
type FloorSpot = {
  /** Pixels the open beam lights above the unlit floor. */
  area: number;
  /** Fraction of the open spot the gobo beam still lights. */
  goboLitFraction: number;
  /** Mean brightness gain inside the spot, open and with the gobo. */
  openGain: number;
  goboGain: number;
};

/** Brightness gain over the unlit floor above which a pixel counts as lit. */
const LIT_GAIN = 10;

/**
 * Locates the open beam's floor spot against the unlit floor and measures how
 * much of it the gobo beam still lights.
 */
function floorSpot(
  unlit: DecodedPng,
  open: DecodedPng,
  gobo: DecodedPng,
): FloorSpot {
  let area = 0;
  let goboLit = 0;
  let openGain = 0;
  let goboGain = 0;
  for (let y = 0; y < unlit.height; y++) {
    for (let x = 0; x < unlit.width; x++) {
      const base = pixelLuma(unlit, x, y);
      const openDelta = pixelLuma(open, x, y) - base;
      if (openDelta <= LIT_GAIN) continue;
      const goboDelta = pixelLuma(gobo, x, y) - base;
      area++;
      openGain += openDelta;
      goboGain += goboDelta;
      if (goboDelta > LIT_GAIN) goboLit++;
    }
  }
  return {
    area,
    goboLitFraction: area ? goboLit / area : 0,
    openGain: area ? openGain / area : 0,
    goboGain: area ? goboGain / area : 0,
  };
}

/** Verifies selecting a Sharpy gobo serves its wheel image and shapes the beam with it. */
test("Sharpy gobo slot shapes the beam", async ({
  page,
  backendSlot,
}, testInfo) => {
  const uid = await installBenchFixture(page, backendSlot.dataDir, SHARPY, 1);
  const choice = await findGoboSlot(page, uid);
  testInfo.annotations.push({
    type: "gobo",
    description: `${choice.slot} (${choice.media})`,
  });

  await submitCommand(
    page,
    `fix 1 int @ 100 "${choice.attribute}" @ ${choice.percent.toFixed(2)}`,
  );
  await expect.poll(() => projectsGobo(page, uid)).toBe(true);
  await attachCanvas(page, "sharpy-gobo", testInfo);
});

/**
 * Verifies a wide-zoom gobo's pattern is projected onto the stage floor while
 * an open beam lights a solid spot, measured from captures with the volumetric
 * cones masked.
 */
test("MAC Viper gobo projects onto the floor", async ({
  page,
  backendSlot,
}, testInfo) => {
  const uid = await installBenchFixture(
    page,
    backendSlot.dataDir,
    MAC_VIPER,
    1,
  );
  const choice = await findGoboSlot(page, uid);
  testInfo.annotations.push({
    type: "gobo",
    description: `${choice.slot} (${choice.media})`,
  });
  const floorView: CameraState = {
    position: { x: 3, y: 3.2, z: 3 },
    target: { x: 0, y: 0, z: 0 },
  };

  await submitCommand(
    page,
    `fix 1 int @ 100 "Zoom" @ 100 "${choice.attribute}" @ ${choice.percent.toFixed(2)}`,
  );
  await expect.poll(() => projectsGobo(page, uid)).toBe(true);
  await attachCanvas(page, "viper-gobo-floor", testInfo, {
    camera: floorView,
  });
  const goboFloor = await captureFloorLight(
    page,
    floorView,
    testInfo,
    "viper-gobo-floor-light",
  );

  await submitCommand(
    page,
    `fix 1 int @ 100 "${choice.attribute}" @ ${choice.openPercent.toFixed(2)}`,
  );
  await expect.poll(() => projectsGobo(page, uid)).toBe(false);
  await attachCanvas(page, "viper-open-floor", testInfo, {
    camera: floorView,
  });
  const openFloor = await captureFloorLight(
    page,
    floorView,
    testInfo,
    "viper-open-floor-light",
  );

  await submitCommand(page, "fix 1 int @ 0");
  const unlitFloor = await captureFloorLight(
    page,
    floorView,
    testInfo,
    "viper-unlit-floor-light",
  );
  // The open beam lights a solid spot on the floor. With the gobo, only its
  // pattern is lit: a missing projection would light the whole spot, and a
  // broken one none of it.
  const spot = floorSpot(unlitFloor, openFloor, goboFloor);
  testInfo.annotations.push({
    type: "floor-spot",
    description: JSON.stringify(spot),
  });
  expect(spot.area).toBeGreaterThan(500);
  expect(spot.goboLitFraction).toBeGreaterThan(0.1);
  expect(spot.goboLitFraction).toBeLessThan(0.85);
  expect(spot.goboGain).toBeLessThan(spot.openGain * 0.8);

  // The worker renderer shares the beam code but not the inspectable scene,
  // so it is checked by capture only.
  await page.goto(
    "/?startup:draftRecovery=false&visualizer:offscreenCanvas=true",
  );
  await waitForDockviewApp(page);
  await page
    .getByRole("tab", { name: "3D Visualizer", exact: true })
    .first()
    .click();
  await expect
    .poll(() =>
      page.evaluate(() =>
        Boolean((window as any).visualizerApi?.isUsingWorker?.()),
      ),
    )
    .toBe(true);
  await submitCommand(
    page,
    `fix 1 int @ 100 "Zoom" @ 100 "${choice.attribute}" @ ${choice.percent.toFixed(2)}`,
  );
  await page.waitForTimeout(1_500);
  await attachCanvas(page, "viper-gobo-floor-worker", testInfo, {
    camera: floorView,
  });
});

/** Verifies each DMX break of a multi-break profile is patched from its own start address. */
test("Argo 6 FX patches its pixel and liquid breaks", async ({
  backendSlot,
  page,
}, testInfo) => {
  await installBenchFixture(page, backendSlot.dataDir, ARGO_6_FX, 1);
  await attachCanvas(page, "argo-body", testInfo);

  // Head on universe 1, pixel ring (76 ch) on 2, liquid layer (510 ch) on 3.
  await submitCommand(page, "patch fix 1 @ sacn:1.1");
  await submitCommand(page, "patch fix 1 break 2 @ sacn:2.1");
  await submitCommand(page, "patch fix 1 break 3 @ sacn:3.1");
  await expect
    .poll(() =>
      page.evaluate(() =>
        (window as any).appStores.routes.get().output.map((route: any) => {
          const dmxBreak =
            route.source.type === "FixtureBreak"
              ? route.source.data.dmx_break
              : 1;
          const { universe, address } = route.target.data;
          return `${dmxBreak}@${universe.start}.${address}`;
        }),
      ),
    )
    .toEqual(["1@1.1", "2@2.1", "3@3.1"]);

  await page.getByRole("button", { name: "Open command palette" }).click();
  await page.getByPlaceholder("Type a command or search...").fill("Open Patch");
  await page.keyboard.press("Enter");
  const panel = page.locator('[data-panel-kind="patch"]:visible');
  await expect(panel).toHaveCount(1);
  await page.evaluate(() =>
    (window as any).appStores.dockApi.get().activePanel.api.maximize(),
  );
  await panel
    .getByRole("tablist", { name: "Patch views" })
    .getByRole("tab", { name: "DMX Routes" })
    .click();
  await expect(panel.getByText("Fixture 1 break 2")).toBeVisible();
  await expect(panel.getByText("Fixture 1 break 3")).toBeVisible();
  const path = testInfo.outputPath("argo-breaks.png");
  await panel.screenshot({ path });
  await testInfo.attach("argo-breaks", {
    path,
    contentType: "image/png",
  });
});
