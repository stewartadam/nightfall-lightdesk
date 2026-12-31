// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { LaserVertex } from "../../types";

export type Drawing = LaserVertex[][];
export const maxVertices = 512;
export const generators = ["Polygon", "Arc", "Spiral", "Beam array"] as const;
export type Generator = (typeof generators)[number];

/** Each generated beam travels a small distance rather than dwelling on a point. */
export function generateDrawing(
  shape: Generator,
  count: number,
  rgb: number,
): Drawing {
  if (!Number.isInteger(count) || count < 3 || count > 12)
    throw new Error("Choose 3–12 divisions.");
  if (shape === "Beam array") {
    return Array.from({ length: count }, (_, index) => {
      const x = -0.88 + (1.76 * index) / (count - 1);
      return [
        { x, y: -0.025, rgb },
        { x, y: 0.025, rgb },
      ];
    });
  }
  const steps =
    shape === "Polygon" ? count : shape === "Spiral" ? 20 * count : 48;
  const sweep =
    shape === "Polygon" ? 2 : shape === "Spiral" ? 2 * count : count / 7;
  const line = Array.from({ length: steps + 1 }, (_, index) => {
    const t = index / steps;
    const angle = (t - (shape === "Arc" ? 0.5 : 0)) * sweep * Math.PI;
    const radius = shape === "Spiral" ? 0.08 + 0.8 * t : 0.88;
    return { x: radius * Math.sin(angle), y: radius * Math.cos(angle), rgb };
  });
  if (shape === "Polygon") line[steps] = { ...line[0] };
  return [line];
}

/** Count actual source vertices including closure points, before resampling. */
export function vertexCount(drawing: Drawing) {
  return drawing.reduce((n, path) => n + path.length, 0);
}

/** Interpolate each channel separately to avoid carrying one component into the next. */
function mixRgb(a: number, b: number, t: number) {
  let color = 0;
  for (const shift of [0, 8, 16]) {
    const start = (a >> shift) & 255;
    const end = (b >> shift) & 255;
    color |= Math.round(start + (end - start) * t) << shift;
  }
  return color;
}

/** A crossfade shares one cycle in source order with complementary channel gains. */
export function crossfade(a: Drawing, b: Drawing, t: number): Drawing {
  if (t === 0) return a;
  if (t === 1) return b;
  /** Preserve vertex order and all explicit blanking breaks at every intermediate weight. */
  const tint = (drawing: Drawing, gain: number) =>
    drawing.map((path) =>
      path.map((p) => ({ ...p, rgb: mixRgb(0, p.rgb, gain) })),
    );
  return [...tint(a, 1 - t), ...tint(b, t)];
}

/** Classify closed paths by winding, rejecting ambiguous zero-area boundaries. */
function winding(line: LaserVertex[]) {
  const first = line[0];
  const last = line[line.length - 1];
  if (first.x !== last.x || first.y !== last.y) return 0;
  const area = line
    .slice(1)
    .reduce((sum, p, i) => sum + line[i].x * p.y - p.x * line[i].y, 0);
  return Math.abs(area) < 1e-8 ? null : Math.sign(area);
}

/** Arc-length knots preserve both drawings' corners and avoid pairing scanner samples. */
function knots(line: LaserVertex[]) {
  const lengths = [0];
  for (let i = 1; i < line.length; i++) {
    const d = Math.hypot(line[i].x - line[i - 1].x, line[i].y - line[i - 1].y);
    if (!d || line[i].rgb !== line[0].rgb) return null;
    lengths.push(lengths[i - 1] + d);
  }
  return lengths.map((n) => n / lengths[lengths.length - 1]);
}

/** Return exact endpoint coordinates at existing knots, including explicit closures. */
function sample(line: LaserVertex[], times: number[], u: number) {
  const i = times.findIndex((time) => time >= u);
  const b = line[i];
  if (times[i] === u) return b;
  const a = line[i - 1];
  const t = (u - times[i - 1]) / (times[i] - times[i - 1]);
  return { x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t, rgb: a.rgb };
}

/** Match authored stroke order only. Reject reversed, open/closed and multicolor mismatches. */
export function prepareMorph(a: Drawing, b: Drawing) {
  if (!a.length || a.length !== b.length) return null;
  const pairs: [LaserVertex, LaserVertex][][] = [];
  for (let i = 0; i < a.length; i++) {
    const p = a[i],
      q = b[i];
    if (
      p.length < 2 ||
      q.length < 2 ||
      winding(p) === null ||
      winding(p) !== winding(q)
    )
      return null;
    const x = p[p.length - 1],
      y = q[q.length - 1];
    if ((x.x - p[0].x) * (y.x - q[0].x) + (x.y - p[0].y) * (y.y - q[0].y) < 0)
      return null;
    const s = knots(p),
      r = knots(q);
    if (!s || !r) return null;
    const fractions = Array.from(new Set([...s, ...r])).sort((a, b) => a - b);
    pairs.push(fractions.map((t) => [sample(p, s, t), sample(q, r, t)]));
  }
  /** The optimizer validates the generated strokes at each sampled transition position. */
  return (t: number): Drawing =>
    pairs.map((pair) =>
      pair.map(([p, q]) => ({
        x: p.x + (q.x - p.x) * t,
        y: p.y + (q.y - p.y) * t,
        rgb: mixRgb(p.rgb, q.rgb, t),
      })),
    );
}
