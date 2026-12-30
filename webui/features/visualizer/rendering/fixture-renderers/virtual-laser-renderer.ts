// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  abs,
  dot,
  float,
  materialColor,
  normalView,
  positionGeometry,
  positionViewDirection,
  smoothstep,
} from "three/tsl";
import {
  AdditiveBlending,
  BoxGeometry,
  BufferGeometry,
  DoubleSide,
  Float32BufferAttribute,
  Group,
  MathUtils,
  Mesh,
  MeshBasicMaterial,
  MeshBasicNodeMaterial,
  MeshStandardMaterial,
} from "three/webgpu";
import {
  type LaserReferencePattern,
  laserPatternAt,
} from "../../../../lib/laser-reference-scan";
import { inspectLaserScan } from "../../../../lib/laser-scan-inspector";
import { excludeFromSelection } from "../../model/selection-exclusion";
import type { FixtureInstance } from "../../model/types";
import { EMITTER_RADIANCE } from "../emitter-radiance";
import type { EmitterColor } from "../geometry-builder";

/** Fixed preview extent in meters, independent of scanner angle. */
const THROW = 12;

/** Per-projector geometry, reused across cue and programmer changes. */
export interface LaserData {
  sweep: Group;
  elementLabel: string;
  aperture: MeshBasicMaterial;
  displayGain: number;
  patterns: Map<
    LaserReferencePattern,
    Mesh<BufferGeometry, MeshBasicNodeMaterial>
  >;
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

/** Approximate the longer scattering path at grazing angles and fade out in haze. */
function sweepMaterial(): MeshBasicNodeMaterial {
  const material = new MeshBasicNodeMaterial({
    transparent: true,
    depthWrite: false,
    blending: AdditiveBlending,
    side: DoubleSide,
    forceSinglePass: true,
  });
  const distance = positionGeometry.z;
  const incidence = abs(dot(normalView, positionViewDirection));
  const scattering = float(0.45).div(incidence.add(0.14));
  const falloff = float(1.4).div(distance.mul(0.65).add(1));
  const fade = smoothstep(THROW * 0.6, THROW, distance).oneMinus();
  material.colorNode = materialColor.rgb.mul(scattering).mul(falloff).mul(fade);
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
      sweep,
      elementLabel,
      displayGain,
      aperture,
      patterns: new Map(),
    },
  };
}

/** Normalized virtual aperture controls, including the projector's custom attributes. */
export interface LaserControls {
  Pattern?: number;
  ScanX?: number;
  ScanY?: number;
  ScanRotation?: number;
  zoom?: number;
}

/** Convert a centered eight-bit offset to a symmetric ±20° optical deflection. */
function deflection(level = 0.5): number {
  const step = Math.round(MathUtils.clamp(level, 0, 1) * 255);
  const offset = step < 128 ? (step - 128) / 128 : (step - 128) / 127;
  return MathUtils.degToRad(20 * offset);
}

/** Update the selected path and spread without reallocating geometry on every frame. */
export function updateVirtualLaser(
  data: LaserData,
  colors: Map<string, EmitterColor & LaserControls>,
): void {
  const control = colors.get(data.elementLabel) ?? colors.get("0");
  for (const mesh of data.patterns.values()) mesh.visible = false;
  data.aperture.color.setRGB(0, 0, 0);
  if (!control || !(control.intensity > 0)) return;

  const pattern = laserPatternAt(control.Pattern ?? 0);
  let mesh = data.patterns.get(pattern);
  if (!mesh) {
    const scan = inspectLaserScan(pattern, 30_000, 30)?.samples;
    if (!scan?.length) return;
    mesh = excludeFromSelection(
      new Mesh(laserSweepGeometry(scan), sweepMaterial()),
    );
    mesh.name = `Laser_${pattern}`;
    data.patterns.set(pattern, mesh);
    data.sweep.add(mesh);
  }
  const zoom = MathUtils.clamp(control.zoom ?? 0.5, 0, 1);
  const slope = Math.tan(MathUtils.degToRad(6 + 24 * zoom));
  mesh.scale.set(slope, slope, 1);
  // Rotate in the pattern plane before steering the entire sweep at its aperture.
  // Local -X points right when viewed from behind this +Z projector.
  data.sweep.rotation.set(
    -deflection(control.ScanY),
    -deflection(control.ScanX),
    -2 * Math.PI * (control.ScanRotation ?? 0),
    "YXZ",
  );
  mesh.visible = true;
  mesh.material.color
    .setRGB(control.red, control.green, control.blue)
    .multiplyScalar(control.intensity);
  data.aperture.color
    .copy(mesh.material.color)
    .multiplyScalar(EMITTER_RADIANCE * data.displayGain);
}
