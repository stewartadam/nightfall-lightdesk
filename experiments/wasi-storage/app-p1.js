// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { instantiateP1 } from "./direct";

let guest;
const decoder = new TextDecoder();
const encoder = new TextEncoder();

/** Instantiate the trusted probe in a fresh browser context, using worker-only handles. */
export default async function init({ module_or_path }) {
  const root = await navigator.storage.getDirectory();
  const folder = (name) => root.getDirectoryHandle(name, { create: true });
  ({ guest } = await instantiateP1(
    await folder("data"),
    { cacheDirectories: true, read: 0, written: 0 },
    await folder("tmp"),
    true,
    module_or_path,
  ));
  return guest;
}

/** Copy UTF-8 into guest-owned storage for one ABI call. */
function allocate(text) {
  const bytes = encoder.encode(text);
  const ptr = guest.nf_alloc(bytes.length);
  new Uint8Array(guest.memory.buffer, ptr, bytes.length).set(bytes);
  return [ptr, bytes.length];
}

/** The guest result is borrowed until the next export. */
function result() {
  return new Uint8Array(
    guest.memory.buffer,
    guest.nf_result_ptr(),
    guest.nf_result_len(),
  );
}

/** Propagate the prototype's error string to the worker. */
function check(status) {
  if (status) throw Error(decoder.decode(result()));
}

/** Retain the app's command IDs and let the next worker tick deliver the response. */
function enqueue(fn, envelope) {
  const input = allocate(JSON.stringify(envelope));
  try {
    check(fn(...input));
  } finally {
    guest.nf_free(...input);
  }
}

/** Only boot can suspend. The measured playback and edit commands must stay synchronous. */
export async function create(id, json) {
  const sample = allocate(id);
  const show = allocate(json ?? "nightfall-demo");
  try {
    check(
      await WebAssembly.promising(guest.nf_create)(
        ...sample,
        ...show,
        Number(json === undefined),
      ),
    );
  } finally {
    guest.nf_free(...sample);
    guest.nf_free(...show);
  }
  return {
    free: guest.nf_destroy,
    tick: guest.nf_tick,
    tick_rate_hz: guest.nf_tick_rate_hz,
    enqueue_command: enqueue.bind(null, guest.nf_enqueue_command),
    enqueue_update: enqueue.bind(null, guest.nf_enqueue_update),
    /** Decode the same engine counters exposed by the demo bindings. */
    runtime_info() {
      check(guest.nf_runtime_info());
      return JSON.parse(decoder.decode(result()));
    },
    /** Copy each publication into a separate transferable buffer for the real decoder. */
    drain_output() {
      check(guest.nf_drain_output());
      const bytes = result();
      const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
      const frames = [];
      for (let i = 0; i < bytes.length; ) {
        const length = view.getUint32(i, true);
        i += 4;
        if (i + length > bytes.length) throw Error("Truncated publication");
        frames.push(bytes.slice(i, i + length));
        i += length;
      }
      return frames;
    },
  };
}
