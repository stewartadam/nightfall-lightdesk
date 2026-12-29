// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Geometry tree builder for GDTF fixtures.
 * Builds Three.js scene graphs from GDTF geometry definitions.
 *
 * Supports:
 * - Loading GLB meshes from GDTF archives
 * - Creating dimensioned primitive shape fallbacks
 * - Rendering emitters at Beam geometry positions
 */

import {
  BoxGeometry,
  CylinderGeometry,
  Euler,
  Group,
  MathUtils,
  Matrix4,
  Mesh,
  MeshBasicMaterial,
  MeshStandardMaterial,
  type Object3D,
  Quaternion,
  SphereGeometry,
  Vector3,
} from "three/webgpu";
import type {
  FixtureElement,
  FixtureGeometry,
  GeometryModel,
  GeometryNode,
} from "../../../types";
import { bindEmitterOpticalParameters } from "../model/optical-bindings";
import { excludeFromSelection } from "../model/selection-exclusion";
import type { EmitterData, FixtureInstance } from "../model/types";
import {
  createEmitterBatches,
  type EmitterBatch,
  filterRegularRow,
  updateEmitterBatches,
} from "./emitter-batches";
import { EMITTER_RADIANCE } from "./emitter-radiance";
import { createGdtfJoints, type GdtfJoint } from "./gdtf-joints";
import { loadMesh } from "./mesh-loader";

/**
 * Create a primitive mesh based on GDTF PrimitiveType.
 * Used as fallback when the model has no GLB/3DS mesh in the archive.
 */
function createPrimitiveMesh(model: GeometryModel): Mesh {
  // Model dimensions are metres; the geometry tree is built in millimetres.
  const { primitive_type: primitiveType } = model;
  const length = model.length * 1000;
  const width = model.width * 1000;
  const height = model.height * 1000;

  // GDTF primitive dimensions use Z-up coordinate system:
  // - Length: X axis
  // - Width: Y axis
  // - Height: Z axis (up/down)
  //
  // Three.js primitives use Y-up:
  // - BoxGeometry(width, height, depth) = (X, Y, Z)
  // - CylinderGeometry creates cylinder along Y axis
  //
  // Since we apply coordinate conversion at the group level (-90° X rotation),
  // we need to create primitives in GDTF's Z-up space. This means:
  // - Box: (length=X, width=Y, height=Z) -> BoxGeometry(length, width, height)
  // - Cylinder: height along Z -> need to rotate the cylinder

  let geometry: BoxGeometry | CylinderGeometry | SphereGeometry;
  const mesh = new Mesh();

  switch (primitiveType) {
    case "cube":
      // Box in GDTF: length(X), width(Y), height(Z)
      geometry = new BoxGeometry(length, width, height);
      break;

    case "cylinder":
    case "pigtail":
      // Cylinder in GDTF has height along Z axis
      // Three.js CylinderGeometry has height along Y axis
      // So we create it and rotate 90° around X to align with Z
      geometry = new CylinderGeometry(width / 2, width / 2, height, 16);
      mesh.rotation.x = Math.PI / 2;
      break;

    case "sphere":
      // Sphere: radius (same in any orientation)
      geometry = new SphereGeometry(
        Math.max(width, height, length) / 2,
        16,
        16,
      );
      break;

    // Fixture-part primitives render as boxes of their declared dimensions.
    case "base":
    case "base1_1":
    case "conventional":
    case "conventional1_1":
    case "yoke":
    case "head":
    case "scanner":
    case "scanner1_1":
      geometry = new BoxGeometry(length, width, height);
      break;

    default:
      // Default to small box for undefined types
      geometry = new BoxGeometry(100, 100, 100);
      break;
  }

  mesh.geometry = geometry;
  mesh.material = new MeshStandardMaterial({
    color: 0x4a4a4a, // Lighter gray for primitive fallbacks
    metalness: 0.5,
    roughness: 0.5,
  });

  return mesh;
}

/**
 * Create an emitter mesh for a Beam geometry node.
 * Uses the model dimensions and primitive type from GDTF to render a lit pixel/emitter.
 *
 * GDTF model dimensions are in meters. We convert to millimeters to match
 * the geometry tree coordinate system (which uses mm internally and scales
 * by 0.001 at the end to convert to meters).
 */
