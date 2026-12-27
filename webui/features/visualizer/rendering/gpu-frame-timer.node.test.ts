// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import {
  InspectorBase,
  PerspectiveCamera,
  RenderTarget,
  Scene,
} from "three/webgpu";
import {
  GpuFrameTimer,
  type GpuTimerResult,
  type InspectorGpuFrame,
  MAX_READBACK_RETRIES,
  READBACK_RETRY_BASE_MS,
  readInspectorGpuSample,
  sumPassTimes,
  type TimestampRenderer,
} from "./gpu-frame-timer";

/** Pending or unsupported inspector frames must not turn into zero-cost GPU measurements. */
test("inspector timing reuses the latest fully resolved frame", () => {
  const completed: InspectorGpuFrame = {
    frameId: 1,
    gpuSpanTime: 4.5,
    renders: [{}],
    computes: [],
  };
  const pending: InspectorGpuFrame = {
    ...completed,
    frameId: 2,
    gpuSpanTime: undefined,
  };
  const idle: InspectorGpuFrame = {
    frameId: 3,
    gpuSpanTime: 0,
    renders: [],
    computes: [],
  };
  assert.deepEqual(readInspectorGpuSample([completed, pending, idle]), {
    id: 1,
    milliseconds: 4.5,
  });
  assert.equal(readInspectorGpuSample([pending]), undefined);
  assert.equal(readInspectorGpuSample([idle]), undefined);
  assert.equal(
    readInspectorGpuSample([{ ...completed, gpuSpanTime: Number.NaN }]),
    undefined,
  );
  assert.equal(
    readInspectorGpuSample([
      { ...completed, renders: [{ gpuNotAvailable: true }] },
    ]),
    null,
  );
});

/** A timer the fake backend has started, with the time its passes are reported to take. */
interface FakeTimer {
  ended: boolean;
  settle?: (result: GpuTimerResult | null) => void;
}

/**
 * Stands in for three's backend timers. Ended timers stay unresolved until
 * `settle`, the way real queries stay unresolved until they are read back.
 */
class FakeBackend {
  supported = true;
  /** Timers begun, including the per-pass ones. */
  begun = 0;
  /** Readbacks requested by the timer under test. */
  resolves = 0;
  private readonly ended: FakeTimer[] = [];

  /** Starts a timer, or reports that timestamp queries are missing. */
  beginTimer(): object | null {
    if (!this.supported) return null;
    this.begun++;
    return { ended: false } satisfies FakeTimer;
  }

  /** Ends a timer and leaves its result waiting for `settle`. */
  endTimer(timer: object | null): Promise<GpuTimerResult | null> {
    const fake = timer as FakeTimer;
    fake.ended = true;
    this.ended.push(fake);
    return new Promise((resolve) => {
      fake.settle = resolve;
    });
  }

  /** Counts readback requests. */
  resolveTimestamps(): void {
    this.resolves++;
  }

  /**
   * Reads back every ended timer, oldest first, with the results given in
   * that order. The last result repeats, and `null` reports lost queries.
   */
  settle(...results: (GpuTimerResult | number | null)[]): void {
    this.ended.splice(0).forEach((timer, index) => {
      const result = results[Math.min(index, results.length - 1)] ?? null;
      timer.settle?.(
        typeof result === "number"
          ? { start: null, end: null, delta: result }
          : result,
      );
    });
  }
}

/** Builds a renderer around a fake backend, with three's default inspector. */
function fakeRenderer(): TimestampRenderer & { backend: FakeBackend } {
  return { backend: new FakeBackend(), inspector: new InspectorBase() };
}

/** Drains the timer's completion and cleanup microtasks. */
async function flush(): Promise<void> {
  await new Promise<void>((resolve) => setImmediate(resolve));
}

/** Fast readbacks must not turn instrumentation into per-frame GPU buffer mapping. */
test("GPU timing samples at a bounded rate without catching up missed samples", async () => {
  const renderer = fakeRenderer();
  const timer = new GpuFrameTimer();
  for (const time of [0, 16, 32, 48, 64, 80, 96, 100, 116, 1000, 1016]) {
    timer.begin(renderer, time);
    timer.end(renderer);
    renderer.backend.settle(3);
    await flush();
  }
  assert.equal(renderer.backend.begun, 3);
  assert.deepEqual(timer.sample, { id: 3, milliseconds: 3 });
  timer.dispose();
});

