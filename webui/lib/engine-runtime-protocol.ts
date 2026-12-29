// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/** Selects the host adapter used by the engine runtime worker. */
export type EngineRuntimeConfig =
  | {
      mode: "remote";
      websocketUrl: string;
      /** Subprotocol the engine must accept; any engine will do when absent. */
      engineProtocol?: string;
    }
  | {
      mode: "embedded-demo";
      sampleId: string;
      showfileUrl: string;
    };

/** What the embedded engine reports about its sample and most recent tick. */
export interface EmbeddedEngineInfo {
  sample_id: string;
  tick_count: number;
  requested_delta_ms: number;
  applied_delta_ms: number;
  max_delta_ms: number;
}

/** Browser-engine measurements exposed for feasibility tests and diagnostics. */
export interface BrowserDemoRuntimeInfo {
  adapter: "embedded-demo";
  engine: EmbeddedEngineInfo;
  initMs: number;
  tickRateHz: number;
  tickAverageMs: number;
  tickMaxMs: number;
  wasmMemoryBytes: number;
}

/** Commands accepted by the engine runtime worker independent of its host adapter. */
export type EngineRuntimeWorkerRequest =
  | { type: "start"; config: EngineRuntimeConfig }
  | { type: "submit"; data: string | object }
  | { type: "stop" }
  | { type: "pullFrame" }
  | { type: "resumeAfterResyncRequest" };
