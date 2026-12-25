// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { WASIShim } from "@bytecodealliance/preview1-shim";
import type {
  EmbeddedBrowserEngine,
  EmbeddedModule,
} from "./engine-runtime-embedded";
import { fetchGzippedWasm } from "./gzip-bounded";
import { getLogger } from "./logger";

const log = getLogger(import.meta.url);

/** One worker owns the reactor and all of its input and output buffers. */
interface Reactor {
  memory: WebAssembly.Memory;
  /** Reserve guest input and return its byte offset in linear memory. */
  nf_input(length: number): number;
  /** Locate the last response, valid until the next operation. */
  nf_result_ptr(): number;
  /** Return the byte length of that response. */
  nf_result_len(): number;
  /** Split input into the sample identifier and template JSON at this byte offset. */
  nf_create(sampleLength: number): number;
  /** Queue a tracked command from the current input buffer. */
  nf_enqueue_command(): number;
  /** Queue a state update without generating a command result. */
  nf_enqueue_update(): number;
  /** Advance the engine and return the applied delta in milliseconds. */
  nf_tick(delta: number): number;
  /** Read the current frame limit for scheduling the next tick. */
  nf_tick_rate_hz(): number;
  /** Collect pending publications in length-prefixed order. */
  nf_drain_output(): number;
  /** Serialize runtime telemetry into the response buffer. */
  nf_runtime_info(): number;
  /** Release the engine and its transfer buffers when the worker disconnects. */
  nf_destroy(): void;
}

/** Bind a single Preview 1 instance to the worker's existing engine interface. */
export async function loadEngine(): Promise<EmbeddedModule> {
  const decoder = new TextDecoder();
  const encoder = new TextEncoder();
  const wasi = new WASIShim({
    stdout: (bytes) => log.info(decoder.decode(bytes)),
    stderr: (bytes) => log.error(decoder.decode(bytes)),
  });
  const url = new URL(
    "../assets/browser-runtime-wasi/nightfall_browser_runtime_bg.wasm.gz",
    import.meta.url,
  );
  const { instance } = await WebAssembly.instantiateStreaming(
    fetchGzippedWasm(url),
    wasi.getImportObject(),
  );
  wasi.initialize(instance);
  const guest = instance.exports as unknown as Reactor;

  /** Obtain a fresh memory view after any guest allocation that could grow memory. */
  function input(length: number) {
    const ptr = guest.nf_input(length) >>> 0;
    return new Uint8Array(guest.memory.buffer, ptr, length);
  }

  /** Borrow the response only until the next guest call. */
  function response() {
    const ptr = guest.nf_result_ptr() >>> 0;
    const length = guest.nf_result_len() >>> 0;
    return new Uint8Array(guest.memory.buffer, ptr, length);
  }

  /** Report guest errors through the worker's normal error channel. */
  function check(status: number) {
    if (status !== 0) throw new Error(decoder.decode(response()));
  }

  /** Forward the complete envelope so tracked commands preserve their IDs. */
  function enqueue(envelope: unknown, send: () => number) {
    const json = encoder.encode(JSON.stringify(envelope));
    input(json.length).set(json);
    check(send());
  }

  return {
    memory: guest.memory,
    /** Load the selected demo template without mounting persistent storage. */
    create(sampleId, json): EmbeddedBrowserEngine {
      const sample = encoder.encode(sampleId);
      const show = encoder.encode(json);
      const bytes = input(sample.length + show.length);
      bytes.set(sample);
      bytes.set(show, sample.length);
      check(guest.nf_create(sample.length));
      return {
        free: guest.nf_destroy,
        enqueue_command: (envelope) =>
          enqueue(envelope, guest.nf_enqueue_command),
        enqueue_update: (envelope) =>
          enqueue(envelope, guest.nf_enqueue_update),
        tick: guest.nf_tick,
        tick_rate_hz: guest.nf_tick_rate_hz,
        /** Copy each publication before the guest can reuse its response buffer. */
        drain_output() {
          check(guest.nf_drain_output());
          const bytes = response();
          const view = new DataView(
            bytes.buffer,
            bytes.byteOffset,
            bytes.byteLength,
          );
          const frames: Uint8Array[] = [];
          for (let offset = 0; offset < bytes.length; ) {
            const length = view.getUint32(offset, true);
            offset += 4;
            if (length > bytes.length - offset)
              throw new Error("Truncated engine publication");
            frames.push(bytes.slice(offset, offset + length));
            offset += length;
          }
          return frames;
        },
        /** Decode telemetry on demand, outside the tick loop. */
        runtime_info() {
          check(guest.nf_runtime_info());
          return JSON.parse(decoder.decode(response()));
        },
      };
    },
  };
}
