// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { Box2, type Curve, Line3, type Vector2, Vector3 } from "three";
import type { LaserVertex } from "../../types";
import { type Drawing, maxVertices } from "./vector-geometry";

export const fileLimit = 128 * 1024;

/** Import one 2D true-color frame in big-endian ILDA format 5. The optimizer regenerates blanked travel between lit strokes. */
export function readIlda(buffer: ArrayBuffer): Drawing {
  const data = new DataView(buffer);
  const magic = 0x494c4441;
  if (
    buffer.byteLength < 32 ||
    buffer.byteLength > fileLimit ||
    data.getUint32(0) !== magic ||
    data.getUint8(7) !== 5
  )
    throw new Error("Choose a single 2D true-color ILDA frame (format 5).");
  const count = data.getUint16(24);
  const end = 32 + count * 8;
  if (
    !count ||
    count > 8192 ||
    (buffer.byteLength !== end &&
      (buffer.byteLength !== end + 32 ||
        data.getUint32(end) !== magic ||
        data.getUint16(end + 24) !== 0))
  )
    throw new Error("Expected one complete frame of up to 8,192 records.");
  const drawing: Drawing = [];
  let stroke: LaserVertex[] | undefined;
  let vertices = 0;
  for (let i = 32; i < end; i += 8) {
    const flags = data.getUint8(i + 4);
    if ((flags & 128) !== 0 && i + 8 !== end)
      throw new Error("Unexpected end-of-frame marker.");
    if (flags & 64) {
      stroke = undefined;
      continue;
    }
    if (!stroke) {
      stroke = [];
      drawing.push(stroke);
    }
    if (++vertices > maxVertices)
      throw new Error("Frame exceeds 512 lit vertices.");
    stroke.push({
      x: data.getInt16(i) / 32768,
      y: data.getInt16(i + 2) / 32768,
      rgb:
        data.getUint8(i + 5) |
        (data.getUint8(i + 6) << 8) |
        (data.getUint8(i + 7) << 16),
    });
  }
  if (!drawing.length || drawing.some((line) => line.length < 2))
    throw new Error("Each lit stroke needs at least two vertices.");
  return drawing;
}

/** Subdivide until the curve stays within the drawing tolerance at quarter intervals. */
function flatten(
  curve: Curve<Vector2>,
  tolerance: number,
  append: (point: Vector2) => void,
  lo = 0,
  hi = 1,
  depth = 0,
) {
  const start = curve.getPoint(lo),
    end = curve.getPoint(hi);
  const chord = new Line3(
    new Vector3(start.x, start.y, 0),
    new Vector3(end.x, end.y, 0),
  );
  for (const fraction of [0.25, 0.5, 0.75]) {
    const mid = curve.getPoint(lo + (hi - lo) * fraction);
    const point = new Vector3(mid.x, mid.y, 0);
    const nearest = start.equals(end)
      ? chord.start
      : chord.closestPointToPoint(point, true, new Vector3());
    if (point.distanceTo(nearest) > tolerance) {
      if (depth === 12) throw new Error("Curve is too complex to flatten.");
      const half = (lo + hi) / 2;
      flatten(curve, tolerance, append, lo, half, depth + 1);
      flatten(curve, tolerance, append, half, hi, depth + 1);
      return;
    }
  }
  append(end);
}

/** Parse only self-contained outlines, never attaching foreign markup to the live page. */
export async function readSvg(text: string): Promise<Drawing> {
  if (
    text.length > fileLimit ||
    /<!DOCTYPE|<!ENTITY|<\?xml-stylesheet/i.test(text)
  )
    throw new Error("Choose a small SVG without external references.");
  const root = new DOMParser().parseFromString(
    text,
    "image/svg+xml",
  ).documentElement;
  if (
    root.nodeName !== "svg" ||
    root.querySelector("parsererror") ||
    root.childElementCount > maxVertices
  )
    throw new Error("Could not parse an SVG drawing.");
  const elements = [root, ...root.querySelectorAll("*")];
  if (elements.length > maxVertices) throw new Error("Too many SVG elements.");
  for (const node of elements) {
    if (
      !/^(svg|g|path|polyline|polygon|line|circle|ellipse|rect|title|desc)$/.test(
        node.nodeName,
      )
    )
      throw new Error(
        "Convert text, references and other objects into SVG outlines.",
      );
    for (const attr of node.attributes) {
      if (
        /^(on|href|style|class|opacity|display|visibility|mask|clip-path|stroke-dash)/i.test(
          attr.localName,
        ) ||
        /url\s*\(/i.test(attr.value)
      )
        throw new Error(
          "Use simple outlines without masks, styles or references.",
        );
    }
  }
  const { SVGLoader } = await import("three/examples/jsm/loaders/SVGLoader.js");
  const { paths } = new SVGLoader().parse(text);
  const bounds = new Box2();
  for (const shape of paths)
    for (const sub of shape.subPaths) {
      for (const curve of sub.curves)
        for (const point of curve.getPoints(8)) bounds.expandByPoint(point);
    }
  const size = Math.max(
    bounds.max.x - bounds.min.x,
    bounds.max.y - bounds.min.y,
  );
  if (!Number.isFinite(size) || size <= 0)
    throw new Error("No usable SVG outlines.");
  const cx = (bounds.max.x + bounds.min.x) / 2,
    cy = (bounds.max.y + bounds.min.y) / 2;
  const drawing: Drawing = [];
  let vertices = 0;
  for (const shape of paths) {
    const { stroke, fill } = shape.userData.style as {
      stroke?: string;
      fill?: string;
    };
    const color = stroke && stroke !== "none" ? stroke : fill;
    if (!color || color === "none") continue;
    if (!/^#(?:[\da-f]{3}|[\da-f]{6})$/i.test(color))
      throw new Error("Use solid hex SVG colors.");
    const packed = Number.parseInt(
      color.length === 4
        ? color.slice(1).replace(/./g, "$&$&")
        : color.slice(1),
      16,
    );
    // SVG defaults to black ink. Use a neutral projector color for black outlines.
    const rgb = packed || 0xffffff;
    for (const sub of shape.subPaths) {
      const line: LaserVertex[] = [];
      /** Remove only identical neighbors introduced where curve pieces meet. */
      const append = (point: Vector2) => {
        const x = ((point.x - cx) * 1.8) / size,
          y = ((cy - point.y) * 1.8) / size;
        if (!(Math.abs(x) <= 1 && Math.abs(y) <= 1))
          throw new Error("SVG coordinate is outside the scan area.");
        const last = line[line.length - 1];
        if (last && Math.hypot(last.x - x, last.y - y) < 1e-8) return;
        if (++vertices > maxVertices)
          throw new Error("SVG exceeds 512 vertices after flattening.");
        line.push({ x, y, rgb });
      };
      if (!sub.curves.length) continue;
      append(sub.curves[0].getPoint(0));
      for (const curve of sub.curves) flatten(curve, size / 1000, append);
      if (sub.autoClose) append(sub.curves[0].getPoint(0));
      if (line.length < 2) throw new Error("Remove isolated SVG points.");
      drawing.push(line);
    }
  }
  if (!drawing.length) throw new Error("No visible SVG outlines.");
  return drawing;
}
