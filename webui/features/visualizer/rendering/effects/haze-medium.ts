// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { exp, float, max, texture3D, uniform, vec3 } from "three/tsl";
import {
  Data3DTexture,
  LinearFilter,
  type Node,
  RedFormat,
  RepeatWrapping,
  UnsignedByteType,
  Vector3,
} from "three/webgpu";

/** Texels along each edge of the haze density volume. */
export const HAZE_NOISE_SIZE = 32;
/**
 * Meters along each world axis one repeat of the density volume covers when sampled for large
 * clouds. Haze settles in layers, so clouds are about twice as wide as they are tall.
 */
const HAZE_NOISE_TILE_METERS = new Vector3(9, 4.5, 9);
/**
 * Meters along each world axis one repeat covers when the same volume is sampled again for
 * wisps. The ratio to {@link HAZE_NOISE_TILE_METERS} is far from a whole number, so the two
 * repeats never line up.
 */
const HAZE_WISP_TILE_METERS = new Vector3(3.4, 1.7, 3.4);
/** Meters per second the haze drifts along each world axis. */
const HAZE_WIND = new Vector3(0.09, 0.015, 0.05);
/** How much faster wisps drift than the clouds carrying them, so the haze slowly churns. */
const HAZE_WISP_WIND_SCALE = 1.7;
/**
 * Weights of the cloud and wisp readings in the density variation. The two readings are
 * independent, so together they spread about as far as one reading alone.
 */
const HAZE_CLOUD_WEIGHT = 0.75;
const HAZE_WISP_WEIGHT = 0.55;
/**
 * Share of light the haze removes per meter travelled at full haze. Scattering toward the
 * camera is a display-tuned value, so this is tuned separately instead of derived from it.
 */
const HAZE_EXTINCTION = 0.012;
/**
 * Light path, aperture to sample to camera, at which extinction leaves beams as bright as
 * haze without it. Typical rigs sit this far from the viewer, so extinction fades farther
 * beams and lifts nearer ones instead of dimming the whole stage.
 */
const HAZE_REFERENCE_PATH_METERS = 15;
/**
 * Standard deviations of the summed noise that reach the ends of the byte range. Summed
 * octaves cluster around their mean, so stretching by the extreme value alone would leave
 * most of the stage at nearly average density.
 */
const NOISE_CONTRAST_DEVIATIONS = 2.2;
/** Lattice cells per repeat for each layer of the density noise, coarse to fine. */
const NOISE_OCTAVE_CELLS = [3, 6] as const;
/** Weight of each noise layer; the coarse layer shapes the clouds, the fine one breaks them up. */
const NOISE_OCTAVE_WEIGHTS = [0.65, 0.35] as const;

/** The haze filling the stage: how much light it scatters and how uneven it is. */
export interface HazeMedium {
  /** Live multiplier on how much light the haze scatters toward the camera. */
  scattering: ReturnType<typeof uniform<"float">>;
  /** How far local density strays from the average; 0 is perfectly even haze. */
  variation: ReturnType<typeof uniform<"float">>;
  /** World-space offset of the density volume, advanced each frame so the haze drifts. */
  drift: ReturnType<typeof uniform<"vec3">>;
  /** World-space offset of the wisp reading, drifting faster than {@link drift}. */
  wispDrift: ReturnType<typeof uniform<"vec3">>;
  /** Repeating density volume averaging one half. */
  noise: Data3DTexture;
}

/** Deterministic pseudo-random value in [0, 1) for one lattice point of one noise layer. */
function latticeValue(x: number, y: number, z: number, seed: number): number {
  let hash =
    Math.imul(x, 374761393) ^
    Math.imul(y, 668265263) ^
    Math.imul(z, 2147483647) ^
    Math.imul(seed, 1274126177);
  hash = Math.imul(hash ^ (hash >>> 13), 1274126177);
  return ((hash ^ (hash >>> 16)) >>> 0) / 4294967296;
}

/** Smoothly interpolated lattice noise that repeats every `cells` cells on each axis. */
function tileableValueNoise(
  u: number,
  v: number,
  w: number,
  cells: number,
  seed: number,
): number {
  const position = [u * cells, v * cells, w * cells];
  const base = position.map(Math.floor);
  const blend = position.map((value, axis) => {
    const fraction = value - base[axis];
    return fraction * fraction * (3 - 2 * fraction);
  });
  let total = 0;
  for (let corner = 0; corner < 8; corner++) {
    const offset = [corner & 1, (corner >> 1) & 1, (corner >> 2) & 1];
    const weight = offset.reduce(
      (product, bit, axis) => product * (bit ? blend[axis] : 1 - blend[axis]),
      1,
    );
    total +=
      weight *
      latticeValue(
        (base[0] + offset[0]) % cells,
        (base[1] + offset[1]) % cells,
        (base[2] + offset[2]) % cells,
        seed,
      );
  }
  return total;
}

