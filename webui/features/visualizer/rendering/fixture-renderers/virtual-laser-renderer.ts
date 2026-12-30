// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  abs,
  clamp,
  dFdx,
  dFdy,
  dot,
  float,
  floor,
  fract,
  ivec2,
  length,
  materialColor,
  max,
  min,
  mix,
  mx_noise_float,
  normalView,
  positionGeometry,
  positionViewDirection,
  positionWorld,
  smoothstep,
  step,
  textureLoad,
  time,
  uniform,
  vec2,
  vec3,
  vec4,
} from "three/tsl";
import {
  AdditiveBlending,
  BoxGeometry,
  BufferGeometry,
  DepthTexture,
  DoubleSide,
  Float32BufferAttribute,
  FloatType,
  Group,
  MathUtils,
  Matrix4,
  Mesh,
  MeshBasicMaterial,
  MeshBasicNodeMaterial,
  MeshStandardMaterial,
  PerspectiveCamera,
  RenderTarget,
  type Scene,
  type WebGPURenderer,
} from "three/webgpu";
import { deflection, spread } from "../../../../lib/laser-frame";
import { inspectLaserLayers } from "../../../../lib/laser-layer-scan";
import type {
  LaserLayer,
  LaserLibrary,
  LaserPattern,
} from "../../../../lib/laser-library";
import {
  type LaserReferencePattern,
  laserPatternAt,
} from "../../../../lib/laser-reference-scan";
import { inspectLaserScan } from "../../../../lib/laser-scan-inspector";
import { loadedWasmBridge } from "../../../../lib/wasm-module";
import { excludeFromSelection } from "../../model/selection-exclusion";
import type { FixtureInstance } from "../../model/types";
import { renderProjectorDepth } from "../effects/optical-shadow-pool";
import { EMITTER_RADIANCE } from "../emitter-radiance";
import type { EmitterColor } from "../geometry-builder";

/** Fixed preview extent in meters, independent of scanner angle. */
const THROW = 12;
const MAP_SIZE = 1024;
const NEAR = 0.01;
const FAR = THROW + 1;

/** All layers share a single aperture and a first-hit depth map. */
export class LaserDepth {
  readonly target = new RenderTarget(MAP_SIZE, MAP_SIZE, {
    depthTexture: new DepthTexture(MAP_SIZE, MAP_SIZE, FloatType),
  });
  // Cover even the diagonals of a rotated square scan at 30 degrees half-angle.
  readonly camera = new PerspectiveCamera(82, 1, NEAR, FAR);
  private readonly material = new MeshBasicNodeMaterial({
    colorWrite: false,
    lights: false,
    side: DoubleSide,
  });
  private readonly projection = uniform(new Matrix4());
  private readonly active = uniform(0);

  /** Three.js cameras look along -Z, opposite to the projector's local forward axis. */
  align(sweep: Group): void {
    sweep.getWorldPosition(this.camera.position);
    sweep.getWorldQuaternion(this.camera.quaternion);
    this.camera.rotateY(Math.PI);
  }

  /** Capture once per projector and share the resulting pose across its animated layers. */
  render(renderer: WebGPURenderer, scene: Scene, sweep: Group): void {
    this.align(sweep);
    renderProjectorDepth(renderer, scene, this, this.material);
    this.projection.value.multiplyMatrices(
      this.camera.projectionMatrix,
      this.camera.matrixWorldInverse,
    );
    this.active.value = 1;
  }

