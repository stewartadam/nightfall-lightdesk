// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  DEMO_SHOW_NAME,
  type DemoStorage,
  openDemoStorage,
} from "./demo-opfs-storage";
import {
  type EmbeddedBrowserEngine,
  type EmbeddedShowSource,
  startWasiEmbeddedEngine,
} from "./embedded-engine-wasi";
import type {
  DemoApiAnswer,
  DemoApiRequestHead,
  EngineRuntimeConfig,
} from "./engine-runtime-protocol";
import type { EmbeddedRuntimeFactory } from "./engine-runtime-worker-core";
import { inflateGzipBounded } from "./gzip-bounded";
import { getLogger } from "./logger";

const log = getLogger(import.meta.url);

const MAX_EMBEDDED_SHOWFILE_BYTES = 16 * 1024 * 1024;
/** How often the engine's file changes are written to browser storage. */
const STORAGE_FLUSH_INTERVAL_MS = 1000;
/** Delay after a command before its file changes are written to browser storage. */
const COMMAND_FLUSH_DELAY_MS = 100;
const Status = {
  Disconnected: "disconnected",
  Connecting: "connecting",
  Connected: "connected",
} as const;

/** Create the demo-only WASM engine adapter using the worker's shared delivery callbacks. */
export const createEmbeddedRuntime: EmbeddedRuntimeFactory = ({
  postStatus,
  postError,
  processEncodedPublication,
  isCurrent,
}) => {
  let embeddedTickTimer: ReturnType<typeof setInterval> | null = null;
  let embeddedEngine: EmbeddedBrowserEngine | null = null;
  let embeddedLastTickMs = 0;
  let embeddedInitMs = 0;
  let embeddedTickRateHz = 0;
  let embeddedTickCount = 0;
  let embeddedTickTotalMs = 0;
  let embeddedTickMaxMs = 0;
  let embeddedWasmMemory: WebAssembly.Memory | null = null;
  let embeddedStorage: DemoStorage | null = null;
  let embeddedFlushTimer: ReturnType<typeof setInterval> | null = null;
  let embeddedFlushing: Promise<void> | null = null;
  /** Settles once the latest start has built its engine or failed. */
  let embeddedStarting: Promise<void> | null = null;
  /** Stop and release the embedded WASM adapter, if active. */
  function stopEmbeddedRuntime(): void {
    if (embeddedTickTimer) {
      clearInterval(embeddedTickTimer);
      embeddedTickTimer = null;
    }
    if (embeddedFlushTimer) {
      clearInterval(embeddedFlushTimer);
      embeddedFlushTimer = null;
    }
    embeddedEngine?.free();
    embeddedEngine = null;
    embeddedStorage?.close();
    embeddedStorage = null;
    embeddedLastTickMs = 0;
    embeddedInitMs = 0;
    embeddedTickRateHz = 0;
    embeddedTickCount = 0;
    embeddedTickTotalMs = 0;
    embeddedTickMaxMs = 0;
    embeddedWasmMemory = null;
  }

  /** Publish the latest embedded-runtime identity, engine cost, and memory measurements. */
  function postEmbeddedRuntimeInfo(): void {
    if (!embeddedEngine) return;
    self.postMessage({
      type: "runtimeInfo",
      data: {
        ...(embeddedEngine.runtime_info() as object),
        adapter: "embedded-demo",
        initMs: embeddedInitMs,
        tickRateHz: embeddedTickRateHz,
        tickAverageMs:
          embeddedTickCount > 0 ? embeddedTickTotalMs / embeddedTickCount : 0,
        tickMaxMs: embeddedTickMaxMs,
        wasmMemoryBytes: embeddedWasmMemory?.buffer.byteLength ?? 0,
      },
    });
  }

  /** Advance the embedded engine and feed its output through the shared decoder. */
  function tickEmbeddedRuntime(): void {
    if (!embeddedEngine || embeddedFlushing) return;
    const now = performance.now();
    const deltaMs = embeddedLastTickMs === 0 ? 0 : now - embeddedLastTickMs;
    embeddedLastTickMs = now;

    try {
      const tickStartMs = performance.now();
      embeddedEngine.tick(deltaMs);
      const tickMs = performance.now() - tickStartMs;
      embeddedTickCount++;
      embeddedTickTotalMs += tickMs;
      embeddedTickMaxMs = Math.max(embeddedTickMaxMs, tickMs);
      for (const output of embeddedEngine.drain_output()) {
        processEncodedPublication(output);
      }
      scheduleEmbeddedTicks(embeddedEngine.tick_rate_hz());
    } catch (error) {
      postError(`Embedded engine tick failed: ${error}`);
    }
  }

  /**
   * Run engine ticks at the rate the engine requests, restarting the timer only when that
   * rate changes so an `fps` command takes effect on the next tick.
   */
  function scheduleEmbeddedTicks(tickRateHz: number): void {
    if (embeddedTickTimer && tickRateHz === embeddedTickRateHz) return;
    if (embeddedTickTimer) clearInterval(embeddedTickTimer);
    embeddedTickRateHz = tickRateHz;
    embeddedTickTimer = setInterval(tickEmbeddedRuntime, 1000 / tickRateHz);
  }

  /**
   * Fetch the immutable gzip-compressed showfile selected by the browser-demo
   * release config, rejecting bodies over the byte limit.
   */
  async function fetchEmbeddedShowfileGz(
    showfileUrl: string,
  ): Promise<Uint8Array> {
    const response = await fetch(showfileUrl, { cache: "force-cache" });
    if (!response.ok) {
      throw new Error(
        `showfile request failed with ${response.status} ${response.statusText}`,
      );
    }
    const declaredLength = Number(response.headers.get("content-length"));
    if (
      Number.isFinite(declaredLength) &&
      declaredLength > MAX_EMBEDDED_SHOWFILE_BYTES
    ) {
      throw new Error(
        `showfile exceeds ${MAX_EMBEDDED_SHOWFILE_BYTES} byte limit`,
      );
    }
    return new Uint8Array(await response.arrayBuffer());
  }

  /**
   * Choose where the engine's show comes from: the show folder in browser storage when the
   * browser can give the demo one, otherwise the bundled show's JSON, unpacked within the
   * byte limit and run from memory. `resetStorage` discards stored shows first.
   */
  async function resolveEmbeddedShow(
    showfileUrl: string,
    resetStorage: boolean,
  ): Promise<EmbeddedShowSource> {
    try {
      embeddedStorage = await openDemoStorage(
        () => fetchEmbeddedShowfileGz(showfileUrl),
        resetStorage,
      );
    } catch (error) {
      log.warn("Browser storage is unavailable; running from memory", {
        error,
      });
      embeddedStorage = null;
    }
    if (embeddedStorage) return { kind: "stored", name: DEMO_SHOW_NAME };
    return bundledShow(showfileUrl);
  }

  /** Fetch the bundled show and unpack its JSON within the byte limit. */
  async function bundledShow(showfileUrl: string): Promise<EmbeddedShowSource> {
    const showfileBytes = await inflateGzipBounded(
      await fetchEmbeddedShowfileGz(showfileUrl),
      MAX_EMBEDDED_SHOWFILE_BYTES,
    );
    return { kind: "json", json: new TextDecoder().decode(showfileBytes) };
  }

  /**
   * Write the engine's file changes to browser storage, holding ticks until the write ends
   * so the engine never sees a half-synced file tree.
   */
  async function flushEmbeddedStorage(): Promise<void> {
    if (!embeddedStorage) return;
    if (embeddedFlushing) return embeddedFlushing;
    const storage = embeddedStorage;
    embeddedFlushing = (async () => {
      try {
        await storage.flush();
      } catch (error) {
        postError(`Unable to write the demo's browser storage: ${error}`);
      } finally {
        embeddedFlushing = null;
      }
    })();
    return embeddedFlushing;
  }

  /** Write the engine's file changes to browser storage soon, after a command or upload. */
  function scheduleEmbeddedFlush(): void {
    if (embeddedStorage) {
      setTimeout(() => void flushEmbeddedStorage(), COMMAND_FLUSH_DELAY_MS);
    }
  }

  /**
   * Answer one backend request from the demo's service worker with the engine, after any
   * storage write in progress, so a request never sees a half-synced file tree. Requests
   * that change files are written to storage soon after.
   */
  async function answerApiRequest(
    head: DemoApiRequestHead,
    body: ArrayBuffer,
    port: MessagePort,
  ): Promise<void> {
    if (embeddedStarting) await embeddedStarting;
    if (embeddedFlushing) await embeddedFlushing;
    let answer: DemoApiAnswer;
    if (!embeddedEngine) {
      answer = textAnswer(503, "The demo engine is not running");
    } else {
      try {
        const response = embeddedEngine.api_request(head, new Uint8Array(body));
        answer = {
          status: response.status,
          headers: response.headers,
          body: response.body.slice().buffer,
        };
        if (head.method !== "GET" && head.method !== "HEAD") {
          scheduleEmbeddedFlush();
        }
      } catch (error) {
        log.error("Embedded engine request failed", { error, path: head.path });
        answer = textAnswer(500, `${error}`);
      }
    }
    port.postMessage(answer, [answer.body]);
    port.close();
  }

  /** Load and start the worker-local WASM engine adapter. */
  async function startEmbeddedRuntime(
    config: Extract<EngineRuntimeConfig, { mode: "embedded-demo" }>,
    generation: number,
  ): Promise<void> {
    postStatus(Status.Connecting);
    const initStartMs = performance.now();
    let stage = "module import";
    try {
      stage = "showfile fetch";
      const show = await resolveEmbeddedShow(
        config.showfileUrl,
        config.resetStorage ?? false,
      );
      if (!isCurrent(generation)) {
        embeddedStorage?.close();
        embeddedStorage = null;
        return;
      }

      stage = "WASM initialization and engine construction";
      // Generated by `pnpm run wasm:demo`; its output remains a build artifact.
      const wasmUrl = new URL(
        "../assets/browser-runtime/nightfall_browser_runtime.wasm.gz",
        import.meta.url,
      );
      let started: Awaited<ReturnType<typeof startWasiEmbeddedEngine>>;
      try {
        started = await startWasiEmbeddedEngine(
          wasmUrl,
          config.sampleId,
          show,
          embeddedStorage?.preopens ?? [],
        );
      } catch (error) {
        if (show.kind !== "stored") throw error;
        // A stored show this build cannot open still leaves the bundled show to run.
        log.warn("Unable to open the stored demo show; running from memory", {
          error,
        });
        embeddedStorage?.close();
        embeddedStorage = null;
        started = await startWasiEmbeddedEngine(
          wasmUrl,
          config.sampleId,
          await bundledShow(config.showfileUrl),
        );
      }
      if (!isCurrent(generation)) {
        started.engine.free();
        embeddedStorage?.close();
        embeddedStorage = null;
        return;
      }
      embeddedEngine = started.engine;
      if (embeddedStorage) {
        embeddedFlushTimer = setInterval(
          () => void flushEmbeddedStorage(),
          STORAGE_FLUSH_INTERVAL_MS,
        );
      }

      embeddedInitMs = performance.now() - initStartMs;
      embeddedWasmMemory = started.memory;
      embeddedLastTickMs = performance.now();
      tickEmbeddedRuntime();
      postStatus(Status.Connected);
      postEmbeddedRuntimeInfo();
      self.postMessage({ type: "connected" });
    } catch (error) {
      if (!isCurrent(generation)) return;
      postError(`Unable to start embedded engine during ${stage}: ${error}`);
      postStatus(Status.Disconnected);
    }
  }

  /** Submit one UI payload to the embedded command or update ingress. */
  function submitEmbeddedPayload(data: string | object): void {
    if (!embeddedEngine) return;
    try {
      const payload: unknown =
        typeof data === "string" ? JSON.parse(data) : data;
      if (!payload || typeof payload !== "object") {
        throw new Error("payload must be a JSON object");
      }
      if ("command_id" in payload && "command" in payload) {
        embeddedEngine.enqueue_command(payload);
        // Commands are what write files, so reach storage soon after one instead of
        // waiting for the next interval flush.
        scheduleEmbeddedFlush();
      } else if ("update" in payload) {
        embeddedEngine.enqueue_update(payload);
      } else {
        throw new Error("payload is neither a command nor an update envelope");
      }
      tickEmbeddedRuntime();
    } catch (error) {
      postError(`Unable to submit embedded engine payload: ${error}`);
    }
  }

  return {
    start: (config, generation) => {
      embeddedStarting = startEmbeddedRuntime(config, generation);
      return embeddedStarting;
    },
    stop: stopEmbeddedRuntime,
    submit: submitEmbeddedPayload,
    postInfo: postEmbeddedRuntimeInfo,
    answerApiRequest,
  };
};

/** Build a plain-text answer for a request the engine could not handle. */
function textAnswer(status: number, message: string): DemoApiAnswer {
  return {
    status,
    headers: [["content-type", "text/plain; charset=utf-8"]],
    body: new TextEncoder().encode(message).buffer,
  };
}
