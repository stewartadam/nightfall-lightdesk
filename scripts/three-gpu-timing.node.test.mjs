// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { RendererInspector } from "three/examples/jsm/inspector/RendererInspector.js";
import { WebGPURenderer } from "three/webgpu";

const UPGRADE_HINT =
  "webui/features/visualizer/rendering/gpu-frame-timer.ts and renderer.ts " +
  "depend on this three.js member; update the GPU timing code after a three upgrade";

/**
 * GPU timing reads inspector frame members that @types/three does not
 * declare, so the compiler cannot catch their removal. This fails with an
 * actionable message when an upgrade drops or renames any of them, instead of
 * timing silently vanishing.
 */
test("three exposes the members visualizer GPU timing depends on", () => {
  const backend = new WebGPURenderer({ canvas: {} }).backend;
  for (const method of ["beginTimer", "endTimer", "resolveTimestamps"]) {
    assert.equal(
      typeof backend[method],
      "function",
      `backend.${method} missing: ${UPGRADE_HINT}`,
    );
  }
  const inspector = new RendererInspector();
  assert.ok(
    Array.isArray(inspector.frames),
    `RendererInspector.frames missing: ${UPGRADE_HINT}`,
  );
  /** Reads one inspector source file from the installed three package. */
  const source = (name) =>
    readFileSync(
      new URL(
        `../node_modules/three/examples/jsm/inspector/${name}.js`,
        import.meta.url,
      ),
      "utf8",
    );
  assert.match(
    source("Inspector"),
    /class Inspector extends RendererInspector/,
    `Inspector no longer extends RendererInspector: ${UPGRADE_HINT}`,
  );
  for (const member of [
    /frame\.gpuSpanTime =/,
    /stats\.gpuNotAvailable = true/,
    /frame\.renders\.push/,
    /frame\.computes\.push/,
    /frameId/,
  ]) {
    assert.match(
      source("RendererInspector"),
      member,
      `RendererInspector no longer sets ${member.source}: ${UPGRADE_HINT}`,
    );
  }
});