  /** Return metres remaining before the first surface, or open space in fixture thumbnails. */
  clearance() {
    const clip = this.projection.mul(vec4(positionWorld, 1));
    const uv = clip.xy.div(clip.w.max(0.0001)).mul(vec2(0.5, -0.5)).add(0.5);
    const pixel = clamp(uv.mul(MAP_SIZE).sub(0.5), 0, MAP_SIZE - 1);
    const base = floor(pixel);
    const weight = fract(pixel);
    /** Reciprocal camera distance varies linearly across a projected plane. */
    const sample = (x: number, y: number) => {
      const coord = ivec2(min(base.add(vec2(x, y)), MAP_SIZE - 1));
      const depth = textureLoad(this.target.depthTexture!, coord).r;
      return float(1)
        .sub(depth)
        .mul(1 / NEAR - 1 / FAR)
        .add(1 / FAR);
    };
    const a = sample(0, 0);
    const b = sample(1, 0);
    const c = sample(0, 1);
    const d = sample(1, 1);
    const closest = max(max(a, b), max(c, d));
    const farthest = min(min(a, b), min(c, d));
    // Across a silhouette, blending depths would invent a ramp between the prop and floor.
    const continuous = closest.lessThanEqual(farthest.mul(1.02));
    const nearest = step(vec2(0.5), weight);
    const w = continuous.select(weight, nearest);
    const hit = float(1).div(mix(mix(a, b, w.x), mix(c, d, w.x), w.y));
    return this.active.greaterThan(0).select(hit.sub(clip.w), float(FAR));
  }

  /** Free the offscreen attachments when removing the projector. */
  dispose(): void {
    this.target.dispose();
    this.material.dispose();
  }
}

type Sweep = Mesh<BufferGeometry, MeshBasicNodeMaterial> & {
  /** Duration in point intervals, including the shape's blanked return. */
  scanPoints: number;
};

/** Each instance has independent transforms and brightness, even for shared shapes. */
interface LayerSweep {
  pattern: LaserPattern;
  layer: LaserLayer;
  mesh: Sweep;
  /** Fraction of the whole cycle spent on this shape, excluding inter-layer travel. */
  timeShare: number;
}

/** Per-projector geometry, reused across cue and programmer changes. */
export interface LaserData {
  depth: LaserDepth;
  uid: string;
  sweep: Group;
  elementLabel: string;
  aperture: MeshBasicMaterial;
  displayGain: number;
  patterns: Map<LaserReferencePattern, Sweep>;
  layers: Map<string, LayerSweep>;
  library?: LaserLibrary;
}

/**
 * Sweep a triangle from the aperture through each consecutive pair of lit points.
 * The projector faces local +Z, so right from behind the aperture is local -X.
 */
export function laserSweepGeometry(scan: Float32Array): BufferGeometry {
  const vertices: number[] = [];
  for (let i = 3; i + 2 < scan.length; i += 3) {
    if (scan[i - 1] !== 0 || scan[i + 2] !== 0) continue;
    vertices.push(
      0,
      0,
      0,
      -scan[i - 3] * THROW,
      scan[i - 2] * THROW,
      THROW,
      -scan[i] * THROW,
      scan[i + 1] * THROW,
      THROW,
    );
  }
  const geometry = new BufferGeometry();
  geometry.setAttribute("position", new Float32BufferAttribute(vertices, 3));
  geometry.computeVertexNormals();
  return geometry;
}

/** Sample drifting air in stage space so the haze stays put when the scanner turns. */
function sweepMaterial(depth: LaserDepth): MeshBasicNodeMaterial {
  const material = new MeshBasicNodeMaterial({
    transparent: true,
    depthWrite: false,
    blending: AdditiveBlending,
    side: DoubleSide,
    forceSinglePass: true,
  });
  const distance = positionGeometry.z;
  const incidence = abs(dot(normalView, positionViewDirection));
  const air = positionWorld.sub(vec3(0.13, 0.035, 0.08).mul(time));
  const density = mx_noise_float(air.mul(1.6))
    .add(mx_noise_float(air.mul(5.5)).mul(0.48))
    .add(mx_noise_float(air.mul(19)).mul(0.18));
  const haze = smoothstep(-0.36, 0.46, density).mul(1.55).add(0.08);
  const scattering = float(0.16).div(incidence.add(0.08));
  const falloff = float(0.65).div(distance.mul(0.55).add(1));
  const fade = smoothstep(THROW * 0.6, THROW, distance).oneMinus();
  const remaining = depth.clearance();
  // Keep the termination trace continuous at grazing angles without widening the rays.
  const gradient = length(vec2(dFdx(remaining), dFdy(remaining)));
  const width = clamp(gradient.mul(2.4), 0.005, 0.65);
  const contact = smoothstep(0, width, remaining).oneMinus().mul(3);
  const light = scattering.mul(falloff).mul(fade).mul(haze).add(contact);
  material.colorNode = materialColor.rgb.mul(light).mul(step(0, remaining));
  return material;
}

