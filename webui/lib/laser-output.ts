// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { atom } from "nanostores";
import type { LaserAssets, LaserFrame } from "./laser-frame";
import { getLogger } from "./logger";

const log = getLogger(import.meta.url);
export const virtualLaserCounts = atom<Record<string, number>>({});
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

/** Discard pending playback when a show ends or the connection loses authority. */
export function stopVirtualLasers() {
  worker?.terminate();
  worker = undefined;
  clearTimeout(timer);
  timer = undefined;
  busy = false;
  pending = undefined;
  assets = undefined;
  latest = undefined;
  epoch = Infinity;
  sentGeneration = undefined;
  virtualLaserCounts.set({});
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
    // Wait for WASM before sending a cycle. Only a new publication may start playback.
    busy = true;
    session.onerror = (error) => {
      if (session !== worker) return;
      log.error("Virtual laser worker failed", { error });
      stopVirtualLasers();
    };
    session.onmessage = ({ data }) => {
      if (session !== worker) return;
      if (data.ready) {
        pending = undefined;
        busy = false;
        return;
      }
      if (data.failed) {
        log.error("Virtual laser processor unavailable");
        stopVirtualLasers();
        return;
      }
      if (data.done) {
        busy = false;
        send();
      } else if (
        assets?.generation === data.generation &&
        virtualLaserCounts.get()[data.uid] !== data.count
      ) {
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
  send();
}

/** Empty patches tear down the worker. A held cue still receives fresh publications. */
export function acceptLaserFrame(
  frame: LaserFrame,
  postedAtMs = performance.timeOrigin + performance.now(),
) {
  if (Object.keys(frame.projectors).length === 0) {
    stopVirtualLasers();
    return;
  }
  if (latest && (frame.seq - latest.seq) >>> 0 >= 0x80000000) return;
  if (latest?.seq === frame.seq) return;
  epoch = Math.min(epoch, postedAtMs - frame.published_ms);
  latest = pending = { ...frame, epochMs: epoch };
  send();
}
