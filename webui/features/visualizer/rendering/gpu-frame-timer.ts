// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { InspectorBase } from "three/webgpu";
import { getLogger } from "../../../lib/logger";

const log = getLogger(import.meta.url);

/** Consecutive failed readbacks tolerated before GPU timing is disabled. */
export const MAX_READBACK_RETRIES = 5;
/** First retry delay after a failed readback; doubles per consecutive failure. */
export const READBACK_RETRY_BASE_MS = 1000;
/** Ceiling on the retry delay so a transient fault recovers within a bounded time. */
const READBACK_RETRY_MAX_MS = 30_000;

/** One resolved frame's GPU work, grouped by render target or compute operation. */
export interface GpuTimingSample {
  id: number;
  milliseconds: number;
  passes?: Record<string, number>;
}

/**
 * What three resolves a GPU timer with, in milliseconds. `start` and `end`
 * are GPU timestamps that only compare with each other, and are `null` on
 * WebGL and for a timer that covered no pass. `delta` is the time from the
 * first pass's start to the last pass's end.
 */
export interface GpuTimerResult {
  start: number | null;
  end: number | null;
  delta: number;
}

/**
 * The renderer members GPU timing uses. `beginTimer` and `endTimer` are the
 * backend calls behind three's `GPUTimer`, used directly so tests can time a
 * fake backend without a GPU device. A timer resolves with `null` when its
 * queries could not be read back.
 */
export interface TimestampRenderer {
  backend: {
    /** Starts a timer over the passes issued until `endTimer`; `null` without timestamp queries. */
    beginTimer(): object | null;
    endTimer(timer: object | null): Promise<GpuTimerResult | null>;
    /** Reads back finished queries. Three also calls this once per animation frame. */
    resolveTimestamps(): void;
  };
  inspector?: InspectorBase;
}

/** One timed render or compute pass of a sampled frame. */
export interface TimedPass {
  label: string;
  /** Index of the pass that was open when this one began, such as the scene render around a shadow map. */
  parent?: number;
  /** `null` when the pass's queries could not be read back. */
  result: GpuTimerResult | null;
}

/**
 * Adds up each label's own GPU time. A pass's timer also covers the passes
 * nested inside it, so nested time is subtracted from the enclosing pass. With
 * GPU timestamps, each pass counts only from the end of the pass before it,
 * because a tile-based GPU can start one pass while the previous one is still
 * shading and would otherwise count that wait twice.
 */
export function sumPassTimes(
  passes: readonly TimedPass[],
): Record<string, number> | undefined {
  const children = new Map<number | undefined, number[]>();
  passes.forEach((pass, index) => {
    const siblings = children.get(pass.parent) ?? [];
    siblings.push(index);
    children.set(pass.parent, siblings);
  });
  const totals: Record<string, number> = {};
  /** Totals the given sibling passes and returns the time they took after `floor`. */
  const visit = (indices: readonly number[], floor: number): number => {
    const timed = indices
      .filter((index) => passes[index].result !== null)
      .sort(
        (a, b) =>
          (passes[a].result?.start ?? 0) - (passes[b].result?.start ?? 0),
      );
    let previousEnd = floor;
    let total = 0;
    for (const index of timed) {
      const { start, end, delta } = passes[index].result!;
      let duration = delta;
      let nestedFloor = Number.NEGATIVE_INFINITY;
      if (start !== null && end !== null) {
        nestedFloor = Math.max(start, previousEnd);
        previousEnd = Math.max(end, nestedFloor);
        duration = previousEnd - nestedFloor;
      }
      const nested = visit(children.get(index) ?? [], nestedFloor);
      const own = Math.max(0, duration - nested);
      if (Number.isFinite(own)) {
        const label = passes[index].label;
        totals[label] = (totals[label] ?? 0) + own;
      }
      total += duration;
    }
    return total;
  };
  visit(children.get(undefined) ?? [], Number.NEGATIVE_INFINITY);
  return Object.keys(totals).length ? totals : undefined;
}

/**
 * Times each render and compute pass of the frame being sampled, without the
 * full inspector's UI or frame history. Outside a sampled frame it starts no
 * timers, so the backend allocates no queries.
 */
class GpuPassTimers extends InspectorBase {
  private backend: TimestampRenderer["backend"] | undefined;
  /** Passes begun and not yet finished, innermost last. */
  private readonly open: { uid: string; index: number; timer: object }[] = [];
  private passes: {
    label: string;
    parent?: number;
    result: Promise<GpuTimerResult | null>;
  }[] = [];

  /** Starts timing the passes of one frame on the given backend. */
  start(backend: TimestampRenderer["backend"]): void {
    this.backend = backend;
    this.passes = [];
  }

