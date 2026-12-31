// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/** A closed projector-space rectangle. Touching a boundary inhibits the segment. */
export interface LaserMask {
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
}

/** Projector-local metres with the aperture at zero and rays (x, y, 1) along +Z.
 * This virtual mapping carries no assumption about world-space obstacles. */
export interface LaserExclusion extends LaserMask {
  minZ: number;
  maxZ: number;
}

/** Half-extents in normalized scanner space, CCW degrees and horizontal shear. */
export interface LaserZone {
  name: string;
  centerX: number;
  centerY: number;
  width: number;
  height: number;
  rotation: number;
  flipX: boolean;
  flipY: boolean;
  skew: number;
  masks: LaserMask[];
  exclusions: LaserExclusion[];
}

/** A newly patched virtual projector covers the uncorrected scanner square. */
export function defaultZone(): LaserZone {
  return {
    name: "Full field",
    centerX: 0,
    centerY: 0,
    width: 1,
    height: 1,
    rotation: 0,
    flipX: false,
    flipY: false,
    skew: 0,
    masks: [],
    exclusions: [],
  };
}

/** Invert locally before applying scale, shear, rotation and final placement. */
export function transform(
  x: number,
  y: number,
  zone: LaserZone,
): [number, number] {
  const angle = (zone.rotation * Math.PI) / 180;
  const c = Math.cos(angle);
  const s = Math.sin(angle);
  const v = y * zone.height * (zone.flipY ? -1 : 1);
  const u = x * zone.width * (zone.flipX ? -1 : 1) + v * zone.skew;
  return [zone.centerX + c * u - s * v, zone.centerY + s * u + c * v];
}

/** Require strictly ordered finite corners, including when restoring JSON. */
function validRect(rect: LaserMask) {
  return (
    rect &&
    [rect.minX, rect.minY, rect.maxX, rect.maxY].every(Number.isFinite) &&
    rect.minX < rect.maxX &&
    rect.minY < rect.maxY
  );
}

/** Check the entire affine image by its four extrema, independent of the current cue. */
export function zoneError(zone: LaserZone): string | null {
  if (
    !zone ||
    typeof zone.name !== "string" ||
    !zone.name.trim() ||
    zone.name.length > 80
  )
    return "Enter a zone name of 1–80 characters.";
  if (
    ![
      zone.width,
      zone.height,
      zone.centerX,
      zone.centerY,
      zone.rotation,
      zone.skew,
    ].every(Number.isFinite) ||
    typeof zone.flipX !== "boolean" ||
    typeof zone.flipY !== "boolean" ||
    zone.width <= 0 ||
    zone.height <= 0 ||
    zone.width > 1 ||
    zone.height > 1 ||
    Math.abs(zone.skew) > 1 ||
    Math.abs(zone.rotation) > 360 ||
    Math.abs(zone.centerX) > 1 ||
    Math.abs(zone.centerY) > 1
  )
    return "Check zone size, center, rotation, inversion and shear.";
  for (const x of [-1, 1]) {
    for (const y of [-1, 1]) {
      if (
        transform(x, y, zone).some((v) => Math.abs(v) > 1 + 4 * Number.EPSILON)
      )
        return "The calibrated zone extends outside the scanner field.";
    }
  }
  if (
    !Array.isArray(zone.masks) ||
    !Array.isArray(zone.exclusions) ||
    zone.masks.length + zone.exclusions.length > 64
  )
    return "Provide up to 64 masks and exclusion volumes in total.";
  for (const [i, mask] of zone.masks.entries()) {
    if (
      !validRect(mask) ||
      mask.minX < -1 ||
      mask.minY < -1 ||
      mask.maxX > 1 ||
      mask.maxY > 1
    )
      return `Mask ${i + 1} needs ordered bounds inside the scanner field.`;
  }
  for (const [i, box] of zone.exclusions.entries()) {
    if (
      !validRect(box) ||
      !Number.isFinite(box.minZ) ||
      !Number.isFinite(box.maxZ) ||
      box.minZ <= 0 ||
      box.minZ >= box.maxZ ||
      ![box.minX, box.minY, box.maxX, box.maxY].every((v) =>
        Number.isFinite(v / box.minZ),
      )
    )
      return `Volume ${i + 1} needs ordered bounds in front of the aperture.`;
  }
  return null;
}

// Match the Rust virtual scanner's eight f32 rounding units. This is not an exposure margin.
const guard = 8 * 2 ** -23;

/** Strip of allowed projections onto a unit normal, describing one pair of clipping planes. */
interface Strip {
  nx: number;
  ny: number;
  min: number;
  max: number;
}

/** A box projects to the convex hull of its two scaled end faces. Its outline
 * follows X/Y edges and possibly edges joining corresponding aperture rays.
 * Supporting strips on those normals clip the exact silhouette, including the
 * oblique sides that a bounding rectangle would incorrectly suppress. */
function project(mask: LaserMask, near = 1, far = 1) {
  const strips: Strip[] = [];
  /** Bound all eight projected corners along this candidate normal. */
  function add(nx: number, ny: number) {
    const min =
      nx * (nx < 0 ? mask.maxX : mask.minX) +
      ny * (ny < 0 ? mask.maxY : mask.minY);
    const max =
      nx * (nx < 0 ? mask.minX : mask.maxX) +
      ny * (ny < 0 ? mask.minY : mask.maxY);
    const lo = Math.min(min / near, min / far);
    const hi = Math.max(max / near, max / far);
    if (!Number.isFinite(lo) || !Number.isFinite(hi))
      throw new Error("Invalid exclusion projection.");
    strips.push({ nx, ny, min: lo - guard, max: hi + guard });
  }
  add(1, 0);
  add(0, 1);
  if (near !== far) {
    for (const x of [mask.minX, mask.maxX]) {
      for (const y of [mask.minY, mask.maxY]) {
        const length = Math.hypot(x, y);
        if (length) add(-y / length, x / length);
      }
    }
  }
  return strips;
}