function createEmitterMesh(node: GeometryNode): Mesh {
  const model = node.model;

  // GDTF model dimensions are in meters - convert to mm for geometry tree
  // Default to 35mm diameter, 50mm depth if not specified
  const widthMm = (model?.width ?? 0.035) * 1000;
  const lengthMm = (model?.length ?? 0.035) * 1000;
  const heightMm = (model?.height ?? 0.05) * 1000;

  // Create geometry based on primitive type (matches mesh/transform units in geometry tree)
  // Default to cylinder for backwards compatibility with fixtures that don't specify a type
  const primitiveType = model?.primitive_type ?? "cylinder";
  let geometry: BoxGeometry | CylinderGeometry | SphereGeometry;

  const mesh = new Mesh();
  mesh.name = `${node.name}_emitter`;
  excludeFromSelection(mesh);

  switch (primitiveType) {
    case "cube":
      // Box in GDTF: length(X), width(Y), height(Z)
      geometry = new BoxGeometry(lengthMm, widthMm, heightMm);
      break;

    case "sphere":
      // Sphere: use largest dimension as diameter
      geometry = new SphereGeometry(
        Math.max(widthMm, heightMm, lengthMm) / 2,
        16,
        16,
      );
      break;
    default: {
      // Cylinder in GDTF has height along Z axis
      // Three.js CylinderGeometry has height along Y axis
      // So we create it and rotate 90° around X to align with Z
      const radius = widthMm / 2;
      geometry = new CylinderGeometry(radius, radius, heightMm, 16);
      // Rotate to align cylinder with GDTF Z axis (height along Z)
      mesh.rotation.x = Math.PI / 2;
      break;
    }
  }

  // Luminous face, dark until DMX lights it; the color carries its HDR radiance.
  mesh.geometry = geometry;
  mesh.material = new MeshBasicMaterial({ color: 0x000000 });

  return mesh;
}

/**
 * Returns the node an emitter moves rigidly with: the nearest joint above it, or the fixture
 * root when no joint moves it.
 */
function rigidAnchor(
  emitterMesh: Object3D,
  jointNodes: ReadonlySet<Object3D>,
  root: Object3D,
): Object3D {
  for (let node = emitterMesh.parent; node; node = node.parent) {
    if (jointNodes.has(node)) return node;
    if (node === root) return root;
  }
  return root;
}

/** Returns a key that is equal for emitter meshes with the same shape. */
function emitterShapeKey(mesh: Mesh): string {
  const { type, parameters } = mesh.geometry as
    | BoxGeometry
    | CylinderGeometry
    | SphereGeometry;
  return `${type}:${JSON.stringify(parameters)}:${mesh.rotation.x}`;
}

/**
 * Draws emitters of the same shape that move together as one instanced mesh each, so a
 * fixture with many pixels costs a few draws instead of one per pixel.
 *
 * Emitters are grouped by the joint that moves them, or the fixture root, and by shape. A
 * group of one keeps drawing its own mesh. Batched meshes stay in the tree, hidden, as the
 * selection outline targets for their elements. A batch forming an even row of box faces
 * emits through a prefiltered surface scaled by `displayGain`, so dense rows don't alias.
 */
function batchEmitters(
  root: Object3D,
  emitters: ReadonlyMap<string, EmitterData>,
  joints: readonly GdtfJoint[],
  displayGain: number,
): EmitterBatch[] {
  const jointNodes = new Set(joints.map((joint) => joint.node));
  const groups = new Map<Object3D, Map<string, Mesh[]>>();
  for (const { mesh } of emitters.values()) {
    const anchor = rigidAnchor(mesh, jointNodes, root);
    const byShape = groups.get(anchor) ?? new Map<string, Mesh[]>();
    groups.set(anchor, byShape);
    const key = emitterShapeKey(mesh);
    byShape.set(key, [...(byShape.get(key) ?? []), mesh]);
  }
  const batches: EmitterBatch[] = [];
  for (const [anchor, byShape] of groups) {
    const sets = [...byShape.values()].filter((meshes) => meshes.length > 1);
    batches.push(...createEmitterBatches(anchor, sets));
  }
  for (const batch of batches) filterRegularRow(batch, displayGain);
  return batches;
}

/** Count of archive meshes swapped in for primitives, so on-demand renderers know to redraw. */
let meshSwaps = 0;

/** Returns how many archive meshes have finished loading into fixtures since the page opened. */
export function meshSwapGeneration(): number {
  return meshSwaps;
}

/**
 * Replace a primitive mesh with a loaded mesh group.
 * Disposes the primitive geometry and material before replacement.
 */
function replacePrimitiveWithMesh(
  parent: Object3D,
  nodeName: string,
  meshGroup: Group,
): void {
  const primitive = parent.getObjectByName(`${nodeName}_primitive`);
  if (primitive) {
    parent.remove(primitive);
    if (primitive instanceof Mesh) {
      primitive.geometry?.dispose();
      (primitive.material as MeshStandardMaterial)?.dispose();
    }
  }
  meshGroup.name = `${nodeName}_mesh`;
  parent.add(meshGroup);
}