  /**
   * Stops timing and resolves with each label's GPU time once the frame's
   * queries are read back. Ends any pass a failed render left open, so its
   * timer does not keep later frames allocating queries.
   */
  stop(): Promise<Record<string, number> | undefined> {
    while (this.open.length > 0) this.endInnermost();
    const passes = this.passes;
    this.passes = [];
    this.backend = undefined;
    return Promise.all(passes.map((pass) => pass.result)).then((results) =>
      sumPassTimes(
        passes.map(({ label, parent }, index) => ({
          label,
          parent,
          result: results[index],
        })),
      ),
    );
  }

  /** Labels a render pass with its named output texture. */
  override beginRender(
    ...[uid, scene, , target]: Parameters<InspectorBase["beginRender"]>
  ): void {
    this.beginPass(uid, target?.texture.name || scene.name || "output");
  }

  /** Ends the render pass's timer, along with any pass still open inside it. */
  override finishRender(
    ...[uid]: Parameters<InspectorBase["finishRender"]>
  ): void {
    this.finishPass(uid);
  }

  /** Labels a compute pass with its kernel, including clustered-light assignment. */
  override beginCompute(
    ...[uid, node]: Parameters<InspectorBase["beginCompute"]>
  ): void {
    this.beginPass(uid, node.name || "compute");
  }

  /** Ends the compute pass's timer, along with any pass still open inside it. */
  override finishCompute(
    ...[uid]: Parameters<InspectorBase["finishCompute"]>
  ): void {
    this.finishPass(uid);
  }

  /** Starts a timer for one pass while a frame is being sampled. */
  private beginPass(uid: string, label: string): void {
    const timer = this.backend?.beginTimer();
    if (!timer) return;
    this.passes.push({
      label,
      parent: this.open[this.open.length - 1]?.index,
      result: Promise.resolve(null),
    });
    this.open.push({ uid, index: this.passes.length - 1, timer });
  }

  /** Ends the pass with the given id. Ids of passes that were never timed are ignored. */
  private finishPass(uid: string): void {
    let depth = this.open.length - 1;
    while (depth >= 0 && this.open[depth].uid !== uid) depth--;
    if (depth < 0) return;
    while (this.open.length > depth) this.endInnermost();
  }

  /** Ends the innermost open pass and keeps the promise of its timing. */
  private endInnermost(): void {
    const pass = this.open.pop();
    if (pass && this.backend)
      this.passes[pass.index].result = this.backend.endTimer(pass.timer);
  }
}

/** The timing-bearing subset of the frame records three's inspector keeps. */
export interface InspectorGpuFrame {
  frameId: number;
  /** GPU time covered by the frame's passes, set once all of its timers are read back. */
  gpuSpanTime?: number;
  renders: { gpuNotAvailable?: boolean }[];
  computes: { gpuNotAvailable?: boolean }[];
}

/**
 * Reuses the inspector's own per-frame GPU time, the time covered by the
 * frame's render and compute passes. Returns `undefined` while no frame has
 * resolved yet, and `null` when the newest resolved frame reports that GPU
 * timing is unavailable.
 */
export function readInspectorGpuSample(
  frames: readonly InspectorGpuFrame[],
): { id: number; milliseconds: number } | null | undefined {
  for (let i = frames.length - 1; i >= Math.max(0, frames.length - 60); i--) {
    const frame = frames[i];
    const milliseconds = frame.gpuSpanTime;
    if (milliseconds === undefined) continue;
    // A frame that issued no pass resolves at once and measured nothing.
    if (frame.renders.length + frame.computes.length === 0) continue;
    if (
      frame.renders.some((pass) => pass.gpuNotAvailable) ||
      frame.computes.some((pass) => pass.gpuNotAvailable)
    )
      return null;
    return !Number.isFinite(milliseconds) || milliseconds < 0
      ? undefined
      : { id: frame.frameId, milliseconds };
  }
  return undefined;
}

/**
 * Measures GPU execution without awaiting readback in the animation loop.
 * Only one frame is timed per pending readback, so a slow GPU cannot create
 * an unbounded promise queue or mix several frames into one duration. A
 * frame's time runs from the start of its first pass to the end of its last.
 */
export class GpuFrameTimer {
  private pending = false;
  /** The backend timer of the frame being sampled, between `begin` and `end`. */
  private frameTimer: object | null = null;
  private disposed = false;
  /** Set once consecutive readback failures exceed the retry budget. */
  private exhausted = false;
  private consecutiveFailures = 0;
  /** Backoff chosen by a failed readback, applied on the next `begin` using its clock. */
  private pendingBackoffMs: number | undefined;
  private supported: boolean | undefined;
  private latest: number | undefined;
  private sampleId = 0;
  private readonly passTimers = new GpuPassTimers();
  private passes: Record<string, number> | undefined;
  private nextSampleAt = -Infinity;

