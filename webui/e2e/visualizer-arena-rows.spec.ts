// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Arena rows: a scripted 100-spot stage for judging beams at depth and the visualizer's
 * cost at a high fixture count. Four trusses of 25 built-in moving spots run away from the
 * camera, which stands at the near end of the rows.
 *
 * Opt in with NIGHTFALL_VISUALIZER_LOOK=1. Each run saves the stage as the show
 * `arena-rows-100` and copies it beside the stills, for importing into the app by hand.
 * Pass `--disable-gpu-vsync --disable-frame-rate-limit` through
 * NIGHTFALL_PLAYWRIGHT_CHROMIUM_ARGS for frame rates above the display's.
 */

import { cp, writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { Fixture } from "../types/index";
import { prepareFreshBackendShowfile } from "./backend-showfile";
import { expect, type Page, test } from "./playwright-fixtures";
import {
  applyLook,
  beamDirections,
  collectRendererErrors,
  type FrameWindow,
  frameStage,
  openLookVisualizer,
  sampleFrames,
  submitCommand,
} from "./visualizer-look-harness";

test.skip(
  process.env.NIGHTFALL_VISUALIZER_LOOK !== "1",
  "Set NIGHTFALL_VISUALIZER_LOOK=1 to build and capture the arena rows stage",
);
test.describe.configure({ timeout: 600_000 });
test.use({ viewport: { width: 1600, height: 1000 }, deviceScaleFactor: 2 });

/** Name the stage is saved under, and the folder copied next to the stills. */
const SHOW_NAME = "arena-rows-100";
/** Built-in RGBW moving spot with zoom, so looks can colour and narrow the beams. */
const SPOT = { make: "Generic", model: "Moving Head RGBW", mode: "Spot" };
/** Truss rows across the room, in meters from the centre line. */
const ROW_X = [-7.5, -2.5, 2.5, 7.5];
/** Spots hung on each row. */
const SPOTS_PER_ROW = 25;
/** Spacing between spots along a row, in meters: tight enough for the rows to fit the 20 m floor. */
const SPOT_SPACING = 0.8;
/** Arena trim height of the trusses, in meters. */
const TRIM_HEIGHT = 12;
/** Depth of the first spot in each row; the rows run toward -Z from here. */
const NEAR_Z = 9.6;

/** Fixture id of spot `index` (0-based) in row `row` (0-based): rows are 101-125, 201-225... */
function spotId(row: number, index: number): number {
  return (row + 1) * 100 + index + 1;
}

/** Console selection of one row, or of every row when `row` is omitted. */
function rowSelection(row?: number): string {
  const rows = row === undefined ? ROW_X.map((_, r) => r) : [row];
  return rows
    .map((r) => `${spotId(r, 0)}>${spotId(r, SPOTS_PER_ROW - 1)}`)
    .join("+");
}

/** Eye height at the near end of the rows, looking down their length. */
const ROW_END_VIEW = {
  position: { x: 0, y: 1.7, z: 16 },
  target: { x: 0, y: 7, z: -10 },
};

/** Higher view from the side, so the depth of every row reads at once. */
const BALCONY_VIEW = {
  position: { x: -20, y: 9, z: 14 },
  target: { x: 0, y: 4, z: -2 },
};

/**
 * Console commands of each look, applied in order after `clear`. Pan and tilt values come from
 * the probe recorded in `rig.json`: tilt 0 points a hung spot straight down, each tilt percent
 * leans it about 1.35 degrees, and pan 83.3 leans it away from the camera, down the rows.
 */
const LOOKS: Record<string, string[]> = {
  "white-down": [
    `fix ${rowSelection()} int @ 15 "Red" @ 100 "Green" @ 100 "Blue" @ 100 "White" @ 100 "Pan" @ 50 "Tilt" @ 0 "Zoom" @ 100`,
  ],
  "alternating-colours": [
    `fix ${rowSelection(0)}+${rowSelection(2)} int @ 60 "Red" @ 0 "Green" @ 40 "Blue" @ 100 "White" @ 0 "Pan" @ 83.3 "Tilt" @ 15 "Zoom" @ 100`,
    `fix ${rowSelection(1)}+${rowSelection(3)} int @ 60 "Red" @ 100 "Green" @ 0 "Blue" @ 70 "White" @ 0 "Pan" @ 83.3 "Tilt" @ 15 "Zoom" @ 100`,
  ],
  fan: ROW_X.map(
    (_, row) =>
      `fix ${rowSelection(row)} int @ 15 "Red" @ 100 "Green" @ 100 "Blue" @ 100 "White" @ 100 "Pan" @ 83.3 "Tilt" @ 0>35 "Zoom" @ 85`,
  ),
};

/** Haze slider values used for every look still, the shipped defaults. */
const DEFAULT_HAZE = { haze: 1, hazeVariation: 0.7 };

/**
 * Hangs the four trusses along the depth axis at trim height, so the spots read as rigged
 * rather than floating.
 */
async function hangTrusses(page: Page): Promise<void> {
  const length = (SPOTS_PER_ROW - 1) * SPOT_SPACING + 2;
  const centreZ = NEAR_Z - ((SPOTS_PER_ROW - 1) * SPOT_SPACING) / 2;
  const outcomes = await page.evaluate(
    async ({ rows, length, centreZ, y }) => {
      const results: string[] = [];
      for (const [index, x] of rows.entries()) {
        const result = await (window as any).appStores.sendAndAwait({
          module: "SceneObjectCommand",
          command: {
            type: "StoreSceneObject",
            data: {
              identifiers: {
                id: index + 1,
                uid: crypto.randomUUID(),
                label: `Row ${index + 1} truss`,
              },
              objectType: "truss",
              placement: {
                position: { x, y: y + 0.35, z: centreZ },
                rotation: { x: 0, y: 90, z: 0 },
              },
              properties: {
                type: "Truss",
                data: { length, trussType: "box", diameter: 0.4 },
              },
            },
          },
        });
        results.push(result.outcome.type);
      }
      return results;
    },
    { rows: ROW_X, length, centreZ, y: TRIM_HEIGHT },
  );
  expect(outcomes).toEqual(ROW_X.map(() => "Succeeded"));
}

/**
 * Creates every spot from the built-in library and stores it hanging from its truss, then
 * waits for all of them to reach the scene. Returns their UIDs in id order.
 */
async function hangSpots(page: Page): Promise<string[]> {
  const placements = ROW_X.flatMap((x, row) =>
    Array.from({ length: SPOTS_PER_ROW }, (_, index) => ({
      id: spotId(row, index),
      x,
      z: NEAR_Z - index * SPOT_SPACING,
    })),
  );
  const failures = await page.evaluate(
    async ({ spot, placements, y }) => {
      const stores = (window as any).appStores;
      const failed: string[] = [];
      for (const { id, x, z } of placements) {
        const created = await stores.sendAndAwait({
          module: "FixtureLibraryCommand",
          command: {
            type: "CreateFixtureFromLibrary",
            data: {
              id,
              ...spot,
              update_existing_ids: [],
              update_existing_only: false,
            },
          },
        });
        if (created.outcome.type !== "Succeeded") {
          failed.push(`create ${id}: ${JSON.stringify(created.outcome)}`);
          continue;
        }
        const deadline = performance.now() + 10_000;
        let fixture: Fixture | undefined;
        while (!fixture && performance.now() < deadline) {
          fixture = Object.values(
            stores.fixtures.get() as Record<string, Fixture>,
          ).find((candidate) => candidate.identifiers.id === id);
          if (!fixture) await new Promise((resolve) => setTimeout(resolve, 20));
        }
        if (!fixture) {
          failed.push(`fixture ${id} never arrived`);
          continue;
        }
        const stored = await stores.sendAndAwait({
          module: "FixtureCommand",
          command: {
            type: "StoreFixture",
            data: {
              ...fixture,
              placement: {
                position: { x, y, z },
                rotation: { x: 0, y: 0, z: 0 },
              },
            },
          },
        });
        if (stored.outcome.type !== "Succeeded")
          failed.push(`store ${id}: ${JSON.stringify(stored.outcome)}`);
      }
      return failed;
    },
    { spot: SPOT, placements, y: TRIM_HEIGHT },
  );
  expect(failures).toEqual([]);
  const ids = placements.map((placement) => placement.id);
  await expect
    .poll(
      () =>
        page.evaluate((ids) => {
          const fixtures = Object.values(
            (window as any).appStores.fixtures.get() as Record<string, Fixture>,
          );
          const scene = (window as any).visualizerApi.getScene();
          return ids.filter((id) => {
            const fixture = fixtures.find(
              (candidate) => candidate.identifiers.id === id,
            );
            return !(
              fixture &&
              scene.getObjectByName(`Fixture_${fixture.identifiers.uid}`)
            );
          }).length;
        }, ids),
      { timeout: 60_000 },
    )
    .toBe(0);
  return page.evaluate((ids) => {
    const fixtures = Object.values(
      (window as any).appStores.fixtures.get() as Record<string, Fixture>,
    );
    return ids.map(
      (id) =>
        fixtures.find((candidate) => candidate.identifiers.id === id)
          ?.identifiers.uid as unknown as string,
    );
  }, ids);
}

/**
 * Records where one spot points across its tilt range and at mid pan, so the looks' pan and
 * tilt values can be checked against the beams they produce.
 */
async function probeOrientation(
  page: Page,
  uid: string,
): Promise<Record<string, (number[] | null)[]>> {
  const probe: Record<string, (number[] | null)[]> = {};
  const id = spotId(0, 0);
  for (const [pan, tilt] of [
    [50, 0],
    [50, 25],
    [50, 40],
    [50, 50],
    [50, 60],
    [50, 75],
    [50, 100],
    [25, 60],
    [75, 60],
  ]) {
    await submitCommand(
      page,
      `fix ${id} int @ 100 "Pan" @ ${pan} "Tilt" @ ${tilt}`,
    );
    await page.waitForTimeout(2_500);
    probe[`pan ${pan} tilt ${tilt}`] = await beamDirections(page, [uid]);
  }
  await submitCommand(page, "clear");
  return probe;
}

/** Builds the arena rows, saves it, and captures each look with frame timing at the row end. */
test("arena rows: 100 spots in four rows", async ({
  page,
  backendSlot,
}, testInfo) => {
  const errors = collectRendererErrors(page);
  await prepareFreshBackendShowfile(backendSlot.backendPort);
  const canvas = await openLookVisualizer(page);

  await test.step("hang trusses", () => hangTrusses(page));
  const uids = await test.step("hang 100 spots", () => hangSpots(page));
  await frameStage(page, ROW_END_VIEW);
  const probe = await test.step("probe orientation", () =>
    probeOrientation(page, uids[0]));

  await test.step("store looks and save the show", async () => {
    for (const [index, [name, commands]] of Object.entries(LOOKS).entries()) {
      await submitCommand(page, "clear");
      for (const command of commands) await submitCommand(page, command);
      await submitCommand(page, `store cue 1.${index + 1}`);
      testInfo.annotations.push({
        type: "cue",
        description: `1.${index + 1} ${name}`,
      });
    }
    await submitCommand(page, "clear");
    const saved = await page.evaluate(
      async (name) =>
        (
          await (window as any).appStores.sendAndAwait({
            module: "ShowfileCommand",
            command: { type: "SaveNamedShowfile", data: name },
          })
        ).outcome.type,
      SHOW_NAME,
    );
    expect(saved).toBe("Succeeded");
    await cp(
      join(backendSlot.dataDir, `${SHOW_NAME}.nightfall-show`),
      testInfo.outputPath(`${SHOW_NAME}.nightfall-show`),
      { recursive: true },
    );
  });

  await applyLook(page, DEFAULT_HAZE);
  const timings: Record<string, FrameWindow> = {};
  const directions: Record<string, (number[] | null)[]> = {};
  for (const [name, commands] of Object.entries(LOOKS)) {
    await submitCommand(page, "clear");
    for (const command of commands) await submitCommand(page, command);
    await frameStage(page, ROW_END_VIEW);
    // Moving heads travel to position before the stills.
    await page.waitForTimeout(4_000);
    directions[name] = await beamDirections(page, [
      uids[0],
      uids[SPOTS_PER_ROW - 1],
    ]);
    await canvas.screenshot({
      path: testInfo.outputPath(`${name}-row-end.png`),
    });
    timings[name] = await sampleFrames(page, 5_000);
    await frameStage(page, BALCONY_VIEW);
    await page.waitForTimeout(800);
    await canvas.screenshot({
      path: testInfo.outputPath(`${name}-balcony.png`),
    });
  }
  await submitCommand(page, "clear");
  await writeFile(
    testInfo.outputPath("rig.json"),
    JSON.stringify({ looks: LOOKS, probe, directions }, null, 2),
  );
  await writeFile(
    testInfo.outputPath("frame-timing.json"),
    JSON.stringify(timings, null, 2),
  );
  expect(errors).toEqual([]);
});
