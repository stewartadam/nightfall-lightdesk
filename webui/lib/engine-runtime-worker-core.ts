// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Engine runtime worker using the native backend adapter.
 *
 * This worker owns the WebSocket connection and performs all CBOR decoding,
 * sending only decoded messages to the main thread. This prevents the main
 * thread from being blocked by decode operations (~2.4ms each) and ensures
 * WebSocket messages are received promptly even when the main thread is busy
 * with rendering.
 *
 * Runtime protocol:
 * - Main -> Worker: { type: "start", config } | { type: "submit", data } | { type: "stop" }
 * - Main -> Worker: { type: "pullFrame" } | { type: "resumeAfterResyncRequest" } | { type: "apiRequest", head, body, port }
 * - Worker -> Main: { type: "messageBatch", messages } | { type: "status", status } | { type: "error", error }
 */

import { decode } from "cborg";
import type { ParameterLayout, ParameterStateFrame } from "../types";
import { peekCborMessageType } from "./cbor-message-type";
import type {
  DemoApiAnswer,
  DemoApiRequestHead,
  EngineRuntimeConfig,
  EngineRuntimeWorkerRequest,
} from "./engine-runtime-protocol";
import { parameterStateTransfers } from "./parameter-state-transfer";
import {
  PARAMETER_KEYFRAME_REQUEST_MODULE,
  ParameterStream,
} from "./parameter-stream";
import { RollingTimingSamples } from "./rolling-timing-samples";

/** Optional demo adapter; native workers do not import its WASM implementation. */
export interface EmbeddedRuntime {
  /** Load and initialize the selected showfile while honoring worker cancellation. */
  start(
    config: Extract<EngineRuntimeConfig, { mode: "embedded-demo" }>,
    generation: number,
  ): Promise<void>;
  /** Release the engine and stop its frame timer. */
  stop(): void;
  /** Route a command or update envelope to the engine. */
  submit(data: string | object): void;
  /** Publish engine timing and memory statistics. */
  postInfo(): void;
  /** Answer one backend request from the demo's service worker on `port`. */
  answerApiRequest(
    head: DemoApiRequestHead,
    body: ArrayBuffer,
    port: MessagePort,
  ): Promise<void>;
}

/** Callbacks keep both adapters on the same decoder, delivery queue and lifecycle. */
export type EmbeddedRuntimeFactory = (callbacks: {
  /** Publish connection state to the main thread. */
  postStatus(status: string): void;
  /** Publish an adapter error to the main thread. */
  postError(error: string): void;
  /** Decode and stage an engine publication. */
  processEncodedPublication(bytes: Uint8Array): void;
  /** Determine whether an asynchronous start still belongs to the active runtime. */
  isCurrent(generation: number): boolean;
}) => EmbeddedRuntime;

/**
 * Returns the `command_id` of a submitted envelope, or `null` for untracked updates, so a dropped
 * submit can be matched to the command waiting on its result.
 */
function commandIdOf(data: string | object): string | null {
  const envelope: unknown =
    typeof data === "string" ? safeJsonParse(data) : data;
  if (envelope && typeof envelope === "object" && "command_id" in envelope) {
    const commandId = envelope.command_id;
    return typeof commandId === "string" ? commandId : null;
  }
  return null;
}

/** Parses JSON text, returning `null` instead of throwing on malformed input. */
function safeJsonParse(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}