/**
 * Build a Three.js scene graph from a GDTF geometry definition.
 * Creates the geometry tree synchronously with primitive fallbacks,
 * then asynchronously loads and replaces with GLB/3DS meshes.
 *
 * Per GDTF spec, model dimensions and transforms are in millimeters.
 * The entire group is scaled to meters at the end.
 *
 * @param fixtureUid - Unique identifier for this fixture instance
 * @param geometry - GDTF geometry definition
 * @param elements - Fixture elements, bound to the beams whose optics their channels drive
 * @param displayGain - Scale on luminous faces, from the render profile
 * @returns FixtureInstance with the built scene graph
 */
export function buildGeometryTree(
  fixtureUid: string,
  geometry: FixtureGeometry,
  elements: readonly FixtureElement[] = [],
  displayGain = 1,
): FixtureInstance {
  const group = new Group();
  group.name = `Fixture_${fixtureUid}`;

  const nodeObjects = new Map<string, Object3D>();
  const emitters = new Map<string, EmitterData>();
  const opticalParameters = bindEmitterOpticalParameters(geometry, elements);

  // Create Object3D for each geometry node
  for (const node of geometry.nodes) {
    const obj = new Group();
    obj.name = node.name;

    // Apply transform matrix from GDTF
    // GDTF position matrices use METERS for translation.
    // However, 3DS mesh files use MILLIMETERS.
    // We convert transforms to millimeters here so they match the mesh units,
    // then scale the entire group by 0.001 at the end to convert to meters.
    const matrix = new Matrix4();
    matrix.fromArray(node.transform.elements);

    // Decompose the matrix to get position, rotation, scale
    const position = new Vector3();
    const quaternion = new Quaternion();
    const scale = new Vector3();
    matrix.decompose(position, quaternion, scale);

    // Convert position from meters to millimeters to match mesh units
    position.multiplyScalar(1000);

    // Apply the authored transform unchanged: the whole tree stays in GDTF
    // Z-up space and is converted to Y-up once at placement.
    obj.position.copy(position);
    obj.quaternion.copy(quaternion);
    obj.scale.copy(scale);

    nodeObjects.set(node.name, obj);

    // Handle Beam geometry nodes - these are light emitters (pixels)
    // Only beams with a controlled element are patched in the current DMX mode,
    // so only they get a lit emitter.
    if (node.geometry_type === "beam" && node.controlled_element) {
      // Create emitter mesh for this beam (rendered as a light source)
      // Add to the geometry node so it inherits the proper transform chain
      const emitterMesh = createEmitterMesh(node);
      obj.add(emitterMesh);

      emitters.set(node.name, {
        optics: node.beam,
        opticalParameters: opticalParameters.get(node.name),
        gdtfPath: geometry.gdtf_path,
        gdtfRevision: geometry.gdtf_revision,
        mesh: emitterMesh,
        controlledElement: node.controlled_element,
        nodeGroup: obj,
      });
    }
    // A beam the mode leaves unpatched is still a lens on the fixture: draw its face
    // dark, and keep it out of the selection outline like every other light.
    else if (node.geometry_type === "beam") {
      const lens = createEmitterMesh(node);
      lens.name = `${node.name}_unpatched`;
      obj.add(lens);
    }
    // Handle other geometry nodes with models (non-beam nodes)
    else if (node.model) {
      const primitiveMesh = createPrimitiveMesh(node.model);
      primitiveMesh.name = `${node.name}_primitive`;
      obj.add(primitiveMesh);

      // Replace the primitive with the archive mesh when the model has one.
      const meshFileName = node.model.mesh_file;

      if (meshFileName && geometry.gdtf_path) {
        // Load mesh from GDTF archive
        loadMesh(
          geometry.gdtf_path,
          meshFileName,
          geometry.gdtf_revision,
          node.model,
        ).then((meshGroup) => {
          if (meshGroup) {
            replacePrimitiveWithMesh(obj, node.name, meshGroup);
            meshSwaps++;
          }
        });
      }
    }
  }

  // Establish parent-child relationships
  for (const node of geometry.nodes) {
    const obj = nodeObjects.get(node.name);
    if (!obj) continue;

    if (node.parent_index >= 0 && node.parent_index < geometry.nodes.length) {
      const parentNode = geometry.nodes[node.parent_index];
      const parentObj = nodeObjects.get(parentNode.name);
      if (parentObj) {
        parentObj.add(obj);
      }
    }
  }

  // Add root nodes to main group
  for (const rootIndex of geometry.roots) {
    if (rootIndex < geometry.nodes.length) {
      const rootNode = geometry.nodes[rootIndex];
      const rootObj = nodeObjects.get(rootNode.name);
      if (rootObj) {
        group.add(rootObj);
      }
    }
  }

  // Note: Coordinate system conversion from GDTF (Z-up) to Three.js (Y-up)
  // is handled in SceneManager.applyPlacement(), which combines the base
  // -90° X rotation with any user-specified placement rotation.

  // Scale from millimeters to meters.
  // Both meshes (from 3DS files) and transforms (converted above) are in mm.
  group.scale.setScalar(0.001);

  const joints = createGdtfJoints(nodeObjects, geometry);
  return {
    uid: fixtureUid,
    group,
    nodeObjects,
    emitters,
    joints,
    emitterBatches: batchEmitters(group, emitters, joints, displayGain),
    emitterDisplayGain: displayGain,
  };
}

