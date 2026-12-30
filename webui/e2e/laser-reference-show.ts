// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { Page } from "@playwright/test";
import {
  createEmptyBoard,
  createTargetElement,
} from "../features/boards/model/board-model";
import {
  createDefaultSequence,
  createShowObjectUid,
} from "../lib/sequence-factory";
import { ObjectType, TrackingFlags } from "../types";
import { expect } from "./playwright-fixtures";

const SHOW = 7711;
const RAINBOW = SHOW + 1;
const BOARD = "Laser rehearsal";

/** Submit ordinary desk commands through the embedded or native engine and surface any rejection. */
async function send(page: Page, module: string, type: string, data: unknown) {
  const result = await page.evaluate(
    (message) => (window as any).appStores.sendAndAwait(message),
    { module, command: { type, data } },
  );
  expect(
    result.outcome.type,
    JSON.stringify({ module, type, data, outcome: result.outcome }),
  ).toBe("Succeeded");
}

/** Author one absolute track, with a unique identity for every beat. */
function lane(attribute: object, targets: number[]) {
  return {
    attribute,
    absolute: {
      steps: targets.map((value) => ({
        uid: createShowObjectUid(),
        width_beats: 1,
        target: { type: "AbsolutePercent", data: { value } },
        transition: { start: 0, end: 1 },
        curve: { type: "Linear", data: {} },
      })),
    },
  };
}

/** Bind a beat-synchronized color wheel and rotation to the four projectors in patch order. */
async function storePlayback(page: Page, uids: string[], sequenceUid: string) {
  const fxUid = createShowObjectUid();
  const sequenceClip = createShowObjectUid();
  await send(page, "StepFxCommand", "Store", {
    identifiers: { id: RAINBOW, uid: fxUid, label: "Rainbow rotation" },
    selection: {
      source: {
        type: "Resolved",
        data: uids.map((fixture_uid) => ({ fixture_uid })),
      },
      clauses: [],
    },
    timing: { beat_duration: { secs: 1, nanos: 0 } },
    timebase: "Beats",
    phase: { waypoints: [0, 1] },
    direction: "Forward",
    cycle_scale: { type: "Auto" },
    lanes: [
      lane({ type: "Red" }, [1, 1, 0, 0, 0, 1]),
      lane({ type: "Green" }, [0, 1, 1, 1, 0, 0]),
      lane({ type: "Blue" }, [0, 0, 0, 1, 1, 1]),
      lane({ type: "Custom", data: { label: "ScanRotation" } }, [0, 1]),
    ],
  });
  const board = createEmptyBoard(SHOW);
  board.identifiers.label = BOARD;
  for (const [i, source] of [
    { type: "Sequence", data: sequenceUid },
    { type: "StepFx", data: fxUid },
  ].entries()) {
    const uid = i === 0 ? sequenceClip : createShowObjectUid();
    await send(page, "ClipCommand", "StoreClip", {
      identifiers: {
        id: SHOW + i,
        uid,
        label: i === 0 ? "Aerial sequence" : "Rainbow rotation",
      },
      source,
      priority: i,
      options: { auto_release: false, deactivate_on_sequence_end: false },
    });
    board.elements!.push(
      createTargetElement(
        { object_type: ObjectType.Clip, uid },
        { x: i * 9, y: 0, width: 8, height: 3 },
      ),
    );
  }
  await send(page, "BoardCommand", "StoreBoard", board);
  return sequenceClip;
}

/** Exercise manual programming, tracked cues, live release and beat-aligned Board playback
 * using a disposable show with exactly four contiguous virtual laser fixture IDs. */
