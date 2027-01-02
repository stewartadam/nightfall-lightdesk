// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Identifies changes to a fixture’s geometry and media that require the
 * visualizer to replace its cached model.
 */

import type { RenderableFixture } from "./types";

/** Rebuild a primitive fixture when its archive URLs arrive or its profile changes. */
export function buildGeometrySignature(fixture: RenderableFixture): string {
  const geometry = fixture.geometry;
  if (!geometry) {
    return "";
  }

  const meshResourceCount = geometry.mesh_resources
    ? Object.keys(geometry.mesh_resources).length
    : 0;
  return `${JSON.stringify(geometry.media)}|v:${geometry.gdtf_revision ?? ""}|n:${geometry.nodes.length}|r:${geometry.roots.length}|m:${meshResourceCount}`;
}