/**
 * Builds the bytes of a cubic density volume that repeats seamlessly on every axis. The
 * values are stretched around a mean of one half so a few standard deviations span the byte
 * range, which keeps sampling from changing the average amount of haze while giving clouds
 * clear edges.
 */
export function hazeNoiseData(size: number = HAZE_NOISE_SIZE): Uint8Array {
  const values = new Float32Array(size ** 3);
  let sum = 0;
  for (let z = 0; z < size; z++) {
    for (let y = 0; y < size; y++) {
      for (let x = 0; x < size; x++) {
        let value = 0;
        NOISE_OCTAVE_CELLS.forEach((cells, octave) => {
          value +=
            NOISE_OCTAVE_WEIGHTS[octave] *
            tileableValueNoise(x / size, y / size, z / size, cells, octave + 1);
        });
        values[x + size * (y + size * z)] = value;
        sum += value;
      }
    }
  }
  const mean = sum / values.length;
  let variance = 0;
  for (const value of values) variance += (value - mean) ** 2;
  const reach = Math.sqrt(variance / values.length) * NOISE_CONTRAST_DEVIATIONS;
  const data = new Uint8Array(values.length);
  values.forEach((value, index) => {
    const stretched = (value - mean) / Math.max(reach, 1e-6);
    data[index] = Math.round(
      127.5 + Math.max(-1, Math.min(1, stretched)) * 127.5,
    );
  });
  return data;
}

/** Creates the stage haze with its density volume; release it with {@link disposeHazeMedium}. */
export function createHazeMedium(): HazeMedium {
  const noise = new Data3DTexture(
    hazeNoiseData(),
    HAZE_NOISE_SIZE,
    HAZE_NOISE_SIZE,
    HAZE_NOISE_SIZE,
  );
  noise.name = "haze-density";
  noise.format = RedFormat;
  noise.type = UnsignedByteType;
  noise.minFilter = LinearFilter;
  noise.magFilter = LinearFilter;
  noise.wrapS = RepeatWrapping;
  noise.wrapT = RepeatWrapping;
  noise.wrapR = RepeatWrapping;
  noise.unpackAlignment = 1;
  noise.needsUpdate = true;
  return {
    scattering: uniform(1),
    variation: uniform(0),
    drift: uniform(new Vector3()),
    wispDrift: uniform(new Vector3()),
    noise,
  };
}

/** Frees the GPU copy of the haze density volume. */
export function disposeHazeMedium(medium: HazeMedium): void {
  medium.noise.dispose();
}

/**
 * Moves the haze to where the wind has carried it `seconds` after an arbitrary start. Each
 * offset wraps at one repeat of the scale it is read at, which keeps it precise over long
 * sessions without a jump.
 */
export function advanceHaze(medium: HazeMedium, seconds: number): void {
  /** Writes how far the wind carried the haze at `speed` times its rate, wrapped at `tile`. */
  const wrap = (target: Vector3, speed: number, tile: Vector3) =>
    target.set(
      (HAZE_WIND.x * speed * seconds) % tile.x,
      (HAZE_WIND.y * speed * seconds) % tile.y,
      (HAZE_WIND.z * speed * seconds) % tile.z,
    );
  wrap(medium.drift.value, 1, HAZE_NOISE_TILE_METERS);
  wrap(medium.wispDrift.value, HAZE_WISP_WIND_SCALE, HAZE_WISP_TILE_METERS);
}

/**
 * Local haze density at a world position, relative to an average of one. The volume is read
 * twice, once stretched over metres-wide clouds and once, drifting faster, for the wisps
 * inside them. Sampled at an explicit mip level so it is valid inside the ray-march loop.
 */
export function hazeDensity(
  medium: HazeMedium,
  worldPosition: Node<"vec3">,
): Node<"float"> {
  const cloud = texture3D(
    medium.noise,
    worldPosition.sub(medium.drift).div(vec3(HAZE_NOISE_TILE_METERS)),
  ).level(float(0)).r;
  const wisp = texture3D(
    medium.noise,
    worldPosition.sub(medium.wispDrift).div(vec3(HAZE_WISP_TILE_METERS)),
  ).level(float(0)).r;
  const deviation = cloud
    .mul(2)
    .sub(1)
    .mul(HAZE_CLOUD_WEIGHT)
    .add(wisp.mul(2).sub(1).mul(HAZE_WISP_WEIGHT));
  return max(float(1).add(deviation.mul(medium.variation)), 0) as Node<"float">;
}

/**
 * Share of light that survives `pathLength` meters of travel through the haze, relative to
 * a path of {@link HAZE_REFERENCE_PATH_METERS}: nearer light is lifted and farther light
 * fades, so the Haze slider still scales the brightness of a typical rig in proportion.
 */
export function hazeTransmittance(
  medium: HazeMedium,
  pathLength: Node<"float">,
): Node<"float"> {
  return exp(
    pathLength
      .sub(HAZE_REFERENCE_PATH_METERS)
      .mul(medium.scattering)
      .mul(-HAZE_EXTINCTION),
  ) as Node<"float">;
}
