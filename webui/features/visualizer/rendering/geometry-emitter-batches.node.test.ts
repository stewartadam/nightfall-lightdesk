// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/** Tests of how the GDTF geometry path batches and lights emitter pixels. */

import assert from "node:assert/strict";
import test from "node:test";
import { InstancedMesh, Matrix4, Vector3 } from "three/webgpu";
import {
  AxisType,
  type FixtureGeometry,
  type GeometryNode,
  GeometryType,
} from "../../../types";
import { EMITTER_RADIANCE } from "./emitter-radiance";
import { buildGeometryTree, updateEmitterColors } from "./geometry-builder";

/** Builds a geometry node at `x` metres along the bar, with its links filled in by `tree`. */
function node(
  name: string,
  geometryType: GeometryType,
  x: number,
  options: Partial<GeometryNode> = {},
): GeometryNode {
  return {
    name,
    geometryType,
    transform: {
      elements: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, 0, -0.05, 1],
    },
    parentIndex: -1,
    children: [],
    ...options,
  };
}

/** Links nodes given as `[node, parentIndex]` pairs into a single-root geometry tree. */
function tree(entries: Array<[GeometryNode, number]>): FixtureGeometry {
  const nodes = entries.map(([entry, parentIndex]) => ({
    ...entry,
    parentIndex,
    children: [] as number[],
  }));
  nodes.forEach((entry, index) => {
    if (entry.parentIndex >= 0) nodes[entry.parentIndex].children.push(index);
  });
  return { nodes, roots: [0] };
}

/** A bar body with `count` pixel beams spaced 0.1 m apart. */
function pixelBar(count: number): FixtureGeometry {
  return tree([
    [node("Body", GeometryType.Generic, 0), -1],
    ...Array.from({ length: count }, (_, index): [GeometryNode, number] => [
      node(`Pixel ${index + 1}`, GeometryType.Beam, index * 0.1, {
        controlledElement: `Pixel ${index + 1}`,
      }),
      0,
    ]),
  ]);
}

/** Returns the instanced meshes a fixture group draws. */
function instancedMeshes(
  instance: ReturnType<typeof buildGeometryTree>,
): InstancedMesh[] {
  const meshes: InstancedMesh[] = [];
  instance.group.traverse((child) => {
    if (child instanceof InstancedMesh) meshes.push(child);
  });
  return meshes;
}

/** Pixels on one rigid body draw as one instanced mesh, each at its own pixel's place. */
test("pixels that move together draw as one instanced mesh", () => {
  const instance = buildGeometryTree("bar", pixelBar(4));
  const [batch, ...others] = instancedMeshes(instance);
  assert.equal(others.length, 0);
  assert.equal(batch.count, 4);
  instance.group.updateWorldMatrix(true, true);
  const instanceMatrix = new Matrix4();
  for (const [index, emitter] of [...instance.emitters.values()].entries()) {
    assert.equal(emitter.mesh.visible, false);
    batch.getMatrixAt(index, instanceMatrix);
    const drawn = new Vector3()
      .setFromMatrixPosition(instanceMatrix)
      .applyMatrix4(batch.parent!.matrixWorld);
    const own = new Vector3().setFromMatrixPosition(emitter.mesh.matrixWorld);
    assert.ok(drawn.distanceTo(own) < 1e-9, `pixel ${index + 1} moved`);
  }
});

/** A pixel's DMX color reaches its instance as HDR radiance in linear space. */
test("pixel colors reach the batch at emitter radiance", () => {
  const instance = buildGeometryTree("bar", pixelBar(2), [], 0.5);
  updateEmitterColors(
    instance,
    new Map([["Pixel 2", { red: 1, green: 0, blue: 0, intensity: 0.25 }]]),
  );
  const colors = instancedMeshes(instance)[0].instanceColor!.array;
  assert.deepEqual(Array.from(colors.slice(0, 3)), [0, 0, 0]);
  assert.deepEqual(
    Array.from(colors.slice(3, 6)),
    [0.25 * EMITTER_RADIANCE * 0.5, 0, 0].map(Math.fround),
  );
});

/** Pixels under different joints move apart, so each keeps drawing its own mesh. */
test("pixels on separate joints are not batched", () => {
  const instance = buildGeometryTree(
    "heads",
    tree([
      [node("Bar", GeometryType.Generic, 0), -1],
      [
        node("Head 1", GeometryType.Axis, -0.2, {
          axes: [AxisType.Tilt],
          controlledElement: "Head 1",
        }),
        0,
      ],
      [
        node("Head 2", GeometryType.Axis, 0.2, {
          axes: [AxisType.Tilt],
          controlledElement: "Head 2",
        }),
        0,
      ],
      [
        node("Lens 1", GeometryType.Beam, 0, { controlledElement: "Head 1" }),
        1,
      ],
      [
        node("Lens 2", GeometryType.Beam, 0, { controlledElement: "Head 2" }),
        2,
      ],
    ]),
  );
  assert.equal(instancedMeshes(instance).length, 0);
  for (const emitter of instance.emitters.values()) {
    assert.equal(emitter.mesh.visible, true);
  }
});