/** Build a compact hanging projector with a recessed optical window and a front aperture. */
export function buildVirtualLaser(
  uid: string,
  elementLabel: string,
  displayGain: number,
): FixtureInstance & { laserData: LaserData } {
  const group = new Group();
  group.name = `Fixture_${uid}`;
  const housing = new Mesh(
    new BoxGeometry(0.24, 0.17, 0.23),
    new MeshStandardMaterial({
      color: 0x343940,
      metalness: 0.65,
      roughness: 0.32,
    }),
  );
  housing.name = "Housing";
  const bezel = new Mesh(
    new BoxGeometry(0.225, 0.155, 0.012),
    new MeshStandardMaterial({ color: 0x151a21, metalness: 0.45 }),
  );
  bezel.position.z = 0.12;
  const window = new Mesh(
    new BoxGeometry(0.104, 0.065, 0.003),
    new MeshStandardMaterial({ color: 0x070d18, roughness: 0.08 }),
  );
  window.position.set(0, 0.019, 0.127);
  const aperture = new MeshBasicMaterial({ color: 0 });
  const lens = excludeFromSelection(
    new Mesh(new BoxGeometry(0.025, 0.017, 0.003), aperture),
  );
  lens.position.set(0, 0.019, 0.13);
  const sweep = new Group();
  sweep.position.copy(lens.position);
  sweep.position.z += 0.002;
  group.add(housing, bezel, window, lens, sweep);
  return {
    uid,
    group,
    nodeObjects: new Map([["Housing", housing]]),
    emitters: new Map([
      ["Aperture", { mesh: lens, controlledElement: elementLabel }],
    ]),
    laserData: {
      depth: new LaserDepth(),
      uid,
      sweep,
      elementLabel,
      displayGain,
      aperture,
      patterns: new Map(),
      layers: new Map(),
    },
  };
}

/** Normalized virtual aperture controls, including the projector's custom attributes. */
export interface LaserControls {
  LayerMode?: number;
  Pattern?: number;
  ScanX?: number;
  ScanY?: number;
  ScanRotation?: number;
  zoom?: number;
}

/**
 * A scan covers a line, so halving its angular span concentrates roughly twice
 * the light along the path. Preserve wide looks at and above the default zoom.
 * A soft minimum span bounds the display gain for subpixel scans. This affects
 * only the preview, never projector intensity, point timing or the aperture.
 */
function concentrationGain(slope: number): number {
  const reference = MathUtils.degToRad(18);
  const angle = Math.atan(slope);
  if (angle >= reference) return 1;
  const minimum = reference / 64;
  return Math.hypot(reference, minimum) / Math.hypot(angle, minimum);
}

/** Tessellate a shape once, retaining the optimized blanking boundaries. */
function buildSweep(
  shape: LaserReferencePattern,
  depth: LaserDepth,
): Sweep | undefined {
  const scan = inspectLaserScan(shape, 30_000, 30)?.samples;
  if (!scan?.length) return;
  const mesh = excludeFromSelection(
    new Mesh(laserSweepGeometry(scan), sweepMaterial(depth)),
  );
  mesh.name = `Laser_${shape}`;
  mesh.visible = false;
  return Object.assign(mesh, { scanPoints: scan.length / 3 });
}

/** Drop any geometry no longer referenced by this projector's layer stack. */
function disposeLayer(data: LaserData, mesh: Sweep): void {
  data.sweep.remove(mesh);
  mesh.geometry.dispose();
  mesh.material.dispose();
}

/** Resolve and budget the complete stack at its initial phase once per revision.
 * Reuse meshes across edits and reordering. A broken or rejected stack stays dark.
 */
