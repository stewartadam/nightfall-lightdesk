// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  ConsoleStdout,
  type Fd,
  OpenFile,
  WASI,
  File as WasiFile,
} from "@bjorn3/browser_wasi_shim";
import type { DemoApiRequestHead } from "./engine-runtime-protocol";
import { fetchGzippedWasm } from "./gzip-bounded";
import { getLogger } from "./logger";

const log = getLogger(import.meta.url);

/** The demo engine as the worker drives it, whatever its WebAssembly boundary. */
export interface EmbeddedBrowserEngine {
  /** Release the WASM-owned engine allocation. */
  free(): void;
  /** Drain discriminator-prefixed CBOR publications. */
  drain_output(): Uint8Array[];
  /** Queue one lifecycle-tracked command envelope. */
  enqueue_command(envelope: unknown): void;
  /** Queue one untracked update envelope. */
  enqueue_update(envelope: unknown): void;
  /** Return engine identity and accumulated tick telemetry. */
  runtime_info(): unknown;
  /** Advance the engine by one frame. */
  tick(deltaMs: number): number;
  /** Return the tick rate requested by the engine's `fps` frame limit. */
  tick_rate_hz(): number;
  /** Answer one request to the backend routes the engine serves in place of a web server. */
  api_request(head: DemoApiRequestHead, body: Uint8Array): DemoApiResponse;
}

/** The engine's answer to a backend request. */
export interface DemoApiResponse {
  status: number;
  headers: [string, string][];
  body: Uint8Array;
}

/** Exports of the `wasm32-wasip1` demo engine module (see crates/browser-runtime/src/abi.rs). */
interface EngineExports {
  memory: WebAssembly.Memory;
  _initialize(): void;
  nf_alloc(len: number): number;
  nf_free(ptr: number, len: number): void;
  nf_result_ptr(): number;
  nf_result_len(): number;
  nf_create(
    samplePtr: number,
    sampleLen: number,
    showPtr: number,
    showLen: number,
    stored: number,
  ): number;
  nf_destroy(): void;
  nf_enqueue_command(ptr: number, len: number): number;
  nf_enqueue_update(ptr: number, len: number): number;
  nf_tick(deltaMs: number): number;
  nf_tick_rate_hz(): number;
  nf_drain_output(): number;
  nf_runtime_info(): number;
  nf_api_request(
    headPtr: number,
    headLen: number,
    bodyPtr: number,
    bodyLen: number,
  ): number;
}

/** Most recent stderr lines kept to explain a trap, such as a Rust panic message. */
const STDERR_LINES_KEPT = 20;

/** A started demo engine plus the memory it runs in, for the worker's telemetry. */
export interface StartedEmbeddedEngine {
  engine: EmbeddedBrowserEngine;
  memory: WebAssembly.Memory;
}

/**
 * Where the engine gets its show: showfile JSON it runs from memory without saving, or the
 * name of a show folder in its preopened data directory.
 */
export type EmbeddedShowSource =
  | { kind: "json"; json: string }
  | { kind: "stored"; name: string };

/**
 * Instantiate the WASI demo engine module and build the engine from `show`.
 *
 * The module runs as a WASI reactor: stdout and stderr go to the worker console, and stderr
 * lines are kept so a trapped call reports the panic that caused it. `rootFds` are the
 * preopened directories the engine's `std::fs` calls reach; a stored show needs the data
 * directory among them.
 */
