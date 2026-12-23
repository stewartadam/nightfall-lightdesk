// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { readFileSync } from "node:fs";

/** Report median and nearest-rank p95 across the pooled observations. */
function stats(values) {
  const sorted = values.toSorted((a, b) => a - b);
  const n = sorted.length;
  if (!n || !sorted.every(Number.isFinite)) throw Error("Missing samples");
  return [
    (sorted[Math.floor((n - 1) / 2)] + sorted[Math.floor(n / 2)]) / 2,
    sorted[Math.ceil(n * 0.95) - 1],
  ].map((x) => Number(x.toFixed(2)));
}

/** Use differences between cumulative renderer publications, excluding partial windows. */
function renderRate({ windows }) {
  const [start, first] = windows[0];
  const [end, last] = windows.at(-1);
  if (last <= first || end <= start) throw Error("Visualizer stalled");
  return ((last - first) * 1000) / (end - start);
}

const rows = readFileSync(process.argv[2], "utf8")
  .split("\n")
  .filter((line) => line.startsWith('{"rotation":'))
  .map((line) => JSON.parse(line));
for (const host of ["bindgen", "p1-json", "p1-sync"]) {
  const runs = rows.filter((row) => row.host === host);
  if (runs.map((r) => r.rotation).join() !== "0,1,2")
    throw Error(`Incomplete rotations for ${host}`);
  for (const edit of [0, 1]) {
    const phases = runs.map((r) => r.phases[edit]);
    const summary = {
      host,
      edit,
      init: stats(runs.map((r) => r.init)),
      synced: stats(runs.map((r) => r.synced)),
      MiB: stats(runs.map((r) => r.pages / 16)),
      tick: stats(phases.flatMap((p) => p.ticks.map(([, ms]) => ms))),
      ticksPerSecond: stats(
        phases.map((p) => (p.ticks.length * 1000) / (p.to - p.from)),
      ),
      render: phases.map(renderRate).map((x) => Number(x.toFixed(2))),
      updates: phases.map((p) => p.updates),
    };
    for (const key of edit ? ["go", "raf", "select", "red"] : ["go", "raf"])
      summary[key] = stats(phases.flatMap((p) => p[key]));
    process.stdout.write(`${JSON.stringify(summary)}\n`);
  }
}
