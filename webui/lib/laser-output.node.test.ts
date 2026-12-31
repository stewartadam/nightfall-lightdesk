// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import {
  acceptLaserAssets,
  acceptLaserFrame,
  blackoutLasers,
  laserBlackout,
  laserPreview,
  resetSimulation,
  stopVirtualLasers,
  virtualLaserCounts,
} from "./laser-output";

/** Capture queued messages without processing them, including acknowledgements sent after termination. */
class DelayedWorker {
  static instances: DelayedWorker[] = [];
  messages: unknown[] = [];
  stopped = false;
  onmessage?: (event: { data: unknown }) => void;
  /** Save the session so the test can inject delayed feedback. */
  constructor() {
    DelayedWorker.instances.push(this);
  }
  /** Simulate a consumer that waits indefinitely before acknowledging. */
  postMessage(message: unknown) {
    this.messages.push(message);
  }
  /** Termination must succeed with a full in-flight slot. */
  terminate() {
    this.stopped = true;
  }
  /** Deliver a previously buffered event, even after termination. */
  emit(data: unknown) {
    this.onmessage?.({ data });
  }
}

/** The renderer and simulated DAC cannot recover by replaying pre-reset publications. */
test("blackout bypasses both queue slots and rejects late acknowledgements", () => {
  const original = globalThis.Worker;
  globalThis.Worker = DelayedWorker as unknown as typeof Worker;
  const start = performance.timeOrigin + performance.now() - 100;
  /** Stamp each source before delivery, including deliberately delayed frames. */
  function publish(seq: number, ms = seq) {
    acceptLaserFrame(
      {
        generation: 1,
        seq,
        published_ms: ms,
        projectors: { fixture: { Intensity: 1 } },
      },
      start + ms,
    );
  }
  try {
    acceptLaserAssets({
      generation: 1,
      library: { patterns: [], projectors: [] },
    });
    publish(1);
    const old = DelayedWorker.instances[0];
    old.emit({ ready: true });
    publish(2);
    publish(3);
    assert.equal(old.messages.length, 1);
    blackoutLasers();
    assert.equal(old.stopped, true);
    assert.equal(laserPreview(), undefined);
    publish(4);
    assert.equal(laserBlackout.get(), true);
    resetSimulation();
    publish(5);
    assert.equal(laserPreview(), undefined);
    const fresh = performance.timeOrigin + performance.now() - start + 1;
    publish(6, fresh);
    const current = DelayedWorker.instances[1];
    assert.ok(current);
    current.emit({ ready: true });
    publish(7, fresh + 20);
    old.emit({ done: true });
    old.emit({ generation: 1, uid: "fixture", count: 500 });
    assert.equal(virtualLaserCounts.get().fixture, undefined);
    assert.equal(current.messages.length, 1);
    const now = performance.now() + 501;
    Object.defineProperty(performance, "now", {
      configurable: true,
      value: () => now,
    });
    try {
      current.emit({ done: true });
      assert.equal(laserBlackout.get(), true);
      assert.equal(laserPreview(), undefined);
    } finally {
      Reflect.deleteProperty(performance, "now");
      resetSimulation();
    }
    stopVirtualLasers();
    current.emit({ done: true });
    assert.ok(current.stopped);
    assert.equal(laserPreview(), undefined);
  } finally {
    stopVirtualLasers();
    globalThis.Worker = original;
  }
});