export async function startWasiEmbeddedEngine(
  wasmUrl: URL,
  sampleId: string,
  show: EmbeddedShowSource,
  rootFds: Fd[] = [],
): Promise<StartedEmbeddedEngine> {
  const stderrLines: string[] = [];
  const fds: Fd[] = [
    new OpenFile(new WasiFile([])),
    ConsoleStdout.lineBuffered((line) => log.info(line)),
    ConsoleStdout.lineBuffered((line) => {
      stderrLines.push(line);
      if (stderrLines.length > STDERR_LINES_KEPT) stderrLines.shift();
      log.error(line);
    }),
    ...rootFds,
  ];
  const wasi = new WASI([], [], fds);
  const { instance } = await WebAssembly.instantiateStreaming(
    fetchGzippedWasm(wasmUrl),
    { wasi_snapshot_preview1: wasi.wasiImport },
  );
  const exports = instance.exports as unknown as EngineExports;
  wasi.initialize({ exports });

  const encoder = new TextEncoder();
  const decoder = new TextDecoder();

  /** Copy the result buffer the last export filled out of WASM memory. */
  const takeResult = (): Uint8Array => {
    const ptr = exports.nf_result_ptr();
    const len = exports.nf_result_len();
    return new Uint8Array(exports.memory.buffer, ptr, len).slice();
  };

  /** Turn a failed status into an error that carries the engine's message. */
  const check = (status: number, action: string): void => {
    if (status !== 0) {
      throw new Error(`${action}: ${decoder.decode(takeResult())}`);
    }
  };

  /**
   * Run an export, adding any panic message printed to stderr when it traps, since the trap
   * itself only says "unreachable".
   */
  const call = <T>(action: string, run: () => T): T => {
    stderrLines.length = 0;
    try {
      return run();
    } catch (error) {
      const panic = stderrLines.join("\n");
      throw new Error(
        `${action} trapped: ${error}${panic ? `\n${panic}` : ""}`,
      );
    }
  };

  /** Copy bytes into a WASM allocation, run `use` with it, then free it. */
  const withInput = <T>(
    bytes: Uint8Array,
    use: (ptr: number, len: number) => T,
  ): T => {
    const ptr = exports.nf_alloc(bytes.length);
    new Uint8Array(exports.memory.buffer, ptr, bytes.length).set(bytes);
    try {
      return use(ptr, bytes.length);
    } finally {
      exports.nf_free(ptr, bytes.length);
    }
  };

  call("Engine construction", () =>
    withInput(encoder.encode(sampleId), (samplePtr, sampleLen) =>
      withInput(
        encoder.encode(show.kind === "json" ? show.json : show.name),
        (showPtr, showLen) =>
          check(
            exports.nf_create(
              samplePtr,
              sampleLen,
              showPtr,
              showLen,
              show.kind === "stored" ? 1 : 0,
            ),
            "Engine construction failed",
          ),
      ),
    ),
  );

  /** Queue one JSON envelope through a fallible enqueue export. */
  const enqueue = (
    envelope: unknown,
    action: string,
    run: (ptr: number, len: number) => number,
  ): void =>
    call(action, () =>
      withInput(encoder.encode(JSON.stringify(envelope)), (ptr, len) =>
        check(run(ptr, len), action),
      ),
    );

  const engine: EmbeddedBrowserEngine = {
    free: () => exports.nf_destroy(),
    drain_output: () =>
      call("Output drain", () => {
        check(exports.nf_drain_output(), "Output drain failed");
        const bytes = takeResult();
        const view = new DataView(bytes.buffer);
        const frames: Uint8Array[] = [];
        let offset = 0;
        while (offset + 4 <= bytes.length) {
          const len = view.getUint32(offset, true);
          offset += 4;
          frames.push(bytes.subarray(offset, offset + len));
          offset += len;
        }
        return frames;
      }),
    enqueue_command: (envelope) =>
      enqueue(envelope, "Command enqueue", exports.nf_enqueue_command),
    enqueue_update: (envelope) =>
      enqueue(envelope, "Update enqueue", exports.nf_enqueue_update),
    runtime_info: () =>
      call("Runtime info", () => {
        check(exports.nf_runtime_info(), "Runtime info failed");
        return JSON.parse(decoder.decode(takeResult())) as unknown;
      }),
    tick: (deltaMs) => call("Engine tick", () => exports.nf_tick(deltaMs)),
    tick_rate_hz: () => exports.nf_tick_rate_hz(),
    api_request: (head, body) =>
      call("API request", () =>
        withInput(encoder.encode(JSON.stringify(head)), (headPtr, headLen) =>
          withInput(body, (bodyPtr, bodyLen) => {
            check(
              exports.nf_api_request(headPtr, headLen, bodyPtr, bodyLen),
              "API request failed",
            );
            const bytes = takeResult();
            const headLength = new DataView(bytes.buffer).getUint32(0, true);
            const responseHead = JSON.parse(
              decoder.decode(bytes.subarray(4, 4 + headLength)),
            ) as Omit<DemoApiResponse, "body">;
            return { ...responseHead, body: bytes.subarray(4 + headLength) };
          }),
        ),
      ),
  };
  return { engine, memory: exports.memory };
}
