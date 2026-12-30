// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { type LaserAssets, type LaserFrame, virtualCycle } from "./laser-frame";
import { loadWasmBridge, type WasmBridgeModule } from "./wasm-module";

let assets: LaserAssets | undefined;
const sinks = new Map<
  string,
  InstanceType<WasmBridgeModule["VirtualLaserDac"]>
>();
let offset = Infinity;
const ready = loadWasmBridge();
void ready.then(
  () => self.postMessage({ ready: true }),
  () => self.postMessage({ failed: true }),
);

/** Cancel old cycles across revisions. A cue change cannot clear a latched fault. */
function changeRevision(frame: LaserFrame) {
  for (const [uid, dac] of sinks) {
    if (frame.projectors[uid] && !dac.poll(performance.now() - offset))
      continue;
    dac.free();
    sinks.delete(uid);
  }
}

/** Poll even when the sender is stalled. Expiry latches until a new simulation session. */
setInterval(() => {
  for (const [uid, sink] of sinks) {
    if (!sink.poll(performance.now() - offset))
      self.postMessage({ uid, count: -1, generation: assets?.generation });
  }
}, 100);

/** The sender waits for acknowledgement and replaces unsent frames during overload. */
self.onmessage = async (
  event: MessageEvent<{ assets?: LaserAssets; frame: LaserFrame }>,
) => {
  const { frame } = event.data;
  try {
    const { VirtualLaserDac } = await ready;
    if (event.data.assets) {
      changeRevision(frame);
      assets = event.data.assets;
    }
    if (!assets || assets.generation !== frame.generation) return;
    // A remote monotonic epoch is arbitrary. Estimate the minimum one-way clock offset.
    if (frame.epochMs === undefined) return;
    offset = Math.min(offset, frame.epochMs - performance.timeOrigin);
    for (const uid of Object.keys(frame.projectors)) {
      let sink = sinks.get(uid);
      if (!sink) {
        sink = new VirtualLaserDac(frame.published_ms);
        sinks.set(uid, sink);
      }
      const samples = virtualCycle(frame, uid, assets.library);
      if (!samples) {
        // Cancel the prior cycle before reporting a rejected creative stack.
        sink.submit(
          frame.published_ms,
          performance.now() - offset,
          new Float32Array(),
        );
        self.postMessage({ uid, count: -1, generation: frame.generation });
        continue;
      }
      const count = sink.submit(
        frame.published_ms,
        performance.now() - offset,
        samples,
      );
      self.postMessage({ uid, count, generation: frame.generation });
    }
  } finally {
    self.postMessage({ done: true });
  }
};
