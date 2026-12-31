// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { type LaserAssets, type LaserFrame, virtualCycle } from "./laser-frame";
import { mapZone } from "./laser-zones";
import { loadWasmBridge, type WasmBridgeModule } from "./wasm-module";

interface Sink {
  dac: InstanceType<WasmBridgeModule["VirtualLaserDac"]>;
  reason?: string;
  seq: number;
  published: number;
}

let assets: LaserAssets | undefined;
const sinks = new Map<string, Sink>();
let offset = Infinity;
const ready = loadWasmBridge();
void ready.then(
  () => self.postMessage({ ready: true }),
  () => self.postMessage({ failed: true }),
);

/** Report the source age at acknowledgement separately from the configured scan rate. */
function report(
  uid: string,
  sink: Sink,
  count: number,
  masked = 0,
  reason = "",
) {
  self.postMessage({
    uid,
    count,
    masked,
    reason: sink.reason ?? reason,
    seq: sink.seq,
    latency: Math.max(0, performance.now() - offset - sink.published),
    generation: assets?.generation,
  });
}

/** A fault is sticky across cue changes. Never leave a previous scan queued on rejection. */
function reject(uid: string, sink: Sink, reason: string) {
  sink.reason ??= reason;
  sink.dac.blackout();
  report(uid, sink, -1);
}

/** Check even when the producer stalls. Never advance source time on a retry. */
setInterval(() => {
  for (const [uid, sink] of sinks) {
    if (!sink.reason && !sink.dac.poll(performance.now() - offset))
      reject(uid, sink, "Source expired");
  }
}, 50);

/** Replace the simulated queue on every revision without clearing faulted projectors. */
function changeRevision(frame: LaserFrame) {
  for (const [uid, sink] of sinks) {
    if (
      frame.projectors[uid] &&
      (sink.reason || !sink.dac.poll(performance.now() - offset))
    ) {
      sink.reason ??= "Source expired";
      continue;
    }
    sink.dac.free();
    sinks.delete(uid);
  }
}

/** Check the entire transformed path before releasing a single cycle to the sink. */
function submit(
  frame: LaserFrame,
  uid: string,
  sink: Sink,
  snapshot: LaserAssets,
) {
  if (sink.reason) {
    report(uid, sink, -1);
    return;
  }
  sink.seq = frame.seq;
  sink.published = frame.published_ms;
  try {
    const source = virtualCycle(frame, uid, snapshot.library);
    if (!source) return reject(uid, sink, "Invalid scan or layer budget");
    const zone = frame.configurations?.[uid]?.zone;
    const { samples, masked } = zone
      ? mapZone(source, zone)
      : { samples: source, masked: 0 };
    const now = performance.now() - offset;
    if (now - frame.published_ms >= 500)
      return reject(uid, sink, "Source expired");
    const count = sink.dac.submit(frame.published_ms, now, samples);
    if (count < 0)
      return reject(
        uid,
        sink,
        sink.dac.fault_reason() || "Invalid motion or timing",
      );
    const dark = !samples.some((value, i) => i % 3 === 2 && value === 0);
    report(
      uid,
      sink,
      dark ? 0 : count,
      masked,
      dark ? (masked ? "Fully masked" : "Dark cue") : "Playing",
    );
  } catch (error) {
    reject(
      uid,
      sink,
      error instanceof Error ? error.message : "Invalid calibration or scan",
    );
  }
}

/** Acknowledge only after every projector has either accepted a cycle or been inhibited. */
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
    if (
      !assets ||
      assets.generation !== frame.generation ||
      frame.epochMs === undefined
    ) {
      self.postMessage({ failed: true });
      return;
    }
    offset = Math.min(offset, frame.epochMs - performance.timeOrigin);
    for (const uid of Object.keys(frame.projectors)) {
      let sink = sinks.get(uid);
      if (!sink) {
        sink = {
          dac: new VirtualLaserDac(frame.published_ms),
          seq: frame.seq,
          published: frame.published_ms,
        };
        sinks.set(uid, sink);
      }
      submit(frame, uid, sink, assets);
    }
  } finally {
    self.postMessage({ done: true });
  }
};