  /** Bounds query mapping overhead independently of the display's refresh rate. */
  constructor(private readonly sampleIntervalMs = 100) {}

  /**
   * Whether GPU samples are currently expected to arrive. False when the
   * device lacks timestamp queries, while recovering from a failed readback,
   * after retries are exhausted, or once disposed, so callers can stop
   * waiting for samples instead of treating their absence as zero cost.
   */
  get available(): boolean {
    return (
      !this.disposed &&
      !this.exhausted &&
      this.consecutiveFailures === 0 &&
      this.supported !== false
    );
  }

  /** Reports the last completed GPU sample; unavailable timing is never zero. */
  get sample(): GpuTimingSample | undefined {
    return this.latest === undefined
      ? undefined
      : {
          id: this.sampleId,
          milliseconds: this.latest,
          ...(this.passes ? { passes: this.passes } : {}),
        };
  }

  /**
   * The per-frame value renderers hand to instrumentation: the latest sample
   * (possibly repeated, since sampling is throttled), `undefined` before the
   * first sample completes, or `null` once timing is unavailable so the
   * consumer drops averages built from samples that will not be refreshed.
   */
  get reading(): GpuTimingSample | null | undefined {
    return this.available ? this.sample : null;
  }

  /** Starts timing the frame about to render, but only when the previous sample has finished. */
  begin(renderer: TimestampRenderer, now = performance.now()): void {
    if (renderer.inspector?.constructor === InspectorBase)
      renderer.inspector = this.passTimers;
    // Three reads queries back once per animation frame. Asking again keeps a
    // pending sample moving when frames render outside an animation loop.
    if (this.pending) renderer.backend.resolveTimestamps();
    if (this.pendingBackoffMs !== undefined && !this.pending) {
      this.nextSampleAt = now + this.pendingBackoffMs;
      this.pendingBackoffMs = undefined;
    }
    if (
      this.disposed ||
      this.exhausted ||
      this.pending ||
      now < this.nextSampleAt
    )
      return;
    this.frameTimer = renderer.backend.beginTimer();
    this.supported = this.frameTimer !== null;
    if (this.frameTimer === null) return;
    this.nextSampleAt = now + this.sampleIntervalMs;
    this.passTimers.start(renderer.backend);
  }

  /** Starts bounded asynchronous readback after all passes of the frame are submitted. */
  end(renderer: TimestampRenderer): void {
    const frameTimer = this.frameTimer;
    if (frameTimer === null) return;
    this.frameTimer = null;
    this.pending = true;
    const passes = this.passTimers.stop();
    const frame = renderer.backend.endTimer(frameTimer);
    // Starts the readback now instead of at three's next animation frame.
    renderer.backend.resolveTimestamps();
    void Promise.all([frame, passes])
      .then(([frame, passes]) => {
        if (frame === null)
          throw new Error("The frame's GPU timestamp queries were lost");
        this.consecutiveFailures = 0;
        const milliseconds = frame.delta;
        if (
          !this.disposed &&
          Number.isFinite(milliseconds) &&
          milliseconds >= 0
        ) {
          this.latest = milliseconds;
          this.passes = passes;
          this.sampleId++;
        }
      })
      .catch((error: unknown) => this.recordReadbackFailure(error))
      .finally(() => {
        this.pending = false;
      });
  }

  /**
   * Clears the stale sample after a failed readback and schedules a retry
   * with exponential backoff. Device loss or failed mapping must not break
   * playback, so timing is disabled after {@link MAX_READBACK_RETRIES}
   * consecutive failures. Logs only the first failure of each failing streak
   * and the final give-up, never once per retry.
   */
  private recordReadbackFailure(error: unknown): void {
    this.latest = undefined;
    this.passes = undefined;
    if (this.disposed) return;
    this.consecutiveFailures++;
    if (this.consecutiveFailures === 1)
      log.warn("GPU timestamp readback failed; retrying with backoff", {
        error,
      });
    if (this.consecutiveFailures > MAX_READBACK_RETRIES) {
      this.exhausted = true;
      log.warn(
        `GPU timing disabled after ${this.consecutiveFailures} consecutive readback failures`,
      );
      return;
    }
    this.pendingBackoffMs = Math.min(
      READBACK_RETRY_BASE_MS * 2 ** (this.consecutiveFailures - 1),
      READBACK_RETRY_MAX_MS,
    );
  }

  /**
   * Stops sampling and drops the last sample. A readback still in flight is
   * left to three, which waits for it before it destroys the query buffers
   * when the renderer is disposed.
   */
  dispose(): void {
    this.disposed = true;
    this.latest = undefined;
    this.passes = undefined;
  }
}
