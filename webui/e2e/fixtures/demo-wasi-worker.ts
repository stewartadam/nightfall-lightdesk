// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { WASIShim } from "@bytecodealliance/preview1-shim";
import { withDemoStorage } from "../../lib/demo-opfs";
import { mountDemoFiles } from "../../lib/demo-wasi-files";

/** Execute Rust's test harness as a JSPI command, keeping the root locked until it exits. */
self.onmessage = async ({ data: { root, url, args } }) => {
  let output = "";
  const decoder = new TextDecoder();
  /** Include Rust assertions and panic messages in Playwright failures. */
  function capture(chunk: Uint8Array) {
    output += decoder.decode(chunk, { stream: true });
  }
  try {
    await withDemoStorage(root, async (files) => {
      const [action] = args;
      if (action === "dispatch") {
        // Intercept the browser call itself, after the adapter's asynchronous lookups.
        const prototype =
          FileSystemFileHandle.prototype as FileSystemFileHandle & {
            /** Move this file into an existing directory under a new name. */
            move(dir: FileSystemDirectoryHandle, name: string): Promise<void>;
          };
        const move = prototype.move;
        /** Request termination immediately after dispatch without awaiting completion. */
        prototype.move = function (dir, name) {
          const pending = move.call(this, dir, name);
          if (this.name !== "manifest.json" || name !== "manifest.json")
            return pending;
          self.postMessage({ ok: true, output: action });
          return new Promise<void>(() => {});
        };
      }
      if (action === "edited") {
        const open = files.open.bind(files);
        /** Reject even an attempted media open during the metadata-only edit. */
        files.open = async (path, mode) => {
          if (path.includes("/assets/"))
            throw new Error("Unexpected media I/O");
          return open(path, mode);
        };
      }
      if (["quota", "interrupt", "unacknowledged"].includes(action)) {
        const move = files.move.bind(files);
        /** Interrupt only the final manifest move, after the snapshot has landed. */
        files.move = async (from, to) => {
          if (/\/revisions\/[^./][^/]*\/manifest\.json$/.test(to)) {
            if (action === "quota") {
              output += action;
              throw new DOMException("Full", "QuotaExceededError");
            }
            if (action === "unacknowledged") await move(from, to);
            // Stop before JSPI can return a result to the suspended Rust writer.
            self.postMessage({ ok: true, output: action });
            await new Promise(() => {});
          }
          await move(from, to);
        };
      }
      const wasi = new WASIShim({
        sandbox: { args: [url, ...args], preopens: { "/tmp": {} } },
        stdout: capture,
        stderr: capture,
      });
      let memory: WebAssembly.Memory;
      const imports = mountDemoFiles(files, wasi.wasiImport, () => memory);
      const exit = new Error("Guest exited");
      let status = 0;
      imports.proc_exit = (code) => {
        status = code;
        throw exit;
      };
      const { instance } = await WebAssembly.instantiateStreaming(fetch(url), {
        wasi_snapshot_preview1: imports,
      });
      memory = instance.exports.memory as WebAssembly.Memory;
      // Bind only memory. The shim's synchronous start cannot await suspended calls.
      wasi.initialize({ exports: { memory } });
      const { promising } = WebAssembly as typeof WebAssembly & {
        promising(fn: WebAssembly.ExportValue): () => Promise<void>;
      };
      try {
        await promising(instance.exports._start)();
      } catch (error) {
        if (error !== exit) throw error;
      }
      if (status) throw new Error(`Rust exited with ${status}`);
    });
    self.postMessage({ ok: true, output });
  } catch (error) {
    self.postMessage({ ok: false, output: output + String(error) });
  }
};
