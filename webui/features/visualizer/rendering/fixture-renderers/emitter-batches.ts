// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  InstancedMesh,
  Matrix4,
  type Mesh,
  MeshBasicMaterial,
  type Object3D,
} from "three/webgpu";
import { excludeFromSelection } from "../../model/selection-exclusion";

/** One shared instanced draw and the hidden per-cell meshes whose colors it mirrors. */
export interface EmitterBatch {
  mesh: InstancedMesh;
  sources: Mesh[];
}

/**
 * Batches identical cells that move rigidly with `parent` while retaining individual selection
 * proxies. Cells may sit anywhere below `parent`; each instance takes the cell's current pose
 * relative to it, so the batch only stays correct while nothing between them moves.
 * `displayGain` scales every instance color, letting renderers without bloom tame HDR emitters.
 */
export function createEmitterBatches(
  parent: Object3D,
  sets: Mesh[][],
  displayGain = 1,
): EmitterBatch[] {
  parent.updateWorldMatrix(true, true);
  const toParent = new Matrix4().copy(parent.matrixWorld).invert();
  const relative = new Matrix4();
  return sets
    .filter((sources) => sources.length > 0)
    .map((sources) => {
      const material = new MeshBasicMaterial({ vertexColors: true });
      material.color.setScalar(displayGain);
      const mesh = new InstancedMesh(
        sources[0].geometry,
        material,
        sources.length,
      );
      mesh.name = `${sources[0].name}Instances`;
      excludeFromSelection(mesh);
      for (let i = 0; i < sources.length; i++) {
        const source = sources[i];
        relative.multiplyMatrices(toParent, source.matrixWorld);
        mesh.setMatrixAt(i, relative);
        mesh.setColorAt(i, (source.material as MeshBasicMaterial).color);
        source.userData.visualizerOutlineOnly = true;
        excludeFromSelection(source);
        source.visible = false;
      }
      mesh.instanceMatrix.needsUpdate = true;
      mesh.instanceColor!.needsUpdate = true;
      parent.add(mesh);
      return { mesh, sources };
    });
}

/**
 * Copies independent emitter colors into shared GPU buffers without changing their selection proxies.
 * A batch re-uploads only when at least one stored color actually changed.
 */
export function updateEmitterBatches(data: {
  emitterBatches: EmitterBatch[];
}): void {
  for (const { mesh, sources } of data.emitterBatches) {
    const colors = mesh.instanceColor!;
    const array = colors.array;
    let changed = false;
    for (let i = 0; i < sources.length; i++) {
      const { r, g, b } = (sources[i].material as MeshBasicMaterial).color;
      const offset = i * 3;
      // The buffer holds float32 values, so compare after the same rounding.
      if (
        array[offset] === Math.fround(r) &&
        array[offset + 1] === Math.fround(g) &&
        array[offset + 2] === Math.fround(b)
      )
        continue;
      colors.setXYZ(i, r, g, b);
      changed = true;
    }
    if (changed) colors.needsUpdate = true;
  }
}