export async function verifyReferenceShow(page: Page) {
  const rig = await page.evaluate(() =>
    (Object.values((window as any).appStores.fixtures.get()) as any[])
      .filter((f) => f.model === "Virtual Laser")
      .map((f) => ({
        id: Number(f.identifiers.id),
        uid: String(f.identifiers.uid),
      }))
      .sort((a, b) => a.id - b.id),
  );
  expect(rig).toHaveLength(4);
  const start = rig[0].id;
  expect(rig.map((f) => f.id)).toEqual([
    start,
    start + 1,
    start + 2,
    start + 3,
  ]);
  const uids = rig.map((f) => f.uid);
  /** Observe merged parameter output, including live FX and intensity masters. */
  const output = () =>
    page.evaluate((uids) => {
      const rows = (window as any).appStores.parameters.get();
      return uids.map((uid) => rows.get(uid)?.raw as Record<string, number>);
    }, uids);
  /** Wait for each command to finish even when it repeats an earlier console entry. */
  const run = (command: string) => send(page, "EngineCommand", "Eval", command);
  const sequence = createDefaultSequence({
    id: SHOW,
    label: "Aerial sequence",
  });
  // Keep color and geometry tracking while each cue owns its own dimmer values.
  sequence.tracking_mode = { type: "Flags", data: TrackingFlags.LTP };
  await send(page, "CueCommand", "StoreSequence", sequence);
  await run("clear values");
  await run(`fix ${start}>${start + 3}`);
  await run(`store group ${SHOW}`);
  await run("red @ 0 green @ 0 blue @ 100");
  await run(`store blueprint ${SHOW} filter color`);
  await run("clear values");
  await run(`group ${SHOW} color @ bp ${SHOW}`);
  await run(
    `group ${SHOW} @ 100 LayerMode @ 0 Pattern @ 0 zoom @ 50 ScanX @ 50`,
  );
  await run(`store cue ${SHOW}.1`);
  await run("clear values");
  await run(`fix ${start} @ 100 ScanX @ 75`);
  await run(`fix ${start + 3} @ 100 ScanX @ 25`);
  await run(`fix ${start + 1}>${start + 2} @ 0`);
  await run(`store cue ${SHOW}.2`);
  await run("clear values");
  await run(`group ${SHOW} @ 100 ScanX @ 50`);
  for (const [index, fixture] of rig.entries()) {
    await run(`fix ${fixture.id} zoom @ ${20 * (index + 1)} fade ${index + 1}`);
  }
  await run(`store cue ${SHOW}.3`);
  await run("clear values");
  await run(`group ${SHOW} @ 100 Pattern @ 70 zoom @ 50`);
  await run(`store cue ${SHOW}.4`);
  await run("clear values");
  // Desk store defaults to FollowPrevious. The Board operator should advance each cue.
  const sequenceUid = sequence.identifiers.uid;
  await expect
    .poll(() =>
      page.evaluate(
        (uid) => (window as any).appStores.sequences.get()[uid]?.steps.length,
        sequenceUid,
      ),
    )
    .toBe(4);
  const steps = await page.evaluate((uid) => {
    const stores = (window as any).appStores;
    return stores.sequences
      .get()
      [uid].steps.map((id: string) => stores.cues.get()[id]);
  }, sequenceUid);
  for (const cue of steps) {
    await send(page, "CueCommand", "StoreCue", {
      ...cue,
      trigger: { type: "Manual" },
    });
  }
  const sequenceClip = await storePlayback(
    page,
    uids,
    sequence.identifiers.uid,
  );
  const group = await page.evaluate(
    (id) =>
      (Object.values((window as any).appStores.groups.get()) as any[]).find(
        (g) => g.identifiers.id === id,
      ).identifiers.uid,
    SHOW,
  );
  await send(page, "MasterCommand", "StoreMaster", {
    identifiers: {
      id: SHOW,
      uid: createShowObjectUid(),
      label: "Laser intensity",
    },
    kind: "InhibitiveIntensity",
    target: { type: "Fixtures", data: { type: "Group", data: group } },
    mode: { type: "AlwaysOn" },
    level_percent: 100,
  });
  const switcher = page.getByRole("group", { name: "Layout switcher" });
  const previous = await switcher
    .locator('.nf-layout-slot-trigger[aria-pressed="true"]')
    .getAttribute("aria-label");
  await switcher.getByRole("button", { name: `Board: ${BOARD}` }).click();
  const workspace = page.locator("[data-board-workspace]");
  const launch = workspace.locator('[data-board-button="Aerial sequence"]');
  const rainbow = workspace.locator('[data-board-button="Rainbow rotation"]');
  await expect(launch).toBeVisible();
  await send(page, "TempoCommand", "SetBpm", 30);
  await send(page, "TempoCommand", "SetLaunchQuantize", "Bar");
  // Avoid the 0.05-beat grace period immediately after a downbeat.
  await page.waitForFunction(() => {
    const { beat_position, bar_origin, beats_per_bar } = (
      window as any
    ).appStores.showTempo.get().snapshot;
    const offset =
      (((beat_position - bar_origin) % beats_per_bar) + beats_per_bar) %
      beats_per_bar;
    return offset > 0.2 && offset < 1.5;
  });
  await launch.click();
  await expect(launch).toHaveAttribute("data-launch-armed", "Start");
  await expect(launch).toHaveAttribute("aria-pressed", "true", {
    timeout: 20000,
  });
  await send(page, "TempoCommand", "SetLaunchQuantize", "Off");
  await expect
    .poll(async () =>
      (await output()).every(
        (row) =>
          row.Intensity > 0 &&
          row.Blue > 0 &&
          !row.Green &&
          !row.Red &&
          !row.Pattern,
      ),
    )
    .toBe(true);
  const full = (await output())[0].Intensity;
  await send(page, "MasterCommand", "SetMasterLevel", {
    id: SHOW,
    level_percent: 50,
  });
  await expect
    .poll(async () =>
      (await output()).every(
        (row) => Math.abs(row.Intensity / full - 0.5) < 0.02,
      ),
    )
    .toBe(true);
  await send(page, "MasterCommand", "SetMasterLevel", {
    id: SHOW,
    level_percent: 100,
  });
  await run(`fix ${start} Pattern @ 40`);
  await expect.poll(async () => (await output())[0].Pattern).toBeGreaterThan(0);
  await run("clear values");
  await expect.poll(async () => (await output())[0].Pattern).toBe(0);
  await run(`clip ${SHOW} go`);
  await expect
    .poll(async () => (await output()).map((row) => row.Intensity > 0))
    .toEqual([true, false, false, true]);
  const pair = await output();
  expect(pair[0].ScanX).toBeGreaterThan(pair[3].ScanX);
  await run(`clip ${SHOW} go`);
  await expect
    .poll(async () => new Set((await output()).map((row) => row.Zoom)).size)
    .toBeGreaterThan(1);
  await run(`clip ${SHOW} go`);
  await expect
    .poll(async () =>
      (await output()).every((row) => row.Pattern > 0 && row.Intensity > 0),
    )
    .toBe(true);
  await rainbow.click();
  await expect
    .poll(async () => {
      const rows = await output();
      return (
        new Set(rows.map((row) => [row.Red, row.Green, row.Blue].join(",")))
          .size === 4 && rows.some((row) => row.ScanRotation > 0)
      );
    })
    .toBe(true);
  await send(page, "TempoCommand", "SetBpm", 120);
  await rainbow.click();
  await launch.click();
  await expect
    .poll(async () => (await output()).every((row) => !row.Intensity))
    .toBe(true);
  // A fresh launch must resume from the blue fan without retained rainbow values.
  await launch.click();
  await expect
    .poll(async () =>
      (await output()).every(
        (row) =>
          row.Intensity > 0 &&
          row.Blue > 0 &&
          !row.Green &&
          !row.Red &&
          !row.Pattern,
      ),
    )
    .toBe(true);
  await launch.click();
  await expect
    .poll(async () => (await output()).every((row) => !row.Intensity))
    .toBe(true);
  await switcher.getByRole("button", { name: previous!, exact: true }).click();
  await expect(workspace).toHaveCount(0);
  await verifyTimeline(page, sequenceClip, uids);
}

