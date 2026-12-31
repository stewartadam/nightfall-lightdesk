// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { atom } from "nanostores";
import {
  type Calibration,
  calibrationError,
  calibrationHistory,
  calibrationKey,
} from "./laser-calibration";
import type { LaserAssets, LaserFrame } from "./laser-frame";
import { getLogger } from "./logger";

const log = getLogger(import.meta.url);
export const virtualLaserCounts = atom<Record<string, number>>({});
export const laserHealth = atom<
  Record<
    string,
    { reason: string; masked: number; seq: number; latency: number }
  >
>({});
export const laserInhibition = atom(calibrationError ?? "");
export const laserBlackout = atom(!!calibrationError);
let configurations: Record<string, Calibration> = Object.fromEntries(
  calibrationHistory.get().map((c) => [c.uid, c]),
);
/** Keep changes of state only, avoiding per-frame logging. */
export const laserEvents = atom<
  { uid: string; at: number; revision: number; seq: number; reason: string }[]
>([]);
let storageChanged = false;
/** Preserve the affected revision even when resetting clears the live readout. */
function record(reason: string, uid = "", seq = lastSeq ?? 0) {
  laserEvents.set([
    {
      uid,
      seq,
      reason,
      at: Date.now(),
      revision: configurations[uid]?.revision ?? 0,
    },
    ...laserEvents.get().slice(0, 63),
  ]);
}
let watchdog: ReturnType<typeof setTimeout> | undefined;
let responseDeadline = Infinity;
let after = -Infinity;
let lastSeq: number | undefined;
let worker: Worker | undefined;
let assets: LaserAssets | undefined;
let sentGeneration: number | undefined;
let pending: LaserFrame | undefined;
let busy = false;
let timer: ReturnType<typeof setTimeout> | undefined;
let next = 0;
let latest: LaserFrame | undefined;
let epoch = Infinity;

/** Only expose complete matching revisions to a renderer, including after resume. */
export function laserPreview() {
  return latest && assets?.generation === latest.generation
    ? { frame: latest, assets }
    : undefined;
}

/** Termination bypasses the work queue. Callbacks from this worker lose authority immediately. */
function cancelSession() {
  clearTimeout(watchdog);
  responseDeadline = Infinity;
  worker?.terminate();
  worker = undefined;
  clearTimeout(timer);
  timer = undefined;
  busy = false;
  pending = undefined;
  latest = undefined;
  next = 0;
  sentGeneration = undefined;
  virtualLaserCounts.set({});
  laserHealth.set({});
}

/** Resync discards source clocks and definitions, preserving an existing blackout. */
export function stopVirtualLasers() {
  cancelSession();
  assets = undefined;
  epoch = Infinity;
  lastSeq = undefined;
}

/** Inhibit before touching buffers. Only the simulation reset may clear this latch. */
function inhibit(reason: string) {
  record(reason);
  laserBlackout.set(true);
  laserInhibition.set(reason);
  cancelSession();
}

/** Black out all virtual projectors, including the 3D preview, without waiting for an ACK. */
export function blackoutLasers() {
  inhibit("Operator blackout");
}

/** Keep the current asset snapshot but require a new source publication after reset. */
export function resetSimulation() {
  if (calibrationError || storageChanged) return;
  record("Simulation reset");
  cancelSession();
  after = performance.timeOrigin + performance.now();
  laserInhibition.set("");
  laserBlackout.set(false);
}

if (typeof window !== "undefined")
  window.addEventListener("storage", (event) => {
    if (event.key !== calibrationKey && event.key !== null) return;
    storageChanged = true;
    inhibit("Calibration storage changed. Reload to verify revisions.");
  });

/** Every calibration or binding revision revokes all in-flight work, including pending retries. */
calibrationHistory.listen((history) => {
  inhibit("Calibration changed");
  configurations = Object.fromEntries(history.map((c) => [c.uid, c]));
});

