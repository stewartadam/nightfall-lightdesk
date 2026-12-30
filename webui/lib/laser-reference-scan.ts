// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { loadedWasmBridge } from "./wasm-module";

/** Fixed virtual paths shared with the native scan processor. */
export type LaserReferencePattern = "fan" | "circle" | "disconnected";

/**
 * Returns a complete cycle as [x, y, blanked] triples, or null while the
 * visualizer loads the bridge. Cache the result per pattern for rendering.
 * Both endpoint blanking flags must be zero to draw a segment.
 */
export function laserReferenceScan(
  pattern: LaserReferencePattern,
): Float32Array | null {
  return loadedWasmBridge()?.laser_reference_scan(pattern) ?? null;
}