/** Intersect the whole closed segment with all projected strips at a common parameter. */
function crosses(strips: Strip[], x: number, y: number, u: number, v: number) {
  let enter = 0;
  let exit = 1;
  for (const { nx, ny, min, max } of strips) {
    const origin = nx * x + ny * y;
    const delta = nx * (u - x) + ny * (v - y);
    if (delta === 0) {
      if (origin < min || origin > max) return false;
      continue;
    }
    const a = (min - origin) / delta;
    const b = (max - origin) / delta;
    enter = Math.max(enter, Math.min(a, b));
    exit = Math.min(exit, Math.max(a, b));
    if (enter > exit) return false;
  }
  return true;
}

/** Check the virtual DAC invariants before masking can conceal invalid motion.
 * The DAC repeats these checks after compensation, including the loop seam. */
function checkCycle(samples: Float32Array) {
  if (samples.length % 3 || samples.length > 3000)
    throw new Error("Expected complete triples within the 1,000 point budget.");
  if (!samples.length) return;
  if (samples[2] !== 1 || samples[samples.length - 1] !== 1)
    throw new Error("Cycles must start and finish dark.");
  let dwell = 0;
  let moving = false;
  for (let i = 0; i < samples.length; i += 3) {
    const previous = i === 0 ? samples.length - 3 : i - 3;
    const x = samples[i];
    const y = samples[i + 1];
    const dark = samples[i + 2];
    if (!(Math.abs(x) <= 1 && Math.abs(y) <= 1) || (dark !== 0 && dark !== 1))
      throw new Error(`Invalid scanner point ${i / 3}.`);
    const distance = Math.hypot(
      x - samples[previous],
      y - samples[previous + 1],
    );
    if (distance > (dark ? 1 / 16 : 1 / 64) + guard)
      throw new Error(`Excessive scanner step at point ${i / 3}.`);
    if (dark !== samples[previous + 2]) {
      if (distance !== 0)
        throw new Error(`Blanking while moving at point ${i / 3}.`);
      if (dark && !moving)
        throw new Error(`Stationary stroke ending at point ${i / 3}.`);
      moving = false;
    }
    if (!dark && distance > 0) moving = true;
    dwell = dark ? 0 : distance === 0 ? dwell + 1 : 1;
    if (dwell > 2) throw new Error(`Excessive dwell at point ${i / 3}.`);
  }
}

/** Blank both endpoints of every intersecting segment. Discard isolated
 * stationary fragments and insert coincident dark samples at new boundaries.
 * A cut can exceed the point budget, in which case the entire cycle is rejected. */
export function mapZone(
  samples: Float32Array,
  zone: LaserZone,
): { samples: Float32Array; masked: number; sourceIndices: number[] } {
  const reason = zoneError(zone);
  if (reason) throw new Error(reason);
  checkCycle(samples);
  const mapped = new Float32Array(samples.length);
  for (let i = 0; i < samples.length; i += 3) {
    const [x, y] = transform(samples[i], samples[i + 1], zone);
    mapped[i] = x;
    mapped[i + 1] = y;
    mapped[i + 2] = samples[i + 2];
  }
  checkCycle(mapped);
  const regions = [
    ...zone.masks.map((mask) => project(mask)),
    ...zone.exclusions.map((box) => project(box, box.minZ, box.maxZ)),
  ];
  if (!regions.length)
    return {
      samples: mapped,
      masked: 0,
      sourceIndices: Array.from({ length: mapped.length / 3 }, (_, i) => i),
    };
  for (let i = 3; i < samples.length; i += 3) {
    if (samples[i - 1] || samples[i + 2]) continue;
    if (
      regions.some((region) =>
        crosses(region, mapped[i - 3], mapped[i - 2], mapped[i], mapped[i + 1]),
      )
    ) {
      mapped[i - 1] = 1;
      mapped[i + 2] = 1;
    }
  }
  let start = 0;
  let moving = false;
  for (let i = 3; i < mapped.length; i += 3) {
    if (!mapped[i + 2]) {
      if (mapped[i - 1]) start = i;
      else if (
        mapped[i] !== mapped[start] ||
        mapped[i + 1] !== mapped[start + 1]
      )
        moving = true;
    } else if (!mapped[i - 1]) {
      if (!moving) for (let j = start; j < i; j += 3) mapped[j + 2] = 1;
      moving = false;
    }
  }
  const output: number[] = [];
  const sourceIndices: number[] = [];
  let masked = 0;
  for (let i = 0; i < mapped.length; i += 3) {
    const x = mapped[i],
      y = mapped[i + 1],
      dark = mapped[i + 2];
    if (dark && !samples[i + 2]) masked++;
    if (i && dark !== mapped[i - 1] && samples[i - 1] === samples[i + 2]) {
      if (dark) output.push(mapped[i - 3], mapped[i - 2], 1);
      else output.push(x, y, 1);
      sourceIndices.push(dark ? i / 3 - 1 : i / 3);
    }
    output.push(x, y, dark);
    sourceIndices.push(i / 3);
  }
  const result = new Float32Array(output);
  checkCycle(result);
  return { samples: result, masked, sourceIndices };
}
