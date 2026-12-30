// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/** Tests of how the GDTF geometry path batches and lights emitter pixels. */

import assert from "node:assert/strict";
import test from "node:test";
import {
  InstancedMesh,
  Matrix4,
  type MeshBasicMaterial,
  Vector3,
} from "three/webgpu";
import {
  AxisType,
  type FixtureGeometry,
  type GeometryNode,
  GeometryType,
  PrimitiveType,
} from "../../../types";
import { EMITTER_RADIANCE } from "./emitter-radiance";
import {
  buildGeometryTree,
  disposeFixtureInstance,
  updateEmitterColors,
} from "./geometry-builder";

/** Builds a geometry node at `x` metres along the bar, with its links filled in by `tree`. */
function node(
  name: string,
  geometryType: GeometryType,
  x: number,
  options: Partial<GeometryNode> = {},
): GeometryNode {
  return {
    name,
    geometry_type: geometryType,
    transform: {
      elements: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, 0, -0.05, 1],
    },
    parent_index: -1,
    children: [],
    ...options,
  };
}

/** Links nodes given as `[node, parentIndex]` pairs into a single-root geometry tree. */
function tree(entries: Array<[GeometryNode, number]>): FixtureGeometry {
  const nodes = entries.map(([entry, parentIndex]) => ({
    ...entry,
    parent_index: parentIndex,
    children: [] as number[],
  }));
  nodes.forEach((entry, index) => {
    if (entry.parent_index >= 0) nodes[entry.parent_index].children.push(index);
  });
  return { nodes, roots: [0] };
}

/** A bar body with `count` pixel beams spaced 0.1 m apart. */
function pixelBar(count: number): FixtureGeometry {
  return tree([
    [node("Body", GeometryType.Generic, 0), -1],
    ...Array.from({ length: count }, (_, index): [GeometryNode, number] => [
      node(`Pixel ${index + 1}`, GeometryType.Beam, index * 0.1, {
        controlled_element: `Pixel ${index + 1}`,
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

/** Returns a bar of `count` box pixels 0.1 m apart, each 0.05 m wide. */
function boxPixelBar(count: number): FixtureGeometry {
  const geometry = pixelBar(count);
  for (const entry of geometry.nodes) {
    if (entry.geometry_type !== GeometryType.Beam) continue;
    entry.model = {
      name: "Cell",
      primitive_type: PrimitiveType.Cube,
      length: 0.05,
      width: 0.02,
      height: 0.03,
    };
  }
  return geometry;
}

/** An even row of box pixels emits through one prefiltered surface; its cells stay dark. */
test("an even row of box pixels emits through a filtered row", () => {
  const instance = buildGeometryTree("bar", boxPixelBar(8), [], 0.5);
  const [batch] = instance.emitterBatches ?? [];
  assert.ok(batch?.filteredRow, "expected a filtered row");
  assert.ok(instance.group.getObjectByName("FilteredEmitterRow"));
  const cellMaterial = batch.mesh.material as MeshBasicMaterial;
  assert.deepEqual(cellMaterial.color.toArray(), [0, 0, 0]);
  assert.deepEqual(
    batch.filteredRow.mesh.material.color.toArray(),
    [0.5, 0.5, 0.5],
  );
  disposeFixtureInstance(instance);
});

/** Cells that don't form one even row, like a grid, keep emitting from their own faces. */
test("pixels off a single even row are not filtered", () => {
  const geometry = boxPixelBar(4);
  geometry.nodes[2].transform.elements[13] = 0.1;
  const instance = buildGeometryTree("grid", geometry);
  const [batch] = instance.emitterBatches ?? [];
  assert.equal(batch.filteredRow, undefined);
  assert.equal(instance.group.getObjectByName("FilteredEmitterRow"), undefined);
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
          controlled_element: "Head 1",
        }),
        0,
      ],
      [
        node("Head 2", GeometryType.Axis, 0.2, {
          axes: [AxisType.Tilt],
          controlled_element: "Head 2",
        }),
        0,
      ],
      [
        node("Lens 1", GeometryType.Beam, 0, { controlled_element: "Head 1" }),
        1,
      ],
      [
        node("Lens 2", GeometryType.Beam, 0, { controlled_element: "Head 2" }),
        2,
      ],
    ]),
  );
  assert.equal(instancedMeshes(instance).length, 0);
  for (const emitter of instance.emitters.values()) {
    assert.equal(emitter.mesh.visible, true);
  }
});
