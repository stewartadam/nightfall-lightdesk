// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  BoxGeometry,
  InstancedMesh,
  Matrix4,
  type Mesh,
  MeshBasicMaterial,
  type Object3D,
  Quaternion,
  Vector3,
} from "three/webgpu";
import { excludeFromSelection } from "../../model/selection-exclusion";
import { FilteredEmitterRow } from "../effects/filtered-emitter-row";

/** One shared instanced draw and the hidden per-cell meshes whose colors it mirrors. */
export interface EmitterBatch {
  mesh: InstancedMesh;
  sources: Mesh[];
  /** Prefiltered luminous surface that draws a regular row's emission in place of its cells. */
  filteredRow?: FilteredEmitterRow;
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
  for (const batch of data.emitterBatches) {
    const { mesh, sources } = batch;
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
    if (!changed) continue;
    if (batch.filteredRow) batch.filteredRow.update(array);
    else colors.needsUpdate = true;
  }
}

/** Largest positional error, as a share of the cell spacing, still treated as a regular row. */
const ROW_TOLERANCE = 0.001;

/**
 * Draws a batch's emission through a prefiltered row when its cells are box faces evenly
 * spaced along their own width axis, all turned the same way, so dense pixel rows don't
 * alias at a distance. The cells stay as dark lenses; the row carries their light.
 *
 * Returns the row, or `undefined` and leaves the batch unchanged for any other arrangement.
 */
export function filterRegularRow(
  batch: EmitterBatch,
  displayGain = 1,
): FilteredEmitterRow | undefined {
  const { mesh } = batch;
  if (mesh.count < 2 || !(mesh.geometry instanceof BoxGeometry)) return;
  const matrix = new Matrix4();
  const rotation = new Quaternion();
  const scale = new Vector3();
  const positions: Vector3[] = [];
  let firstRotation: Quaternion | undefined;
  for (let i = 0; i < mesh.count; i++) {
    mesh.getMatrixAt(i, matrix);
    const position = new Vector3();
    matrix.decompose(position, rotation, scale);
    if (
      Math.abs(scale.x - 1) + Math.abs(scale.y - 1) + Math.abs(scale.z - 1) >
      1e-6
    )
      return;
    if (!firstRotation) firstRotation = rotation.clone();
    else if (Math.abs(firstRotation.dot(rotation)) < 1 - 1e-9) return;
    positions.push(position);
  }
  // Express the cells in their own frame, where a row runs along X.
  const toCell = firstRotation!.clone().invert();
  const local = positions.map((position) =>
    position.clone().applyQuaternion(toCell),
  );
  const first = local[0];
  const spacing = local[1].x - first.x;
  const { width, height, depth } = mesh.geometry.parameters;
  if (spacing <= 0 || width > spacing) return;
  const tolerance = spacing * ROW_TOLERANCE;
  const regular = local.every(
    (position, index) =>
      Math.abs(position.x - first.x - index * spacing) <= tolerance &&
      Math.abs(position.y - first.y) <= tolerance &&
      Math.abs(position.z - first.z) <= tolerance,
  );
  if (!regular) return;

  const row = new FilteredEmitterRow(mesh.count, spacing, width, height, depth);
  row.mesh.position
    .copy(positions[0])
    .lerp(positions[positions.length - 1], 0.5);
  row.mesh.quaternion.copy(firstRotation!);
  row.mesh.material.color.setScalar(displayGain);
  mesh.parent?.add(row.mesh);
  (mesh.material as MeshBasicMaterial).color.setScalar(0);
  row.update(mesh.instanceColor!.array);
  batch.filteredRow = row;
  return row;
}