/** Seek the sequence on paused timecode and compare the same logical instant twice. */
async function verifyTimeline(page: Page, clip: string, uids: string[]) {
  const timecode = createShowObjectUid();
  await send(page, "TimecodeCommand", "StoreTimecode", {
    identifiers: { id: SHOW, uid: timecode, label: "Laser clock" },
    rate: "Fps30",
    source: "Internal",
  });
  await send(page, "TimelineCommand", "StoreTimeline", {
    identifiers: {
      id: SHOW,
      uid: createShowObjectUid(),
      label: "Laser rehearsal",
    },
    timecode_uid: timecode,
    timecode_start: { secs: 0, nanos: 0 },
    trigger_mode: "FollowTimecode",
    audio_path: "",
    audio_enabled: false,
    markers: [],
    regions: [],
    bpm: 120,
    beats_per_bar: 4,
    use_beat_grid: false,
    lookahead: "disabled",
    scroll_mode: "free",
    tracks: [
      {
        id: "aerial",
        label: "Aerial sequence",
        muted: false,
        solo: false,
        automation_lanes: [],
        actions: [1, 30].map((secs, index) => ({
          id: `aerial-${secs}`,
          label: index ? "Stop" : "Start",
          position: { secs, nanos: 0 },
          duration: { secs: 0, nanos: 0 },
          action: {
            id: index ? "clip.stop" : "clip.start",
            arguments: { clip },
          },
        })),
      },
    ],
  });
  /** Read the clock and controls transmitted to both workers. */
  const sample = () =>
    page.evaluate((uids) => {
      const frame = (window as any).appStores.laserPreview()?.frame;
      return uids.map((uid) => frame?.projectors[uid]);
    }, uids);
  /** Position is relative to clip start at one second. */
  const seek = async (secs: number) => {
    await send(page, "TimecodeCommand", "SeekTimecode", {
      id: SHOW,
      position: { secs, nanos: 0 },
    });
    await expect.poll(sample, { timeout: 15000 }).toMatchObject(
      uids.map(() => ({
        ShowTimeMs: (secs - 1) * 1000,
        Pattern: 0,
        Blue: 1,
        Intensity: 1,
      })),
    );
  };
  await send(page, "TimelineCommand", "PlayTimeline", SHOW);
  try {
    await expect
      .poll(async () => (await sample()).every((row) => row?.Intensity > 0))
      .toBe(true);
    await send(page, "TimelineCommand", "PauseTimeline", SHOW);
    await seek(3);
    const first = await sample();
    await seek(7);
    await seek(3);
    expect(await sample()).toEqual(first);
  } finally {
    await send(page, "TimelineCommand", "StopTimeline", SHOW);
  }
}
