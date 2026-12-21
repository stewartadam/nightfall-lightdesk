// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  abs,
  atan,
  attribute,
  cameraPosition,
  cameraViewMatrix,
  Discard,
  dot,
  exp,
  Fn,
  float,
  fract,
  If,
  int,
  Loop,
  max,
  min,
  mix,
  normalize,
  positionWorld,
  pow,
  screenCoordinate,
  screenUV,
  select,
  sign,
  smoothstep,
  tan,
  uniform,
  vec2,
  vec3,
  vec4,
} from "three/tsl";
import {
  AdditiveBlending,
  BackSide,
  type DataTexture,
  MeshBasicNodeMaterial,
  type Node,
} from "three/webgpu";
import { sampleGoboProjection } from "./gobo-projection";
import { type HazeMedium, hazeDensity, hazeTransmittance } from "./haze-medium";
import type { OpticalShadowPool } from "./optical-shadow-pool";

/** Samples along each view ray through the aperture's frustum; bounds per-fragment cost. */
const RAY_MARCH_STEPS = 12;
/** Samples along view rays through apertures with a gobo or a shadow map. */
const DETAILED_RAY_MARCH_STEPS = 24;
/**
 * Smallest distance, in meters, between a view ray and the aperture that equiangular sampling
 * spreads its steps around; rays through the aperture itself would otherwise put every step on it.
 */
const MIN_EQUIANGULAR_SEPARATION = 0.05;
/** Single-scattering coefficient of the uniform stage haze, per meter. */
const HAZE_SCATTERING = 0.045;
/** Display exposure that strengthens scattering without changing beam spread or source flux. */
const SCATTERING_DISPLAY_EXPOSURE = 3;

/**
 * Screen-space noise in [0, 1) whose neighbouring pixels differ evenly, so a small blur or
 * the eye averages it away. From Jimenez, "Next Generation Post Processing in Call of Duty".
 */
const interleavedGradientNoise = Fn(([pixel]: [Node<"vec2">]) =>
  fract(fract(dot(pixel, vec2(0.06711056, 0.00583715))).mul(52.9829189)),
);

/** Per-aperture values the integrator reads for the fragment's aperture. */
export interface EmitterVolumeInputs {
  origin: Node<"vec3">;
  right: Node<"vec3">;
  up: Node<"vec3">;
  forward: Node<"vec3">;
  /** Slope X, slope Y, aperture radius and distribution power. */
  optics: Node<"vec4">;
  radiance: Node<"vec3">;
  /** Secondary split-color radiance, with w enabling the split. */
  secondary: Node<"vec4">;
  rectangular: Node<"float">;
  beamLength: Node<"float">;
  /** Shadow key selecting the aperture's optical shadow map, 0 for none. */
  sourceId: Node<"float">;
  /** Gobo address, gobo rotation, focus distance and frost. */
  pattern: Node<"vec4">;
}

/** Reads each aperture from the emitter batch's interleaved instance attributes. */
function instancedInputs(): EmitterVolumeInputs {
  const shape = attribute<"vec3">("volumeShape", "vec3");
  return {
    origin: attribute<"vec3">("volumeOrigin", "vec3"),
    right: attribute<"vec3">("volumeRight", "vec3"),
    up: attribute<"vec3">("volumeUp", "vec3"),
    forward: attribute<"vec3">("volumeForward", "vec3"),
    optics: attribute<"vec4">("volumeOptics", "vec4"),
    radiance: attribute<"vec3">("volumeRadiance", "vec3"),
    secondary: attribute<"vec4">("volumeSecondary", "vec4"),
    rectangular: shape.x,
    beamLength: shape.y,
    sourceId: shape.z,
    pattern: attribute<"vec4">("volumePattern", "vec4"),
  };
}