/**
 * Returns the world orientation of a GDTF fixture group for a placement rotation in degrees.
 *
 * The user rotation is applied in Three.js world space after the fixed -90°
 * X rotation that converts the GDTF Z-up tree into Y-up.
 */
export function gdtfPlacementQuaternion(rotationDeg: {
  x: number;
  y: number;
  z: number;
}): Quaternion {
  const baseRotation = new Quaternion().setFromEuler(
    new Euler(-Math.PI / 2, 0, 0, "XYZ"),
  );
  const userRotation = new Quaternion().setFromEuler(
    new Euler(
      MathUtils.degToRad(rotationDeg.x),
      MathUtils.degToRad(rotationDeg.y),
      MathUtils.degToRad(rotationDeg.z),
      "XYZ",
    ),
  );
  return userRotation.multiply(baseRotation);
}

/**
 * RGB color values normalized to 0-1 range, with optional pan/tilt/zoom/frost.
 */
export interface EmitterColor {
  red: number;
  green: number;
  blue: number;
  intensity: number;
  /** Optional second half of a split wheel filter, in the same color space as the primary. */
  secondaryRed?: number;
  secondaryGreen?: number;
  secondaryBlue?: number;
  /** White emitter level normalized to 0-1 when the element exposes a white channel. */
  white?: number;
  /** Pan position normalized against the attribute max, with 0 as neutral */
  pan?: number;
  /** Tilt position normalized against the attribute max, with 0 as neutral */
  tilt?: number;
  /** Zoom position (0-1, 0 = wide/unfocused, 1 = narrow/focused); absent without a zoom channel. */
  zoom?: number;
  /** Physical beam angle when the fixture supplies an angular zoom range. */
  zoomDegrees?: number;
  /** Frost amount (0-1, 0 = clear, 1 = full frost) */
  frost?: number;
  /** Iris aperture as a fraction of the open beam, when the element has an iris. */
  iris?: number;
}

/**
 * Update emitter colors for a fixture instance.
 * Maps element names to color values and updates corresponding emitter meshes.
 *
 * @param instance - The fixture instance containing emitters
 * @param elementColors - Map of element name to color values
 */
export function updateEmitterColors(
  instance: FixtureInstance,
  elementColors: Map<string, EmitterColor>,
): void {
  const radiance = EMITTER_RADIANCE * (instance.emitterDisplayGain ?? 1);
  for (const [_nodeName, emitter] of instance.emitters) {
    const color = elementColors.get(emitter.controlledElement);
    if (!color) continue;

    // DMX color is sRGB; the face glows at HDR radiance so bloom and haze pick it up.
    const material = emitter.mesh.material as MeshBasicMaterial;
    material.color
      .setRGB(color.red, color.green, color.blue)
      .convertSRGBToLinear()
      .multiplyScalar(color.intensity * radiance);
  }
  if (instance.emitterBatches) {
    updateEmitterBatches({ emitterBatches: instance.emitterBatches });
  }
}

/**
 * Dispose the all resources in a fixture instance.
 */
export function disposeFixtureInstance(instance: FixtureInstance): void {
  for (const batch of instance.emitterBatches ?? [])
    batch.filteredRow?.dispose();
  instance.group.traverse((child) => {
    if (child instanceof Mesh) {
      child.geometry?.dispose();
      if (Array.isArray(child.material)) {
        for (const mat of child.material) {
          mat.dispose();
        }
      } else if (child.material) {
        (child.material as MeshStandardMaterial).dispose();
      }
    }
  });
}
