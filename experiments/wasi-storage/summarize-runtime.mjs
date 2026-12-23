// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { readFileSync } from "node:fs";

/** Summarize an even or odd series with nearest-rank p95 and conventional median. */
function distribution(values) {
  const sorted = values.toSorted((a, b) => a - b);
  const n = sorted.length;
  if (!n || !sorted.every(Number.isFinite))
    throw Error("Missing timing sample");
  return {
    median: (sorted[Math.floor((n - 1) / 2)] + sorted[Math.floor(n / 2)]) / 2,
    p95: sorted[Math.ceil(n * 0.95) - 1],
  };
}

/** Pool individual samples across runs while retaining each run's median for comparisons. */
function summarize(rows, stage) {
  const samples = rows.flatMap((row) => row[stage].samples);
  const result = {
    ...distribution(samples),
    runs: rows.map((row) => row[stage].median),
  };
  if (rows[0][stage].ticks) {
    result.hz = (1000 * samples.length) / samples.reduce((a, b) => a + b, 0);
    result.latePercent =
      (100 * samples.filter((ms) => ms > 1000 / 60).length) / samples.length;
    result.tick = distribution(rows.flatMap((row) => row[stage].ticks.samples));
    result.drain = distribution(
      rows.flatMap((row) =>
        row[stage].samples.map((ms, i) => ms - row[stage].ticks.samples[i]),
      ),
    );
  }
  return result;
}

const groups = new Map();
let trackBytes;
for (const file of process.argv.slice(2)) {
  const lines = readFileSync(file, "utf8").split("\n");
  const rows = lines
    .filter(
      (line) => line.startsWith('{"runtime":') || line.startsWith('{"phase":'),
    )
    .map((line) => JSON.parse(line));
  for (const [i, row] of rows.entries()) {
    if (!row.runtime) continue;
    const open = rows[i - 1];
    if (
      open?.name !== "open" ||
      open.host !== row.host ||
      open.phase !== row.runtime ||
      open.profile !== (process.env.WASI_BUILD_PROFILE ?? "release")
    )
      throw Error(`Missing paired open for ${row.host} in ${file}`);
    if (row.host.endsWith("-sync")) {
      const track = Object.keys(open.reads).find((path) =>
        path.endsWith("/lofi.mp3"),
      );
      const bytes = open.reads[track];
      if (!bytes || (trackBytes !== undefined && trackBytes !== bytes))
        throw Error(`Missing or mixed startup track sizes in ${file}`);
      trackBytes = bytes;
    }
    const key = `${row.runtime}/${row.host}`;
    if (!groups.has(key)) groups.set(key, []);
    groups
      .get(key)
      .push({ ...row, openMs: open.ms, stages: open.stages ?? [] });
  }
}
if (!groups.size) throw Error("Pass engine-io attachments or wrapper logs");
for (const [key, rows] of groups) {
  const summary = { key, runs: rows.length };
  const names = rows[0].stages.map(([name]) => name);
  for (const { stages } of rows) {
    if (
      names.length !== stages.length ||
      stages.some(([name], i) => name !== names[i])
    )
      throw Error(`Inconsistent open checkpoints for ${key}`);
  }
  summary.openStages = names.map((name, i) => [
    name,
    distribution(rows.map((row) => row.stages[i][1])).median,
  ]);
  for (const field of [
    "loadMs",
    "compileMs",
    "openMs",
    "wasmBytes",
    "pagesStart",
    "pagesEnd",
  ])
    summary[field] = distribution(rows.map((row) => row[field])).median;
  for (const stage of ["idle", "cue", "fx", "selection", "programmer"])
    summary[stage] = summarize(rows, stage);
  process.stdout.write(`${JSON.stringify(summary)}\n`);
}
