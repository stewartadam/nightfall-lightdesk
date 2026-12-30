// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { LaserReferencePattern } from "../../lib/laser-reference-scan";

/** Virtual fixture selector positions, expressed as normalized programmer values. */
export const patterns: {
  key: LaserReferencePattern;
  label: string;
  value: number;
}[] = [
  { key: "fan", label: "Fan", value: 0 },
  { key: "line", label: "Line", value: 0.2 },
  { key: "wave", label: "Wave", value: 0.4 },
  { key: "circle", label: "Circle", value: 0.5 },
  { key: "tunnel", label: "Tunnel", value: 0.7 },
  { key: "disconnected", label: "Split fan", value: 1 },
];

/** Build separate SVG subpaths for drawing and travel, including both endpoints at each change. */
export function trace(samples: Float32Array) {
  const paths = ["", ""];
  let previous = -1;
  for (let i = 3; i < samples.length; i += 3) {
    const kind = samples[i - 1] || samples[i + 2] ? 1 : 0;
    if (kind !== previous)
      paths[kind] += `M${samples[i - 3]} ${-samples[i - 2]}`;
    paths[kind] += `L${samples[i]} ${-samples[i + 1]}`;
    previous = kind;
  }
  return { lit: paths[0], travel: paths[1] };
}
