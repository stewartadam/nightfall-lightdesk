// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { decode } from "cborg";

/** Load the unmodified web-target package served by the test outside the worker bundle. */
export async function loadBindgen(json) {
  const url = new URL("./bindgen.js", import.meta.url);
  const bindings = await import(url.href);
  const module = await WebAssembly.compileStreaming(fetch("./bindgen.wasm"));
  const { memory } = await bindings.default({ module_or_path: module });
  return {
    /** Construct the in-memory demo and discard startup messages like the WASI probes. */
    boot() {
      const engine = new bindings.BrowserEngine("nightfall-demo-v1", json);
      engine.drain_output();
      return engine;
    },
    /** Preserve the production adapter's array of publications without repacking. */
    drain(engine) {
      return engine.drain_output();
    },
    /** Advance the same manual clock as the WASI guests. */
    tick(engine, delta) {
      return engine.tick(delta);
    },
    /** Sample linear memory capacity using the same units as both probes. */
    pages() {
      return memory.buffer.byteLength / 65536;
    },
    /** Follow the same tracked command through at most eight ticks as command.rs. */
    command(engine, module, type, data) {
      const command_id = crypto.randomUUID().replaceAll("-", "");
      engine.enqueue_command({ command_id, module, command: { type, data } });
      for (let i = 0; i < 8; i++) {
        engine.tick(16);
        for (const frame of engine.drain_output()) {
          if (frame[0] !== 0) continue;
          const event = decode(frame.subarray(1));
          if (
            event.type !== "CommandResult" ||
            event.data.command_id !== command_id
          )
            continue;
          if (event.data.outcome.type !== "Succeeded")
            throw Error(JSON.stringify(event));
          return;
        }
      }
      throw Error(`Timed out waiting for ${type}`);
    },
  };
}
