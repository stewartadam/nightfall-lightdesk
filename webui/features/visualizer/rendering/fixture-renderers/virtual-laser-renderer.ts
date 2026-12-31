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
  Color,
  DepthTexture,
  DoubleSide,
  Float32BufferAttribute,
  FloatType,
  Group,
  InstancedMesh,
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
import { jsonValuesEqual } from "../../../../lib/json-equal";
import {
  deflection,
  type LaserFrame,
  projectedScan,
  spread,
} from "../../../../lib/laser-frame";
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
import {
  inspectLaserScan,
  inspectPattern,
} from "../../../../lib/laser-scan-inspector";
import { mapZone } from "../../../../lib/laser-zones";
import { loadedWasmBridge } from "../../../../lib/wasm-module";
import { excludeFromSelection } from "../../model/selection-exclusion";
import type { FixtureInstance } from "../../model/types";
import { renderProjectorDepth } from "../effects/optical-shadow-pool";
import { EMITTER_RADIANCE } from "../emitter-radiance";
import type { EmitterColor } from "../geometry-builder";
import { type QualityProfile, resolveQualityProfile } from "../quality-profile";

/** Fixed preview extent in meters, independent of scanner angle. */
const THROW = 12;
const NEAR = 0.01;
const FAR = THROW + 1;

/** All layers share a single aperture and a first-hit depth map. */
export class LaserDepth {
  readonly target: RenderTarget;

