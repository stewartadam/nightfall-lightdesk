// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { gunzipSync, gzipSync, strFromU8, strToU8 } from "fflate";

/** Double the patch with deterministic, untargeted copies while retaining the original playback. */
export function runtimeFixture(raw, size) {
  const snapshot = JSON.parse(strFromU8(gunzipSync(new Uint8Array(raw))));
  if (size === "large") {
    const extra = snapshot.fixtures.map((fixture, i) => ({
      ...fixture,
      identifiers: {
        ...fixture.identifiers,
        id: fixture.identifiers.id + 10000,
        uid: "f".repeat(24) + i.toString(16).padStart(8, "0"),
      },
    }));
    snapshot.fixtures.push(...extra);
  }
  const selections = snapshot.groups.slice(0, 2).map(({ selection }) => ({
    ...selection,
    source: { type: "Resolved", data: selection.source.data.slice(0, 40) },
  }));
  const assertion = snapshot.cues.find((c) => c.identifiers.label === "cue 1")
    .instructions[0].cue_instruction;
  return {
    bytes:
      size === "large"
        ? gzipSync(strToU8(JSON.stringify(snapshot)), { mtime: 0 })
        : raw,
    fixtures: snapshot.fixtures.length,
    elements: snapshot.fixtures.reduce((sum, f) => sum + f.elements.length, 0),
    selections,
    assertion,
  };
}

/** Keep the raw series and nearest-rank p95 alongside the conventional median. */
function summarize(samples) {
  const sorted = [...samples].sort((a, b) => a - b);
  const mid = sorted.length / 2;
  return {
    samples,
    median: (sorted[mid - 1] + sorted[mid]) / 2,
    p95: sorted[Math.ceil(sorted.length * 0.95) - 1],
  };
}

/** Count parameter deltas outside the timer in each adapter's native output format. */
function countDeltas(bytes) {
  if (Array.isArray(bytes))
    return bytes.filter((frame) => frame[0] === 2).length;
  let count = 0;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  for (let i = 0; i < bytes.length; ) {
    const length = view.getUint32(i, true);
    if (!length || i + 4 + length > bytes.length)
      throw Error("Invalid frame length");
    if (bytes[i + 4] === 2) count++;
    i += length + 4;
  }
  return count;
}

/** Time guest updates, output copies and actual tracked commands separately from show setup. */
export async function benchmark(engine, session, command, fixture, guard) {
  const delta = 1000 / 60;
  const pagesStart = await engine.pages();
  /** Advance at a fixed simulated 60 Hz and include copying publications into the worker. */
  async function frames(advance, markCue = false) {
    const samples = [];
    const ticks = [];
    let deltas = 0;
    const check = guard();
    for (let i = 0; i < 168; i++) {
      if (markCue && i === 8) performance.mark("probe-start/runtime/cue");
      // Keep moving through the four one-second fades. Exclude Go command time.
      if (advance && i > 8 && (i - 8) % 40 === 0) await advance();
      const start = performance.now();
      const applied = await engine.tick(session, delta);
      const updated = performance.now();
      const output = await engine.drain(session);
      const end = performance.now();
      if (applied !== delta) throw Error("Tick delta mismatch");
      if (i >= 8) {
        ticks.push(updated - start);
        samples.push(end - start);
        deltas += countDeltas(output);
      }
    }
    if (markCue) performance.mark("probe-end/runtime/cue");
    check();
    return {
      ...summarize(samples),
      ticks: summarize(ticks),
      deltas,
      hz: (1000 * samples.length) / samples.reduce((sum, t) => sum + t, 0),
      overBudget: samples.filter((t) => t > delta).length,
    };
  }
  /** Always stop the active clip before switching to another workload. */
  async function play(id, markCue = false) {
    const ref = { type: "Single", data: id };
    await command("ClipCommand", "StartClip", ref);
    try {
      return await frames(
        id === 1 ? () => command("ClipCommand", "GoClip", ref) : undefined,
        markCue,
      );
    } finally {
      await command("ClipCommand", "StopClip", ref);
      // Settle release fades before the next measurement.
      for (let i = 0; i < 120; i++) {
        await engine.tick(session, delta);
        await engine.drain(session);
      }
    }
  }
  /** Measure time until the engine reports success for each distinct selection or level. */
  async function interactions(type, makeData) {
    const samples = [];
    const check = guard();
    for (let i = 0; i < 44; i++) {
      const data = makeData(i);
      const start = performance.now();
      await command("ProgrammerCommand", type, data);
      const ms = performance.now() - start;
      if (i >= 4) samples.push(ms);
    }
    check();
    return summarize(samples);
  }
  // Exercise the hot paths before collecting results, including all four cue transitions.
  await frames();
  await play(1);
  await play(33);
  const idle = await frames();
  const cue = await play(1, true);
  const fx = await play(33);
  const selection = await interactions(
    "SetProgrammerSpatialSelection",
    (i) => fixture.selections[i % 2],
  );
  const programmer = await interactions(
    "AddProgrammerInstructionWithActiveSelection",
    (i) => ({
      ...fixture.assertion,
      values: {
        Red: {
          type: "Inline",
          data: { type: "AbsolutePercent", data: { value: (i + 1) / 44 } },
        },
      },
    }),
  );
  return {
    fixtures: fixture.fixtures,
    elements: fixture.elements,
    pagesStart,
    pagesEnd: await engine.pages(),
    idle,
    cue,
    fx,
    selection,
    programmer,
  };
}