/** Install worker message handling and telemetry, optionally enabling the demo engine. */
export function startEngineRuntimeWorker(
  createEmbeddedRuntime?: EmbeddedRuntimeFactory,
): void {
  // Connection status values (must match main thread EngineRuntimeStatus)
  const Status = {
    Disconnected: "disconnected",
    Connecting: "connecting",
    Connected: "connected",
  } as const;

  const DISCRIMINATOR_DROPPABLE = 1;
  const STRUCTURAL_QUEUE_LIMIT = 10_000;
  // Close code the backend sends when this client fell too far behind (LAGGING_CLIENT_CLOSE_CODE
  // in crates/websocket/src/outbox.rs). The backend is healthy, so reconnect and resync at once,
  // unless the previous lagging disconnect was recent, which suggests the client cannot keep up.
  const LAGGING_CLIENT_CLOSE_CODE = 4001;
  const RECONNECT_DELAY_MS = 1000;
  const LAGGING_RECONNECT_BACKOFF_WINDOW_MS = 10_000;
  const PARAMETER_STATE_TYPE = "ParameterState";
  const PARAMETER_LAYOUT_TYPE = "ParameterLayout";
  // Minimum spacing of keyframe requests, so a burst of deltas after one gap asks only once.
  const KEYFRAME_REQUEST_INTERVAL_MS = 250;

  interface QueuedDecodedMessage {
    data: unknown;
    postedAtMs: number;
    deliveryMessageId: number;
    messageType: string;
  }

  /**
   * Newest droppable snapshot of one type, kept encoded until a pull decodes it. Holds
   * the decoded value instead when its type tag could only be read by decoding it.
   */
  interface StagedSnapshot {
    payload: { encoded: Uint8Array } | { decoded: unknown };
    postedAtMs: number;
    deliveryMessageId: number;
    messageType: string;
  }

  // Type-level metrics tracking
  interface TypeMetrics {
    totalCount: number;
    droppedCount: number;
    avgDecodeMs: number;
    avgProcessMs: number;
    windowCount: number;
    windowStartMs: number;
  }

  const typeMetrics = new Map<string, TypeMetrics>();
  const EMA_ALPHA = 0.1;
  const STATS_EMIT_INTERVAL_MS = 1000;
  const HEARTBEAT_INTERVAL_MS = 1000;
  const HEARTBEAT_EXPIRATION_MS = 10000;
  const TRANSPORT_HEARTBEAT_TYPE = "WebSocketHeartbeat";
  const TRANSPORT_HEARTBEAT_RESPONSE_TYPE = "WebSocketHeartbeatResponse";

  /** Returns the decoded websocket payload type used for per-type metrics. */
  function getMessageType(decoded: unknown): string {
    if (decoded && typeof decoded === "object" && "type" in decoded) {
      return (decoded as { type: string }).type;
    }
    return "unknown";
  }

  /** Returns the metrics entry for one message type, creating it with initial averages. */
  function typeMetricsFor(
    type: string,
    initialDecodeMs: number,
    initialProcessMs: number,
  ): TypeMetrics {
    let m = typeMetrics.get(type);
    if (!m) {
      m = {
        totalCount: 0,
        droppedCount: 0,
        avgDecodeMs: initialDecodeMs,
        avgProcessMs: initialProcessMs,
        windowCount: 0,
        windowStartMs: performance.now(),
      };
      typeMetrics.set(type, m);
    }
    return m;
  }

  /** Folds one deferred snapshot decode into its type's rolling decode average. */
  function recordSnapshotDecode(type: string, decodeTimeMs: number): void {
    const m = typeMetricsFor(type, decodeTimeMs, 0);
    m.avgDecodeMs = EMA_ALPHA * decodeTimeMs + (1 - EMA_ALPHA) * m.avgDecodeMs;
  }

  /**
   * Updates rolling processing, throughput, and drop metrics for one received message, and
   * its decode average when it was decoded on receipt rather than deferred to a pull.
   */
  function recordTypeMetrics(
    type: string,
    decodeTimeMs: number | undefined,
    processTimeMs: number,
    wasDropped: boolean,
  ): void {
    const now = performance.now();
    const m = typeMetricsFor(type, decodeTimeMs ?? 0, processTimeMs);

    m.totalCount++;
    if (wasDropped) m.droppedCount++;
    if (decodeTimeMs !== undefined) {
      m.avgDecodeMs =
        EMA_ALPHA * decodeTimeMs + (1 - EMA_ALPHA) * m.avgDecodeMs;
    }
    m.avgProcessMs =
      EMA_ALPHA * processTimeMs + (1 - EMA_ALPHA) * m.avgProcessMs;

    if (now - m.windowStartMs >= 1000) {
      m.windowCount = 1;
      m.windowStartMs = now;
    } else {
      m.windowCount++;
    }
  }

  let socket: WebSocket | null = null;
  /**
   * Submits that arrive while `socket` is still opening. They are sent in order
   * once it opens, and reported dropped if it closes or is replaced first.
   */
  let submitsAwaitingOpen: string[] = [];

  /**
   * Tells the main thread a submit was never sent, with its command ID, so the command's result
   * waiter and console entry fail instead of waiting forever.
   */
  function reportDroppedSubmit(data: string | object) {
    self.postMessage({ type: "submitDropped", commandId: commandIdOf(data) });
  }

  /** Reports every submit still waiting for the socket to open as dropped, then forgets them. */
  function dropSubmitsAwaitingOpen() {
    for (const submit of submitsAwaitingOpen) reportDroppedSubmit(submit);
    submitsAwaitingOpen = [];
  }
  let url = "";
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  // When the backend last dropped this client for lagging, for reconnect backoff.
  let lastLaggingDisconnectMs: number | null = null;
  let heartbeatTimer: ReturnType<typeof setInterval> | null = null;
  let runtimeGeneration = 0;
  let runtimeMode: EngineRuntimeConfig["mode"] = "remote";
  let isRunning = false;
  let nextHeartbeatId = 1;
  let nextDeliveryMessageId = 1;
  let lastStagedDeliveryMessageId = 0;

  // Pull-frame staging: non-droppable messages remain ordered and lossless, while
  // droppable messages keep only the newest encoded snapshot per message type.
  const structuralQueue: QueuedDecodedMessage[] = [];
  const latestDroppableByType = new Map<string, StagedSnapshot>();
  let structuralOverflowNotified = false;
  let stagingSuspendedForResync = false;
  // Parameter frames form a numbered stream of keyframes and deltas, so every frame is applied as
  // it arrives rather than coalesced; a pull delivers the rebuilt state when it changed.
  const parameterStream = new ParameterStream();
  let parameterStateDelivery: {
    postedAtMs: number;
    deliveryMessageId: number;
  } | null = null;
  let lastKeyframeRequestMs: number | null = null;

  // Heartbeat tracking for transport-level latency measurement
  const pendingHeartbeats: Map<number, number> = new Map();

  // Stats
  let rawCount = 0;
  let decodeTimeMs = 0;
  const processingSamples = new RollingTimingSamples();
  let droppedCount = 0;

  /** Sends a connection status update to the main thread. */
  function postStatus(status: string) {
    self.postMessage({ type: "status", status });
  }

  /** Sends a worker-level websocket or decode error to the main thread. */
  function postError(error: string) {
    self.postMessage({ type: "error", error });
  }

  /** Clears all staged payloads and lets the worker accept new websocket data. */
  function resetStagedPayloads(): void {
    structuralQueue.length = 0;
    latestDroppableByType.clear();
    structuralOverflowNotified = false;
    stagingSuspendedForResync = false;
    invalidateParameterStream();
  }

  /** Forgets rebuilt parameter state until the backend publishes a layout and keyframe again. */
  function invalidateParameterStream(): void {
    parameterStream.invalidate();
    parameterStateDelivery = null;
  }

  /**
   * Applies one parameter frame in arrival order, asking the backend for a keyframe when a gap
   * leaves the stream unable to apply deltas. Returns whether the frame went unused.
   */
  function receiveParameterFrame(frame: ParameterStateFrame): boolean {
    if (stagingSuspendedForResync) {
      droppedCount++;
      return true;
    }
    const outcome = parameterStream.apply(frame);
    if (outcome === "gap") requestParameterKeyframe();
    if (outcome !== "applied") {
      droppedCount++;
      return true;
    }
    const deliveryMessageId = nextDeliveryMessageId++;
    lastStagedDeliveryMessageId = deliveryMessageId;
    parameterStateDelivery = {
      postedAtMs: absolutePerformanceNowMs(),
      deliveryMessageId,
    };
    return false;
  }

  /**
   * Asks the backend to make its next parameter frame a keyframe, at most once per
   * {@link KEYFRAME_REQUEST_INTERVAL_MS}. A socket that is not open yet needs no request: the
   * resync after it connects brings a layout and keyframe anyway.
   */
  function requestParameterKeyframe(): void {
    const now = performance.now();
    if (
      lastKeyframeRequestMs !== null &&
      now - lastKeyframeRequestMs < KEYFRAME_REQUEST_INTERVAL_MS
    ) {
      return;
    }
    const request = { module: PARAMETER_KEYFRAME_REQUEST_MODULE, update: {} };
    if (runtimeMode === "embedded-demo") {
      // Submitting ticks the demo engine at once; deferring keeps that tick's publications from
      // being processed in the middle of the batch that revealed the gap.
      const generation = runtimeGeneration;
      queueMicrotask(() => {
        if (isRunning && generation === runtimeGeneration) {
          embeddedRuntime?.submit(request);
        }
      });
    } else if (socket?.readyState === WebSocket.OPEN) {
      socket.send(JSON.stringify(request));
    } else {
      return;
    }
    lastKeyframeRequestMs = now;
  }

  /** Returns a cross-context high-resolution timestamp in milliseconds. */
  function absolutePerformanceNowMs(): number {
    return performance.timeOrigin + performance.now();
  }

  /** Builds one queued decoded payload with timing and sequence diagnostics. */
  function createQueuedDecodedMessage(
    decoded: unknown,
    messageType: string,
  ): QueuedDecodedMessage {
    const deliveryMessageId = nextDeliveryMessageId++;
    lastStagedDeliveryMessageId = deliveryMessageId;
    return {
      data: decoded,
      postedAtMs: absolutePerformanceNowMs(),
      deliveryMessageId,
      messageType,
    };
  }

  /**
   * Keeps the newest snapshot of one droppable type for the next pull, returning whether
   * it replaced an older snapshot that will now never be delivered.
   */
  function stageSnapshot(
    payload: StagedSnapshot["payload"],
    messageType: string,
  ): boolean {
    if (stagingSuspendedForResync) {
      droppedCount++;
      return true;
    }

    const deliveryMessageId = nextDeliveryMessageId++;
    lastStagedDeliveryMessageId = deliveryMessageId;
    const replacedExisting = latestDroppableByType.has(messageType);
    if (replacedExisting) {
      droppedCount++;
    }
    latestDroppableByType.set(messageType, {
      payload,
      postedAtMs: absolutePerformanceNowMs(),
      deliveryMessageId,
      messageType,
    });
    return replacedExisting;
  }

  /** Decodes staged snapshots into pullable messages, skipping any that fail to decode. */
  function decodeStagedSnapshots(): QueuedDecodedMessage[] {
    const messages: QueuedDecodedMessage[] = [];
    for (const snapshot of latestDroppableByType.values()) {
      let decoded: unknown;
      if ("decoded" in snapshot.payload) {
        decoded = snapshot.payload.decoded;
      } else {
        const decodeStart = performance.now();
        try {
          decoded = decode(snapshot.payload.encoded);
        } catch (error) {
          postError(`CBOR decode error: ${error}`);
          continue;
        }
        const decodeElapsed = performance.now() - decodeStart;
        decodeTimeMs += decodeElapsed;
        recordSnapshotDecode(snapshot.messageType, decodeElapsed);
      }
      messages.push({
        data: decoded,
        postedAtMs: snapshot.postedAtMs,
        deliveryMessageId: snapshot.deliveryMessageId,
        messageType: snapshot.messageType,
      });
    }
    latestDroppableByType.clear();
    return messages;
  }

  /** Stages one decoded ordered payload for the next main-thread frame pull. */
  function stageDecodedMessage(decoded: unknown, messageType: string): boolean {
    if (stagingSuspendedForResync) {
      droppedCount++;
      return true;
    }

    const message = createQueuedDecodedMessage(decoded, messageType);

    if (structuralQueue.length >= STRUCTURAL_QUEUE_LIMIT) {
      droppedCount++;
      structuralQueue.length = 0;
      latestDroppableByType.clear();
      invalidateParameterStream();
      stagingSuspendedForResync = true;
      if (!structuralOverflowNotified) {
        structuralOverflowNotified = true;
        self.postMessage({
          type: "resyncRequired",
          reason: `Non-droppable websocket queue exceeded ${STRUCTURAL_QUEUE_LIMIT} messages`,
        });
      }
      return true;
    }

    structuralQueue.push(message);
    if (messageType === "CommandResult") {
      self.postMessage({ type: "commandResultReady" });
    }
    return false;
  }

  /**
   * Sends the staged websocket payload batch to the main thread. Snapshots ride in the
   * same batch as ordered messages so a command result is never applied before the state
   * the engine published ahead of it.
   */
  function postPulledMessageBatch(): void {
    const messages: unknown[] = structuralQueue.splice(
      0,
      structuralQueue.length,
    );
    messages.push(...decodeStagedSnapshots());

    const transfers: ArrayBuffer[] = [];
    const packedParameters = parameterStream.takePacked();
    if (packedParameters && parameterStateDelivery) {
      transfers.push(...parameterStateTransfers(packedParameters));
      messages.push({
        ...parameterStateDelivery,
        messageType: PARAMETER_STATE_TYPE,
        packedParameters,
      });
    }
    self.postMessage(
      {
        type: "messageBatch",
        messages,
      },
      { transfer: transfers },
    );
  }

  /** Removes transport heartbeat samples that never received a response. */
  function pruneExpiredHeartbeats(now = performance.now()): void {
    const cutoff = now - HEARTBEAT_EXPIRATION_MS;
    for (const [id, sentTime] of pendingHeartbeats) {
      if (sentTime < cutoff) {
        pendingHeartbeats.delete(id);
      }
    }
  }

  /** Sends one transport-owned heartbeat directly over the websocket connection. */
  function sendTransportHeartbeat(): void {
    if (socket?.readyState !== WebSocket.OPEN) return;

    const id = nextHeartbeatId;
    nextHeartbeatId =
      nextHeartbeatId >= Number.MAX_SAFE_INTEGER ? 1 : nextHeartbeatId + 1;
    pendingHeartbeats.set(id, performance.now());
    pruneExpiredHeartbeats();
    socket.send(
      JSON.stringify({
        type: TRANSPORT_HEARTBEAT_TYPE,
        data: { id },
      }),
    );
  }

  /** Starts periodic transport heartbeats for worker-side latency measurement. */
  function startHeartbeatTimer(): void {
    stopHeartbeatTimer();
    sendTransportHeartbeat();
    heartbeatTimer = setInterval(sendTransportHeartbeat, HEARTBEAT_INTERVAL_MS);
  }

  /** Stops periodic transport heartbeats and clears pending latency samples. */
  function stopHeartbeatTimer(): void {
    if (heartbeatTimer) {
      clearInterval(heartbeatTimer);
      heartbeatTimer = null;
    }
    pendingHeartbeats.clear();
  }

  /** Decode and stage one discriminator-prefixed engine publication. */
  function processEncodedPublication(bytes: Uint8Array): void {
    const processStart = performance.now();
    if (bytes.length < 2) return;

    rawCount++;
    const discriminator = bytes[0];
    const cborData = bytes.subarray(1);

    // Snapshots are decoded when pulled, so one superseded before the next pull is never
    // decoded and messages queued behind it are received without waiting on its decode.
    if (discriminator === DISCRIMINATOR_DROPPABLE) {
      const snapshotType = peekCborMessageType(cborData);
      if (snapshotType !== undefined && snapshotType !== PARAMETER_STATE_TYPE) {
        const wasDropped = stageSnapshot({ encoded: cborData }, snapshotType);
        const processElapsed = performance.now() - processStart;
        processingSamples.record(processElapsed, performance.now());
        recordTypeMetrics(snapshotType, undefined, processElapsed, wasDropped);
        return;
      }
    }

    const decodeStart = performance.now();
    let decoded: unknown;
    try {
      decoded = decode(cborData);
    } catch (error) {
      postError(`CBOR decode error: ${error}`);
      return;
    }
    const decodeElapsed = performance.now() - decodeStart;
    decodeTimeMs += decodeElapsed;

    const msgType = getMessageType(decoded);
    let wasDropped = false;
    if (msgType === TRANSPORT_HEARTBEAT_RESPONSE_TYPE) {
      const heartbeat = decoded as { data?: { id?: unknown } };
      const id = heartbeat.data?.id;
      if (typeof id === "number") {
        const sentTime = pendingHeartbeats.get(id);
        if (sentTime !== undefined) {
          self.postMessage({
            type: "latency",
            latency: performance.now() - sentTime,
          });
          pendingHeartbeats.delete(id);
        }
      }
    } else if (msgType === PARAMETER_STATE_TYPE) {
      wasDropped = receiveParameterFrame(
        (decoded as { data: ParameterStateFrame }).data,
      );
    } else if (discriminator === DISCRIMINATOR_DROPPABLE) {
      wasDropped = stageSnapshot({ decoded }, msgType);
    } else {
      if (msgType === PARAMETER_LAYOUT_TYPE && !stagingSuspendedForResync) {
        parameterStream.setLayout((decoded as { data: ParameterLayout }).data);
      }
      wasDropped = stageDecodedMessage(decoded, msgType);
    }

    const processElapsed = performance.now() - processStart;
    processingSamples.record(processElapsed, performance.now());
    recordTypeMetrics(msgType, decodeElapsed, processElapsed, wasDropped);
  }

  /** Opens the websocket, decodes binary CBOR messages, and forwards decoded events to the main thread. */
  function connect() {
    stopHeartbeatTimer();
    if (socket) {
      socket.close();
      socket = null;
    }
    dropSubmitsAwaitingOpen();

    postStatus(Status.Connecting);
    // A new connection may reach a different backend world, whose layouts and frames restart.
    invalidateParameterStream();

    const opened = new WebSocket(url);
    socket = opened;
    socket.binaryType = "arraybuffer";

    socket.onopen = () => {
      for (const submit of submitsAwaitingOpen) opened.send(submit);
      submitsAwaitingOpen = [];
      postStatus(Status.Connected);
      startHeartbeatTimer();
      // Signal main thread to send resync
      self.postMessage({ type: "connected" });
    };

    socket.onclose = (event: CloseEvent) => {
      stopHeartbeatTimer();
      dropSubmitsAwaitingOpen();
      postStatus(Status.Disconnected);
      socket = null;
      scheduleReconnect(reconnectDelayAfterClose(event.code));
    };

    socket.onerror = () => {
      postError("WebSocket error");
    };

    socket.onmessage = (event: MessageEvent<ArrayBuffer>) => {
      if (!(event.data instanceof ArrayBuffer)) return;
      processEncodedPublication(new Uint8Array(event.data));
    };
  }

  /**
   * Picks the reconnect delay for a socket that closed with `code`. A lagging disconnect retries
   * at once so the client resyncs promptly, but only if the previous one was outside the backoff
   * window; repeated lagging disconnects fall back to the normal delay so a client that cannot keep
   * up does not reconnect in a tight loop.
   */
  function reconnectDelayAfterClose(code: number): number {
    if (code !== LAGGING_CLIENT_CLOSE_CODE) return RECONNECT_DELAY_MS;
    const now = performance.now();
    const recentlyLagged =
      lastLaggingDisconnectMs !== null &&
      now - lastLaggingDisconnectMs < LAGGING_RECONNECT_BACKOFF_WINDOW_MS;
    lastLaggingDisconnectMs = now;
    return recentlyLagged ? RECONNECT_DELAY_MS : 0;
  }

  /** Schedules a single reconnect attempt after `delayMs` while the worker is still running. */
  function scheduleReconnect(delayMs: number) {
    if (reconnectTimer || !isRunning) return;
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null;
      if (isRunning) connect();
    }, delayMs);
  }

  /** Cancels any pending reconnect attempt. */
  function clearReconnectTimer() {
    if (reconnectTimer) {
      clearTimeout(reconnectTimer);
      reconnectTimer = null;
    }
  }

  const embeddedRuntime = createEmbeddedRuntime?.({
    postStatus,
    postError,
    processEncodedPublication,
    /** Ignore async demo initialization after a stop or replacement start. */
    isCurrent: (generation) => isRunning && generation === runtimeGeneration,
  });

  // Handle messages from main thread
  self.onmessage = (event: MessageEvent<EngineRuntimeWorkerRequest>) => {
    const msg = event.data;

    switch (msg.type) {
      case "start":
        runtimeMode = msg.config.mode;
        runtimeGeneration++;
        isRunning = true;
        resetStagedPayloads();
        if (msg.config.mode === "remote") {
          url = msg.config.websocketUrl;
          connect();
        } else {
          if (embeddedRuntime) {
            void embeddedRuntime.start(msg.config, runtimeGeneration);
          } else {
            postError("This build does not include the embedded demo engine");
            postStatus(Status.Disconnected);
          }
        }
        break;

      case "submit":
        if (runtimeMode === "embedded-demo") {
          embeddedRuntime?.submit(msg.data);
        } else if (socket?.readyState === WebSocket.OPEN) {
          socket.send(JSON.stringify(msg.data));
        } else if (socket?.readyState === WebSocket.CONNECTING) {
          submitsAwaitingOpen.push(JSON.stringify(msg.data));
        } else {
          // Between a close and the next reconnect there is no socket to send on or queue
          // behind. Report the drop so the sender stops waiting for a result.
          reportDroppedSubmit(msg.data);
        }
        break;

      case "stop":
        runtimeGeneration++;
        isRunning = false;
        clearReconnectTimer();
        stopHeartbeatTimer();
        embeddedRuntime?.stop();
        resetStagedPayloads();
        if (socket) {
          socket.close();
          socket = null;
        }
        submitsAwaitingOpen = [];
        break;

      case "pullFrame":
        postPulledMessageBatch();
        break;

      case "resumeAfterResyncRequest":
        resetStagedPayloads();
        break;

      case "apiRequest":
        if (runtimeMode === "embedded-demo" && embeddedRuntime) {
          void embeddedRuntime.answerApiRequest(msg.head, msg.body, msg.port);
        } else {
          msg.port.postMessage({
            status: 503,
            headers: [["content-type", "text/plain; charset=utf-8"]],
            body: new TextEncoder().encode("The demo engine is not running")
              .buffer,
          } satisfies DemoApiAnswer);
        }
        break;
    }
  };

  // Emit stats to main thread every second
  setInterval(() => {
    const now = performance.now();
    const byType: Record<
      string,
      {
        count: number;
        dropped: number;
        avgDecodeMs: number;
        avgProcessMs: number;
        ratePerSec: number;
      }
    > = {};

    for (const [type, m] of typeMetrics) {
      const windowElapsed = (now - m.windowStartMs) / 1000;
      byType[type] = {
        count: m.totalCount,
        dropped: m.droppedCount,
        avgDecodeMs: m.avgDecodeMs,
        avgProcessMs: m.avgProcessMs,
        ratePerSec: windowElapsed > 0 ? m.windowCount / windowElapsed : 0,
      };
    }

    const queueDepth =
      structuralQueue.length +
      latestDroppableByType.size +
      (parameterStream.pending ? 1 : 0);

    self.postMessage({
      type: "stats",
      data: {
        aggregate: {
          totalMessages: rawCount,
          droppedMessages: droppedCount,
          avgDecodeMs: rawCount > 0 ? decodeTimeMs / rawCount : 0,
          queueDepth,
          lastStagedDeliveryMessageId,
          parameterStream: { ...parameterStream.stats },
          processing: processingSamples.summarize(
            "nightfall:websocket.worker-processing",
            now,
          ),
        },
        byType,
        timestamp: now,
      },
    });
    embeddedRuntime?.postInfo();
  }, STATS_EMIT_INTERVAL_MS);
}
