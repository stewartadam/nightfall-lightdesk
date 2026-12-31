// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { readFile } from "node:fs/promises";

/** Parse one externally observed monotonic timestamp. Never interpret absent feedback as a stop. */
function time(ms) {
  if (!Number.isFinite(ms) || ms < 0)
    throw new Error(
      "Expected a nonnegative monotonic timestamp in milliseconds",
    );
  return ms;
}

/** Preserve the sign of paired timing errors. Positive skew means the right unit lagged. */
function synchronization(markers) {
  if (!Array.isArray(markers) || markers.length < 2)
    throw new Error("Need at least two common optical markers");
  let previous;
  const offsets = markers.map(({ leftMs, rightMs }) => {
    if (previous && (leftMs <= previous.leftMs || rightMs <= previous.rightMs))
      throw new Error("Markers must advance on both units");
    previous = { leftMs, rightMs };
    return time(rightMs) - time(leftMs);
  });
  const durationMs = markers.at(-1).leftMs - markers[0].leftMs;
  const driftMs = offsets.at(-1) - offsets[0];
  const driftPpm = (driftMs / durationMs) * 1e6;
  if (!Number.isFinite(driftPpm)) throw new Error("Invalid timing interval");
  return {
    durationMs,
    startSkewMs: offsets[0],
    driftMs,
    driftPpm,
    peakAbsoluteSkewMs: offsets.reduce(
      (max, v) => Math.max(max, Math.abs(v)),
      0,
    ),
  };
}

/** Match observations against private device identity before removing serials from the summary. */
export function analyze(inventory, run) {
  if (
    inventory?.version !== 1 ||
    !Array.isArray(inventory.devices) ||
    ![1, 2].includes(inventory.devices.length)
  )
    throw new Error("Expected a private commissioning inventory");
  if (
    !Array.isArray(run?.devices) ||
    run.devices.length !== inventory.devices.length ||
    typeof run.conditions !== "string" ||
    !run.conditions.trim()
  )
    throw new Error("Missing test conditions or device results");
  const seen = new Set();
  const units = inventory.devices.map(({ role, identity }, index) => {
    const unit = run.devices.find((d) => d.role === role);
    if (
      !unit ||
      !Number.isInteger(identity?.capacity) ||
      identity.capacity < 1 ||
      typeof identity.firmware !== "string" ||
      !/^\d{1,3}\.\d{1,3}$/.test(identity.firmware) ||
      role !== ["left", "right"][index] ||
      typeof identity.serial !== "string" ||
      !/^[0-9A-F]{12}$/.test(identity.serial) ||
      seen.has(identity.serial) ||
      unit.serial !== identity.serial ||
      unit.firmware !== identity.firmware
    )
      throw new Error("Device or firmware mismatch");
    seen.add(identity.serial);
    if (!Array.isArray(unit.stops))
      throw new Error("Missing stop observations");
    const issues = [];
    const timings = {};
    const kinds = ["blackout", "linkLoss", "watchdog"];
    if (unit.stops.some((event) => !kinds.includes(event?.kind)))
      throw new Error("Unknown stop observation");
    for (const kind of kinds) {
      const events = unit.stops.filter((event) => event.kind === kind);
      let worstMs = null;
      for (const event of events) {
        const delay = time(event.darkMs) - time(event.triggerMs);
        if (
          delay < 0 ||
          !Number.isInteger(event.queuedPoints) ||
          event.queuedPoints < 0 ||
          event.queuedPoints > identity.capacity
        )
          throw new Error("Invalid stop observation");
        worstMs = Math.max(worstMs ?? 0, delay);
      }
      if (!events.some((e) => e.queuedPoints > 0))
        issues.push("No buffered " + kind + " measurement");
      timings[kind] = { samples: events.length, worstMs };
    }
    if (unit.reconnectStayedDark !== true)
      issues.push("Dark reconnect unconfirmed");
    if (unit.previewMatched !== true)
      issues.push("Pattern comparison unconfirmed");
    return { role, firmware: unit.firmware, issues, timings };
  });
  const pair = units.length === 2;
  const issues = units.flatMap((u) =>
    u.issues.map((issue) => u.role + " · " + issue),
  );
  if (pair)
    for (const field of [
      "distinctRouting",
      "mirrorMatched",
      "phaseMatched",
      "isolation",
      "groupBlackout",
      "explicitRecovery",
    ]) {
      if (run[field] !== true) issues.push("Unconfirmed " + field);
    }
  return {
    version: 1,
    source: "operator-supplied observations",
    liveQualified: false,
    units,
    issues,
    synchronization: pair ? synchronization(run.markers) : null,
  };
}

if (import.meta.main) {
  try {
    if (process.argv.length !== 4)
      throw new Error("Expected private inventory and observation files");
    const files = await Promise.all(
      process.argv.slice(2).map(async (path) => {
        try {
          return JSON.parse(await readFile(path, "utf8"));
        } catch {
          throw new Error("Unreadable or malformed measurement input");
        }
      }),
    );
    const result = analyze(...files);
    process.stdout.write(JSON.stringify(result, null, 2) + "\n");
    if (result.issues.length) process.exitCode = 1;
  } catch (error) {
    process.stderr.write(error.message + "\n");
    process.exitCode = 1;
  }
}