/** Ray-marched single scattering for each aperture drawn by the material's mesh. */
export function createEmitterVolumeMaterial(
  options: {
    /** Aperture values; defaults to the emitter batch's instance attributes. */
    inputs?: EmitterVolumeInputs;
    viewDepth?: Node<"float">;
    /** The stage haze; omitted for an even, still haze that removes no light. */
    haze?: HazeMedium;
    goboTexture?: DataTexture;
    goboStacks?: DataTexture;
    shadows?: OpticalShadowPool;
  } = {},
) {
  const atlasColumns = uniform(4);
  const inputs = options.inputs ?? instancedInputs();
  const material = new MeshBasicNodeMaterial({
    transparent: true,
    blending: AdditiveBlending,
    side: BackSide,
    depthWrite: false,
    depthTest: false,
    toneMapped: false,
  });

  material.fragmentNode = Fn(() => {
    const {
      origin,
      right,
      up,
      forward,
      optics,
      radiance,
      secondary,
      rectangular,
      beamLength,
      pattern,
    } = inputs;
    const ray = normalize(positionWorld.sub(cameraPosition));
    const offset = cameraPosition.sub(origin);
    const localOrigin = vec3(
      dot(offset, right),
      dot(offset, up),
      dot(offset, forward),
    );
    const localRay = vec3(dot(ray, right), dot(ray, up), dot(ray, forward));
    const inverseRay = sign(localRay.add(1e-8)).div(
      max(abs(localRay), vec3(1e-6)),
    );
    const extent = optics.xy.mul(beamLength).add(optics.z).mul(2);
    const a = vec3(extent.negate(), 0).sub(localOrigin).mul(inverseRay);
    const b = vec3(extent, beamLength).sub(localOrigin).mul(inverseRay);
    const lower = min(a, b);
    const upper = max(a, b);
    const enter = max(max(max(lower.x, lower.y), lower.z), 0).toVar();
    const leave = min(min(upper.x, upper.y), upper.z).toVar();
    if (options.viewDepth) {
      const viewRayZ = cameraViewMatrix.mul(vec4(ray, 0)).z;
      leave.assign(
        min(
          leave,
          float(options.viewDepth)
            .context({ getUV: () => screenUV })
            .div(min(viewRayZ, -1e-6)),
        ),
      );
    }
    // Clip the ray to the expanding aperture before sampling, avoiding long empty box intervals.
    for (const axis of ["x", "y"] as const) {
      for (const direction of [-1, 1]) {
        const slope = optics[axis].mul(2);
        const distance = localOrigin[axis]
          .mul(direction)
          .sub(optics.z.mul(2))
          .sub(localOrigin.z.mul(slope));
        const velocity = localRay[axis]
          .mul(direction)
          .sub(localRay.z.mul(slope));
        const safeVelocity = sign(velocity.add(1e-8)).mul(
          max(abs(velocity), 1e-6),
        );
        const crossing = distance.negate().div(safeVelocity);
        enter.assign(select(velocity.lessThan(0), max(enter, crossing), enter));
        leave.assign(
          select(velocity.greaterThanEqual(0), min(leave, crossing), leave),
        );
      }
    }
    // Bounding boxes overlap much more than the actual light volumes, especially for linear arrays.
    If(leave.lessThanEqual(enter), () => {
      Discard();
    });
    // Equiangular sampling (Kulla and Fajardo, "Importance Sampling Techniques for Path
    // Tracing in Participating Media"): steps spaced evenly in the angle seen from the
    // aperture crowd where light falls off fastest and cross a gobo's pattern at an even
    // pitch, so the near beam and the gobo bars stop banding at the same sample count.
    const closest = dot(localOrigin, localRay).negate();
    const separation = max(
      localOrigin.add(localRay.mul(closest)).length(),
      max(optics.z, MIN_EQUIANGULAR_SEPARATION),
    );
    const angleEnter = atan(enter.sub(closest).div(separation));
    const angleSpan = atan(leave.sub(closest).div(separation)).sub(angleEnter);
    const integral = vec3(0).toVar();
    // Offsetting each pixel's samples by a different fraction of a step turns the bands a
    // fixed sample spacing draws across gobos and shadows into fine grain.
    const jitter = interleavedGradientNoise(screenCoordinate.xy);
    // Gobo bars and shadow edges cross the ray far more often than a smooth beam's falloff,
    // so only apertures carrying them pay for the extra steps.
    const patterned = abs(pattern.x).greaterThan(0.5);
    const detailed = options.shadows
      ? patterned.or(options.shadows.covers(inputs.sourceId))
      : patterned;
    const steps = select(
      detailed,
      int(DETAILED_RAY_MARCH_STEPS),
      int(RAY_MARCH_STEPS),
    );
    const angleStep = angleSpan.div(float(steps));
    Loop({ start: int(0), end: steps, type: "int" }, ({ i }) => {
      const angle = angleEnter.add(
        float(i as Node<"int">)
          .add(jitter)
          .mul(angleStep),
      );
      const along = separation.mul(tan(angle));
      const t = closest.add(along);
      // Length of ray this sample stands for: the inverse of its sampling density.
      const stepLength = angleStep
        .mul(separation.mul(separation).add(along.mul(along)))
        .div(separation);
      const worldPoint = cameraPosition.add(ray.mul(t));
      const point = localOrigin.add(localRay.mul(t));
      // Light crosses the haze from the aperture to the sample, then from the sample to the camera.
      const medium = options.haze
        ? hazeDensity(options.haze, worldPoint).mul(
            hazeTransmittance(options.haze, max(point.z, 0).add(t)),
          )
        : float(1);
      const width = optics.xy.mul(max(point.z, 0)).add(optics.z);
      const uv = point.xy.div(width);
      const roundRadius = uv.length();
      const rectangleRadius = max(abs(uv.x), abs(uv.y));
      const radius = mix(roundRadius, rectangleRadius, rectangular);
      const distribution = select(
        radius.lessThanEqual(2),
        exp(pow(radius, optics.w).mul(-Math.log(10))),
        0,
      );
      const attenuation = float(1).div(max(width.x.mul(width.y), 1e-8));
      const transmission = options.goboTexture
        ? sampleGoboProjection(
            options.goboTexture,
            atlasColumns,
            uv,
            width,
            optics.z,
            point.z,
            pattern,
            options.goboStacks,
          )
        : float(1);
      integral.addAssign(
        mix(
          radiance,
          secondary.xyz,
          smoothstep(
            max(pattern.w.mul(0.5), 0.00001).negate(),
            max(pattern.w.mul(0.5), 0.00001),
            uv.x,
          ).mul(secondary.w),
        )
          .mul(distribution)
          .mul(attenuation)
          .mul(stepLength)
          .mul(options.shadows?.sample(worldPoint, inputs.sourceId) ?? 1)
          .mul(transmission)
          .mul(medium),
      );
    });
    // Single scattering toward the camera; every aperture adds its own colored contribution.
    const phase = float(0.35).add(
      pow(max(dot(ray.negate(), forward), 0), 8).mul(1.65),
    );
    return vec4(
      integral
        .mul(phase)
        .mul(HAZE_SCATTERING * SCATTERING_DISPLAY_EXPOSURE)
        .mul(options.haze?.scattering ?? 1),
      1,
    );
  })();

  return { material, atlasColumns };
}

export type EmitterVolumeMaterial = ReturnType<
  typeof createEmitterVolumeMaterial
>;