function syncLayers(data: LaserData, library: LaserLibrary | undefined): void {
  if (data.library === library) return;
  // Retry on the next frame if a restored show arrived before the scan processor.
  if (library && !loadedWasmBridge()) return;
  const next = new Map<string, LayerSweep>();
  const layers = library?.projectors.find(
    (p) => p.fixture_uid === data.uid,
  )?.layers;
  if (library && layers?.length && layers.length <= 8) {
    const cost = inspectLaserLayers(library, layers, 0);
    if (cost?.samples.length && cost.required <= cost.budget) {
      for (const layer of layers) {
        const pattern = library.patterns.find((p) => p.id === layer.pattern_id);
        if (!pattern || next.has(layer.id)) break;
        const previous = data.layers.get(layer.id);
        const mesh =
          previous?.pattern.shape === pattern.shape
            ? previous.mesh
            : buildSweep(pattern.shape, data.depth);
        if (!mesh) break;
        if (!mesh.parent) data.sweep.add(mesh);
        next.set(layer.id, {
          layer,
          pattern,
          mesh,
          timeShare: layer.intensity > 0 ? mesh.scanPoints / cost.required : 0,
        });
      }
    }
  }
  for (const [id, entry] of data.layers) {
    if (next.get(id)?.mesh !== entry.mesh) disposeLayer(data, entry.mesh);
  }
  if (next.size !== layers?.length) {
    for (const entry of next.values()) disposeLayer(data, entry.mesh);
    next.clear();
  }
  data.layers = next;
  data.library = library;
}

/** Update the selected path and spread without reallocating geometry on every frame. */
export function updateVirtualLaser(
  data: LaserData,
  colors: Map<string, EmitterColor & LaserControls>,
  library?: LaserLibrary,
  seconds = 0,
): void {
  const control = colors.get(data.elementLabel) ?? colors.get("0");
  syncLayers(data, library);
  for (const mesh of data.patterns.values()) mesh.visible = false;
  for (const { mesh } of data.layers.values()) mesh.visible = false;
  data.aperture.color.setRGB(0, 0, 0);
  if (!control || !(control.intensity > 0)) return;

  const slope = spread(control.zoom);
  // Rotate in the pattern plane before steering the entire sweep at its aperture.
  // Local -X points right when viewed from behind this +Z projector.
  data.sweep.rotation.set(
    -deflection(control.ScanY),
    -deflection(control.ScanX),
    -2 * Math.PI * (control.ScanRotation ?? 0),
    "YXZ",
  );
  let peak = 0;
  if ((control.LayerMode ?? 0) >= 0.5) {
    for (const { pattern, layer, mesh, timeShare } of data.layers.values()) {
      if (layer.intensity <= 0) continue;
      const scale = (slope * pattern.scale) / 100;
      const angle = pattern.rotation + layer.phase + layer.speed * 6 * seconds;
      const intensity = (control.intensity * layer.intensity) / 100;
      mesh.scale.set(scale, scale, 1);
      mesh.rotation.z = -MathUtils.degToRad(angle % 360);
      mesh.material.color
        .setRGB(control.red, control.green, control.blue)
        .multiplyScalar(intensity * timeShare * concentrationGain(scale));
      mesh.visible = true;
      peak = Math.max(peak, intensity);
    }
  } else {
    const pattern = laserPatternAt(control.Pattern ?? 0);
    let mesh = data.patterns.get(pattern);
    if (!mesh) {
      mesh = buildSweep(pattern, data.depth);
      if (!mesh) return;
      data.patterns.set(pattern, mesh);
      data.sweep.add(mesh);
    }
    mesh.scale.set(slope, slope, 1);
    mesh.visible = true;
    mesh.material.color
      .setRGB(control.red, control.green, control.blue)
      .multiplyScalar(control.intensity * concentrationGain(slope));
    peak = control.intensity;
  }
  data.aperture.color
    .setRGB(control.red, control.green, control.blue)
    .multiplyScalar(peak * EMITTER_RADIANCE * data.displayGain);
}