/** A frame's time is the span three measures across its passes, not a sum of per-pass times. */
test("GPU timing reports the frame timer's span and starts its readback at once", async () => {
  const renderer = fakeRenderer();
  const timer = new GpuFrameTimer(0);
  timer.begin(renderer);
  timer.end(renderer);
  assert.equal(renderer.backend.resolves, 1);
  renderer.backend.settle({ start: 100, end: 107.5, delta: 7.5 });
  await flush();
  assert.deepEqual(timer.sample, { id: 1, milliseconds: 7.5 });
  timer.dispose();
});

/** Named passes survive asynchronous readback, and a nested pass is not counted in its parent too. */
test("GPU timing groups named passes by their own time", async () => {
  const renderer = fakeRenderer();
  const timer = new GpuFrameTimer(0);
  const sceneTarget = new RenderTarget();
  sceneTarget.texture.name = "scene";
  const shadowTarget = new RenderTarget();
  shadowTarget.texture.name = "shadow";
  const scene = new Scene();
  const camera = new PerspectiveCamera();
  for (let frame = 1; frame <= 3; frame++) {
    timer.begin(renderer);
    const inspector = renderer.inspector!;
    inspector.beginRender(`r:1:f${frame}`, scene, camera, sceneTarget);
    inspector.beginRender(`r:2:f${frame}`, scene, camera, shadowTarget);
    inspector.finishRender(`r:2:f${frame}`);
    inspector.finishRender(`r:1:f${frame}`);
    inspector.beginRender(`r:3:f${frame}`, scene, camera, sceneTarget);
    inspector.finishRender(`r:3:f${frame}`);
    timer.end(renderer);
    // An intervening animation tick must not disturb the pending sample.
    timer.begin(renderer);
    timer.end(renderer);
    // Timers end innermost first: the shadow, the scene around it, the second scene pass, the frame.
    renderer.backend.settle(
      { start: 0, end: 2, delta: 2 },
      { start: 0, end: 5, delta: 5 },
      { start: 5, end: 6, delta: 1 },
      { start: 0, end: 6, delta: 6 },
    );
    await flush();
    assert.deepEqual(timer.sample, {
      id: frame,
      milliseconds: 6,
      passes: { scene: 4, shadow: 2 },
    });
  }
  // Each sampled frame times itself and its three passes, and nothing between samples.
  assert.equal(renderer.backend.begun, 12);
  timer.dispose();
  sceneTarget.dispose();
  shadowTarget.dispose();
});

/** A pass left open by a failed render must not keep its timer, and the backend's queries, alive. */
test("GPU timing ends passes that a failed render left open", async () => {
  const renderer = fakeRenderer();
  const timer = new GpuFrameTimer(0);
  const scene = new Scene();
  scene.name = "stage";
  const unnamedTarget = new RenderTarget();
  timer.begin(renderer);
  renderer.inspector!.beginRender(
    "r:1:f1",
    scene,
    new PerspectiveCamera(),
    unnamedTarget,
  );
  timer.end(renderer);
  renderer.backend.settle(4);
  await flush();
  assert.deepEqual(timer.sample, {
    id: 1,
    milliseconds: 4,
    passes: { stage: 4 },
  });
  timer.dispose();
  unnamedTarget.dispose();
});

/** Overlapping spans on a tile-based GPU and WebGL's elapsed-only timers both add up to the frame. */
test("pass times count overlapping and nested GPU work once", () => {
  assert.deepEqual(
    sumPassTimes([
      { label: "scene", result: { start: 0, end: 6, delta: 6 } },
      { label: "bloom", result: { start: 4, end: 9, delta: 5 } },
      { label: "lost", result: null },
    ]),
    { scene: 6, bloom: 3 },
  );
  assert.deepEqual(
    sumPassTimes([
      { label: "scene", result: { start: null, end: null, delta: 7 } },
      {
        label: "shadow",
        parent: 0,
        result: { start: null, end: null, delta: 2 },
      },
      {
        label: "shadow",
        parent: 0,
        result: { start: null, end: null, delta: 1 },
      },
    ]),
    { scene: 4, shadow: 3 },
  );
  assert.equal(sumPassTimes([{ label: "lost", result: null }]), undefined);
});

