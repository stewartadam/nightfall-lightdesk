// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { readFileSync } from "node:fs";

/** Count leaf samples by frame type inside a marked interval on one worker thread. */
function summarize(events, first, last) {
  const start = events.find((e) => e.name === `probe-start/${first}`);
  const end = events.find((e) => e.name === `probe-end/${last}`);
  if (!start || !end || start.tid !== end.tid || start.pid !== end.pid)
    throw Error(`Missing worker interval ${first}`);
  // Chromium can emit chunks on a sampler thread separate from the worker.
  const worker = events.filter((e) => e.pid === start.pid);
  const profile = worker.find(
    (e) => e.name === "Profile" && e.tid === start.tid,
  );
  if (!profile) throw Error("Missing worker profile");
  let time = profile.args.data.startTime;
  const frames = new Map();
  const counts = {};
  const hot = new Map();
  for (const event of worker.sort((a, b) => a.ts - b.ts)) {
    if (event.name !== "ProfileChunk" || event.id !== profile.id) continue;
    const { cpuProfile, timeDeltas } = event.args.data;
    if (!cpuProfile) continue;
    for (const node of cpuProfile.nodes ?? [])
      frames.set(node.id, node.callFrame);
    for (const [i, id] of (cpuProfile.samples ?? []).entries()) {
      time += timeDeltas[i];
      if (time < start.ts || time > end.ts) continue;
      const frame = frames.get(id);
      if (!frame) throw Error("Missing CPU frame");
      const name = frame.functionName;
      const category = name.startsWith("(")
        ? name
        : (frame.codeType ?? "unknown");
      counts[category] = (counts[category] ?? 0) + 1;
      const key =
        frame.codeType === "JS" || name.startsWith("wasm-function[")
          ? `${name} @ ${frame.url}:${frame.lineNumber + 1}:${frame.columnNumber + 1}`
          : name;
      hot.set(key, (hot.get(key) ?? 0) + 1);
    }
  }
  if (time < end.ts - 100000 || !hot.size)
    throw Error(`Incomplete CPU profile for ${first}`);
  const ranked = [...hot].sort((a, b) => b[1] - a[1]);
  const helpers = ranked.filter(([name]) => name.includes(" @ wasm://"));
  return { first, counts, top: ranked.slice(0, 5), helpers };
}

for (const path of process.argv.slice(2)) {
  const { traceEvents } = JSON.parse(readFileSync(path, "utf8"));
  const intervals = traceEvents.some((e) => e.name === "probe-end/runtime/cue")
    ? ["runtime/cue"]
    : ["edit/open", "edit/save", "verify/export", "verify/repeat 4"];
  for (const name of intervals) {
    const last = name === "verify/repeat 4" ? "verify/repeat 13" : name;
    process.stdout.write(
      `${JSON.stringify({ path, ...summarize(traceEvents, name, last) })}\n`,
    );
  }
}