/** Check monotonic time on receipt too, since the event loop can delay the timer itself. */
function awaitResponse(session: Worker, timeout: number) {
  responseDeadline = performance.now() + timeout;
  watchdog = setTimeout(() => {
    if (worker === session) inhibit("Simulation acknowledgement timed out");
  }, timeout);
}

/** One pending snapshot is enough. Never replay accumulated frames after a stall. */
function send() {
  if (
    !pending ||
    busy ||
    timer ||
    !assets ||
    assets.generation !== pending.generation
  )
    return;
  const wait = next - performance.now();
  if (wait > 0) {
    timer = setTimeout(() => {
      timer = undefined;
      send();
    }, Math.ceil(wait));
    return;
  }
  if (!worker) {
    const session = new Worker(
      new URL("./laser-output.worker.ts", import.meta.url),
      { type: "module" },
    );
    worker = session;
    awaitResponse(session, 10000);
    // Wait for WASM before sending a cycle. Only a new publication may start playback.
    busy = true;
    session.onerror = (error) => {
      if (session !== worker) return;
      log.error("Virtual laser worker failed", { error });
      inhibit("Worker failed");
    };
    session.onmessage = ({ data }) => {
      if (session !== worker) return;
      if (performance.now() >= responseDeadline) {
        inhibit("Simulation acknowledgement timed out");
        return;
      }
      if (data.ready || data.done) {
        responseDeadline = Infinity;
        clearTimeout(watchdog);
      }
      if (data.ready) {
        pending = undefined;
        busy = false;
        return;
      }
      if (data.failed) {
        log.error("Virtual laser processor unavailable");
        inhibit("Processor unavailable");
        return;
      }
      if (data.done) {
        busy = false;
        send();
      } else if (assets?.generation === data.generation) {
        const prior = laserHealth.get()[data.uid];
        if (data.count < 0 && prior?.reason !== data.reason)
          record(data.reason, data.uid, data.seq);
        if (prior?.reason === data.reason && prior.seq === data.seq) return;
        laserHealth.set({
          ...laserHealth.get(),
          [data.uid]: {
            reason: data.reason,
            masked: data.masked,
            seq: data.seq,
            latency: data.latency,
          },
        });
        if (virtualLaserCounts.get()[data.uid] === data.count) return;
        virtualLaserCounts.set({
          ...virtualLaserCounts.get(),
          [data.uid]: data.count,
        });
      }
    };
    return;
  }
  busy = true;
  next = performance.now() + 1000 / 30;
  awaitResponse(worker, 500);
  worker.postMessage({
    frame: pending,
    assets: sentGeneration === assets.generation ? undefined : assets,
  });
  sentGeneration = assets.generation;
  pending = undefined;
}

/** Switch definitions and controls together, even when the first frame wins the race. */
export function acceptLaserAssets(value: LaserAssets) {
  if (value.generation === assets?.generation) return;
  assets = value;
  virtualLaserCounts.set({});
  laserHealth.set({});
  send();
}

/** Empty patches tear down the worker. A held cue still receives fresh publications. */
export function acceptLaserFrame(
  frame: LaserFrame,
  postedAtMs = performance.timeOrigin + performance.now(),
) {
  if (lastSeq !== undefined && (frame.seq - lastSeq) >>> 0 >= 0x80000000)
    return;
  if (lastSeq === frame.seq) return;
  if (Object.keys(frame.projectors).length === 0) {
    stopVirtualLasers();
    return;
  }
  lastSeq = frame.seq;
  epoch = Math.min(epoch, postedAtMs - frame.published_ms);
  if (
    laserBlackout.get() ||
    postedAtMs <= after ||
    frame.published_ms + epoch <= after
  )
    return;
  const active: Record<string, Calibration> = Object.create(null);
  for (const uid of Object.keys(frame.projectors)) {
    if (configurations[uid]?.uid === uid) active[uid] = configurations[uid];
  }
  latest = pending = { ...frame, epochMs: epoch, configurations: active };
  send();
}