/** A delayed GPU readback must never multiply pending queries or stall frame submission. */
test("GPU samples remain bounded while the GPU is busy", async () => {
  const renderer = fakeRenderer();
  const timer = new GpuFrameTimer(0);
  timer.begin(renderer);
  timer.end(renderer);
  for (let i = 0; i < 100; i++) {
    timer.begin(renderer);
    timer.end(renderer);
  }
  assert.equal(renderer.backend.begun, 1);
  // Each later frame asks for the pending readback again instead of timing itself.
  assert.equal(renderer.backend.resolves, 101);
  assert.equal(timer.sample, undefined);
  renderer.backend.settle(4.5);
  await flush();
  assert.deepEqual(timer.sample, { id: 1, milliseconds: 4.5 });
  timer.begin(renderer);
  timer.end(renderer);
  assert.equal(renderer.backend.begun, 2);
  timer.dispose();
  renderer.backend.settle(7);
  await flush();
  assert.equal(timer.sample, undefined);
  timer.begin(renderer);
  assert.equal(renderer.backend.begun, 2);
});

/** A device without timestamp queries reports unavailable timing and is probed again later. */
test("GPU timing tolerates unavailable queries", async () => {
  const renderer = fakeRenderer();
  renderer.backend.supported = false;
  const timer = new GpuFrameTimer(0);
  assert.equal(timer.available, true);
  timer.begin(renderer);
  timer.end(renderer);
  assert.equal(timer.available, false);
  assert.equal(timer.reading, null);
  assert.equal(renderer.backend.resolves, 0);
  renderer.backend.supported = true;
  timer.begin(renderer);
  timer.end(renderer);
  renderer.backend.settle(2);
  await flush();
  assert.equal(timer.available, true);
  assert.deepEqual(timer.sample, { id: 1, milliseconds: 2 });
  timer.dispose();
});

/** Lost queries back off exponentially, recover on success, and give up after the retry budget. */
test("GPU timing retries lost readback with bounded backoff", async () => {
  const renderer = fakeRenderer();
  let failing = true;
  /** Runs one sampled frame at a synthetic time and reads its queries back. */
  const frame = async (now: number) => {
    timer.begin(renderer, now);
    timer.end(renderer);
    renderer.backend.settle(failing ? null : 2);
    await flush();
  };
  const timer = new GpuFrameTimer(0);
  assert.equal(timer.available, true);
  await frame(0);
  assert.equal(renderer.backend.begun, 1);
  assert.equal(timer.available, false);

  // The first retry waits the base delay, measured from the next frame's clock.
  await frame(10);
  await frame(10 + READBACK_RETRY_BASE_MS - 1);
  assert.equal(renderer.backend.begun, 1);
  await frame(10 + READBACK_RETRY_BASE_MS);
  assert.equal(renderer.backend.begun, 2);

  // A success restores availability and normal sampling cadence.
  failing = false;
  let now = 20_000;
  await frame(now);
  await frame(now + 2 * READBACK_RETRY_BASE_MS);
  assert.equal(renderer.backend.begun, 3);
  assert.equal(timer.available, true);
  assert.deepEqual(timer.sample, { id: 1, milliseconds: 2 });

  // Persistent failure exhausts the retry budget and stops sampling for good.
  failing = true;
  now = 100_000;
  for (let attempt = 0; attempt <= MAX_READBACK_RETRIES + 2; attempt++) {
    await frame(now);
    now += 60_000;
    await frame(now);
  }
  assert.equal(renderer.backend.begun, 3 + MAX_READBACK_RETRIES + 1);
  assert.equal(timer.sample, undefined);
  assert.equal(timer.available, false);
  timer.dispose();
});
