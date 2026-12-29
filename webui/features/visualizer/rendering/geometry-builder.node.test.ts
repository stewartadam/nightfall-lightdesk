// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/** Tests of the stand-in shapes drawn for GDTF models without a mesh. */

import assert from "node:assert/strict";
import test from "node:test";
import { Box3, Vector3 } from "three/webgpu";
import {
  type FixtureGeometry,
  GeometryType,
  PrimitiveType,
} from "../../../types";
import { buildGeometryTree } from "./geometry-builder";

/** Builds a fixture that is one meshless model of 0.4 x 0.3 x 0.2 m. */
function singleModel(primitive_type: PrimitiveType): FixtureGeometry {
  return {
    nodes: [
      {
        name: "Body",
        geometry_type: GeometryType.Generic,
        transform: {
          elements: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1],
        },
        model: {
          name: "Body",
          primitive_type,
          length: 0.4,
          width: 0.3,
          height: 0.2,
        },
        parent_index: -1,
        children: [],
      },
    ],
    roots: [0],
  };
}

/** GDTF 1.1 fixture parts are drawn at the size the profile declares, like the 1.0 parts. */
test("GDTF 1.1 primitives keep their declared size", () => {
  /** Measures the drawn stand-in for `primitive`. */
  const size = (primitive: PrimitiveType) =>
    new Box3()
      .setFromObject(buildGeometryTree("body", singleModel(primitive)).group)
      .getSize(new Vector3())
      .toArray()
      .map((length) => Math.round(length * 1000) / 1000);
  for (const [current, original] of [
    [PrimitiveType.Base1_1, PrimitiveType.Base],
    [PrimitiveType.Conventional1_1, PrimitiveType.Conventional],
    [PrimitiveType.Scanner1_1, PrimitiveType.Scanner],
  ]) {
    assert.deepEqual(size(current), size(original), current);
  }
  assert.notDeepEqual(
    size(PrimitiveType.Base1_1),
    size(PrimitiveType.Undefined),
  );
});
