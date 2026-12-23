// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { instantiateP1 } from "./direct";

/** Adapt the prototype's one-engine buffer ABI to the common benchmark operations. */
export async function loadP1(dir, io, tmp, sync, json) {
  const { guest, drain } = await instantiateP1(dir, io, tmp, sync);
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const tick = WebAssembly.promising(guest.nf_tick);
  /** Copy the result before the next export can reuse or grow guest memory. */
  async function call(fn, inputs, ...tail) {
    const args = [];
    try {
      for (const input of inputs) {
        const data = typeof input === "string" ? encoder.encode(input) : input;
        const ptr = guest.nf_alloc(data.length);
        args.push(ptr, data.length);
        new Uint8Array(guest.memory.buffer, ptr, data.length).set(data);
      }
      const status = await WebAssembly.promising(fn)(...args, ...tail);
      const result = new Uint8Array(
        guest.memory.buffer,
        guest.nf_result_ptr(),
        guest.nf_result_len(),
      ).slice();
      if (status) throw Error(decoder.decode(result));
      return result;
    } finally {
      for (let i = 0; i < args.length; i += 2)
        guest.nf_free(args[i], args[i + 1]);
    }
  }
  return {
    drain,
    engine: {
      /** Advance one frame in the worker's single engine. */
      tick(_session, delta) {
        return tick(delta);
      },
      /** Copy the prototype's length-prefixed publications before the next tick. */
      drain() {
        return call(guest.nf_drain_output, []);
      },
      /** Match the P3 guest's linear memory capacity measurement. */
      pages() {
        return guest.memory.buffer.byteLength / 65536;
      },
      /** Compare both boot paths on one P1 binary with identical commands. */
      async boot() {
        const stages = await call(
          guest.nf_create,
          ["nightfall-demo-v1", json ?? "nightfall-demo"],
          json === undefined ? 1 : 0,
        );
        if (stages.length) return decoder.decode(stages);
      },
      /** The instrumented export returns the shared command's stage timings. */
      async command(_session, envelope) {
        return decoder.decode(await call(guest.nf_enqueue_command, [envelope]));
      },
      /** Split the prototype's length-prefixed response head from the binary body. */
      async request(_session, head, body) {
        const bytes = await call(guest.nf_api_request, [head, body]);
        const offset = 4 + new DataView(bytes.buffer).getUint32(0, true);
        const { status } = JSON.parse(
          decoder.decode(bytes.subarray(4, offset)),
        );
        const content = bytes.subarray(offset);
        if (status !== 200) throw Error(decoder.decode(content));
        return content;
      },
    },
  };
}