  /** The first-hit pass is mandatory at every quality level, including schematic previews. */
  constructor(readonly quality = resolveQualityProfile("medium").laser) {
    const { mapSize } = quality;
    this.target = new RenderTarget(mapSize, mapSize, {
      depthTexture: new DepthTexture(mapSize, mapSize, FloatType),
    });
  }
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
    const { mapSize } = this.quality;
    const pixel = clamp(uv.mul(mapSize).sub(0.5), 0, mapSize - 1);
    const base = floor(pixel);
    const weight = fract(pixel);
    /** Reciprocal camera distance varies linearly across a projected plane. */
    const sample = (x: number, y: number) => {
      const coord = ivec2(min(base.add(vec2(x, y)), mapSize - 1));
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

/** Prior poses are visible for at most three 30 Hz scans. */
const TRAIL_SECONDS = 0.1;

/** A scan and its short rotation history use the same processed geometry and depth lookup. */
class Sweep extends InstancedMesh<BufferGeometry, MeshBasicNodeMaterial> {
  private readonly poses: { seconds: number; angle: number }[] = [];
  private readonly transform = new Matrix4();
  private readonly gain = new Color();
  private pitch = 0;
  private yaw = 0;
  private size = 0;

  /** Allocate a fixed instance buffer. Keep index zero for the actual scan. */
  constructor(
    geometry: BufferGeometry,
    depth: LaserDepth,
    readonly scanPoints: number,
  ) {
    super(geometry, sweepMaterial(depth), depth.quality.trailSamples + 1);
    this.material.vertexColors = geometry.hasAttribute("color");
    this.count = 1;
    this.setColorAt(0, this.gain);
  }

  /** Never let a previously lit stroke leak through a blackout, cut or revision. */
  clearHistory(): void {
    this.poses.length = 0;
    if (this.count === 1) return;
    this.count = 1;
    this.setColorAt(0, this.gain.setScalar(1));
    this.instanceColor!.needsUpdate = true;
  }

  /** Blend only continuous in-plane motion. Steering or scale changes invalidate prior poses. */
  expose(seconds: number, aperture: Group, persistence: boolean): void {
    this.visible = true;
    if (!persistence) {
      this.clearHistory();
      return;
    }
    const { x, y, z } = aperture.rotation;
    const angle = z + this.rotation.z;
    const last = this.poses[0];
    if (
      last &&
      (this.pitch !== x ||
        this.yaw !== y ||
        this.size !== this.scale.x ||
        seconds < last.seconds ||
        seconds - last.seconds >= TRAIL_SECONDS ||
        Math.abs(
          Math.atan2(
            Math.sin(angle - last.angle),
            Math.cos(angle - last.angle),
          ),
        ) >
          Math.PI / 4)
    ) {
      this.clearHistory();
    } else if (last && seconds === last.seconds && angle === last.angle) {
      return;
    }
    this.pitch = x;
    this.yaw = y;
    this.size = this.scale.x;
    if (this.poses[0]?.angle === angle || this.poses[0]?.seconds === seconds)
      this.poses.shift();
    this.poses.unshift({ seconds, angle });
    while (
      this.poses.length > this.instanceMatrix.count ||
      seconds - this.poses[this.poses.length - 1].seconds >= TRAIL_SECONDS
    ) {
      this.poses.pop();
    }
    // Newer poses carry more of the same projector power, even at a high frame rate.
    let total = 0;
    this.count = this.poses.length;
    for (let i = 0; i < this.count; i++) {
      const pose = this.poses[i];
      total += 1 - (seconds - pose.seconds) / TRAIL_SECONDS;
      this.setMatrixAt(i, this.transform.makeRotationZ(pose.angle - angle));
    }
    for (let i = 0; i < this.count; i++) {
      const weight = 1 - (seconds - this.poses[i].seconds) / TRAIL_SECONDS;
      this.setColorAt(i, this.gain.setScalar(weight / total));
    }
    this.instanceMatrix.needsUpdate = true;
    this.instanceColor!.needsUpdate = true;
    this.boundingSphere = null;
  }
}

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
  calibrated?: { frame: LaserFrame; mesh: Sweep };
  layers: Map<string, LayerSweep>;
  library?: LaserLibrary;
}

/**
 * Sweep a triangle from the aperture through each consecutive pair of lit points.
 * The projector faces local +Z, so right from behind the aperture is local -X.
 */
export function laserSweepGeometry(
  scan: Float32Array,
  colors?: Uint8Array,
): BufferGeometry {
  const vertices: number[] = [];
  const rgb: number[] = [];
  for (let i = 3; i + 2 < scan.length; i += 3) {
    if (scan[i - 1] !== 0 || scan[i + 2] !== 0) continue;
    if (colors) {
      // Each segment has its own three vertices, so hard color changes never bleed across edges.
      for (let vertex = 0; vertex < 3; vertex++) {
        rgb.push(colors[i - 3] / 255, colors[i - 2] / 255, colors[i - 1] / 255);
      }
    }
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
  if (colors)
    geometry.setAttribute("color", new Float32BufferAttribute(rgb, 3));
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
  quality: QualityProfile["laser"] = resolveQualityProfile("medium").laser,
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
      depth: new LaserDepth(quality),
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
  source: LaserReferencePattern | LaserPattern,
  depth: LaserDepth,
): Sweep | undefined {
  const scan =
    typeof source === "string"
      ? inspectLaserScan(source, 30_000, 30)
      : inspectPattern(source);
  const colors = scan?.colors?.length ? scan.colors : undefined;
  if (
    !scan?.samples.length ||
    (colors && colors.length !== scan.samples.length)
  )
    return;
  const mesh = excludeFromSelection(
    new Sweep(
      laserSweepGeometry(scan.samples, colors),
      depth,
      scan.samples.length / 3,
    ),
  );
  mesh.name = `Laser_${typeof source === "string" ? source : source.shape}`;
  mesh.visible = false;
  return mesh;
}

/** Drop any geometry no longer referenced by this projector's layer stack. */
function disposeLayer(data: LaserData, mesh: Sweep): void {
  data.sweep.remove(mesh);
  mesh.dispose();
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
          previous?.pattern.shape === pattern.shape &&
          jsonValuesEqual(previous.pattern.strokes, pattern.strokes) &&
          jsonValuesEqual(previous.pattern.timing, pattern.timing)
            ? previous.mesh
            : buildSweep(pattern, data.depth);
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

/** Reconstruct the calibrated scanner rays independently. Never blend across a masked cut. */
function calibratedSweep(
  data: LaserData,
  frame: LaserFrame,
  library: LaserLibrary,
) {
  const config = frame.configurations?.[data.uid];
  if (!config) return;
  if (data.calibrated?.frame === frame) return data.calibrated.mesh;
  const scan = projectedScan(frame, data.uid, library);
  if (!scan?.samples.length) return;
  let mapped: ReturnType<typeof mapZone>;
  try {
    mapped = mapZone(scan.samples, config.zone);
  } catch {
    return;
  }
  if (!mapped.samples.some((v, i) => i % 3 === 2 && v === 0)) return;
  const rgb = new Uint8Array(mapped.samples.length);
  for (const [i, index] of mapped.sourceIndices.entries()) {
    if (mapped.samples[i * 3 + 2]) continue;
    for (let c = 0; c < 3; c++)
      rgb[i * 3 + c] = scan.colors?.[index * 3 + c] ?? 255;
  }
  const geometry = laserSweepGeometry(mapped.samples, rgb);
  let mesh = data.calibrated?.mesh;
  if (mesh) {
    mesh.geometry.dispose();
    mesh.geometry = geometry;
    mesh.boundingSphere = null;
    mesh.boundingBox = null;
  } else {
    mesh = excludeFromSelection(
      new Sweep(geometry, data.depth, mapped.samples.length / 3),
    );
    data.sweep.add(mesh);
  }
  data.calibrated = { mesh, frame };
  return mesh;
}

/** Update the selected path and spread without reallocating geometry on every frame. */
export function updateVirtualLaser(
  data: LaserData,
  colors: Map<string, EmitterColor & LaserControls>,
  library?: LaserLibrary,
  seconds = 0,
  persistence = false,
  frame?: LaserFrame,
): void {
  const control = colors.get(data.elementLabel) ?? colors.get("0");
  const revisionChanged = data.library !== library;
  syncLayers(data, library);
  const lit = control && control.intensity > 0;
  const layered = (control?.LayerMode ?? 0) >= 0.5;
  const pattern = laserPatternAt(control?.Pattern ?? 0);
  for (const [key, mesh] of data.patterns) {
    mesh.visible = false;
    if (!lit || revisionChanged || layered || key !== pattern)
      mesh.clearHistory();
  }
  for (const { mesh, layer } of data.layers.values()) {
    mesh.visible = false;
    if (!lit || revisionChanged || !layered || layer.intensity <= 0)
      mesh.clearHistory();
  }
  data.aperture.color.setRGB(0, 0, 0);
  if (data.calibrated) data.calibrated.mesh.visible = false;
  if (!control || !(control.intensity > 0)) return;

  const slope = spread(control.zoom);
  if (frame?.configurations?.[data.uid]) {
    if (!library) return;
    const mesh = calibratedSweep(data, frame, library);
    if (!mesh) return;
    data.sweep.rotation.set(0, 0, 0, "YXZ");
    mesh.material.color
      .setRGB(control.red, control.green, control.blue)
      .multiplyScalar(control.intensity * concentrationGain(slope));
    mesh.expose(seconds, data.sweep, false);
    data.aperture.color
      .setRGB(control.red, control.green, control.blue)
      .multiplyScalar(control.intensity * EMITTER_RADIANCE * data.displayGain);
    return;
  }
  // Rotate in the pattern plane before steering the entire sweep at its aperture.
  // Local -X points right when viewed from behind this +Z projector.
  data.sweep.rotation.set(
    -deflection(control.ScanY),
    -deflection(control.ScanX),
    -2 * Math.PI * (control.ScanRotation ?? 0),
    "YXZ",
  );
  let peak = 0;
  if (layered) {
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
      mesh.expose(seconds, data.sweep, persistence);
      peak = Math.max(peak, intensity);
    }
  } else {
    let mesh = data.patterns.get(pattern);
    if (!mesh) {
      mesh = buildSweep(pattern, data.depth);
      if (!mesh) return;
      data.patterns.set(pattern, mesh);
      data.sweep.add(mesh);
    }
    mesh.scale.set(slope, slope, 1);
    mesh.expose(seconds, data.sweep, persistence);
    mesh.material.color
      .setRGB(control.red, control.green, control.blue)
      .multiplyScalar(control.intensity * concentrationGain(slope));
    peak = control.intensity;
  }
  data.aperture.color
    .setRGB(control.red, control.green, control.blue)
    .multiplyScalar(peak * EMITTER_RADIANCE * data.displayGain);
}
