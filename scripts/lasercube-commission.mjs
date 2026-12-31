// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { readFile, writeFile } from "node:fs/promises";
import { setTimeout as pause } from "node:timers/promises";
import { queryStatus, validateAddress } from "./lasercube-status.mjs";

const roles = ["left", "right"];
const identityFields = [
  "serial",
  "model",
  "modelNumber",
  "firmware",
  "maxPointsPerSecond",
  "pointsPerSecond",
];
const reads = 3;

/** Pin the device, transport limits and firmware independently of its current IP address. */
function identity(status) {
  return {
    ...Object.fromEntries(identityFields.map((k) => [k, status[k]])),
    capacity: status.bufferPoints.capacity,
  };
}

/** Return stable diagnostic labels only. Never echo a device address, serial or socket error. */
function problems(s) {
  const faults = [];
  if (!/^[0-9A-F]{12}$/.test(s.serial) || /^(0{12}|F{12})$/.test(s.serial))
    faults.push("missing serial");
  if (!/\bmk\s*2\b/i.test(s.model)) faults.push("unconfirmed MK2 model");
  if (!s.connection.startsWith("Ethernet ")) faults.push("non-Ethernet link");
  if (s.outputEnabled == null)
    faults.push("firmware cannot confirm output state");
  if (s.outputEnabled) faults.push("output flag enabled");
  if (s.temperatureWarning || s.overTemperature)
    faults.push("temperature fault");
  if (s.packetErrors) faults.push("packet errors reported");
  if (
    !s.bufferPoints.capacity ||
    s.bufferPoints.free !== s.bufferPoints.capacity
  )
    faults.push("FIFO empty state unconfirmed");
  if (
    !s.pointsPerSecond ||
    s.pointsPerSecond > s.maxPointsPerSecond ||
    s.maxPointsPerSecond < 30000
  )
    faults.push("invalid or insufficient rate");
  return faults;
}

/** Compare private evidence by role. Changed IP is informational only with an exact device match. */
function compare(previous, current) {
  if (previous.serial !== current.serial)
    return ["different device at this role"];
  if (previous.firmware !== current.firmware) return ["firmware changed"];
  if (Object.keys(current).some((k) => current[k] !== previous[k]))
    return ["model or scanner limits changed"];
  return [];
}

/** Sample endpoints concurrently but never issue overlapping requests to one unit. */
export async function inspectCubes(
  addresses,
  baseline,
  query = queryStatus,
  delay = pause,
) {
  if (
    addresses.length < 1 ||
    addresses.length > 2 ||
    new Set(addresses).size !== addresses.length
  )
    throw new Error("Supply one or two distinct unicast IPv4 addresses");
  for (const address of addresses) validateAddress(address);
  if (
    baseline !== undefined &&
    (baseline?.version !== 1 ||
      !Array.isArray(baseline.devices) ||
      baseline.devices.length !== addresses.length ||
      baseline.devices.some(
        (d, i) =>
          !d?.identity || d.role !== roles[i] || typeof d.address !== "string",
      ))
  )
    throw new Error("Expected a matching private inventory for these roles");
  const units = addresses.map((address, i) => ({
    address,
    role: roles[i],
    samples: [],
    issues: new Set(),
    identity: null,
  }));
  for (let round = 0; round < reads; round++) {
    await Promise.all(
      units.map(async (unit) => {
        const started = performance.now();
        let status;
        try {
          status = await query(unit.address);
        } catch (error) {
          const issue =
            error?.code === "ECONNREFUSED"
              ? "connection refused"
              : error?.code === "ETIMEDOUT"
                ? "no status reply · check Control Mode → LaserOS and run --ping"
                : "invalid response or unavailable endpoint";
          unit.issues.add(issue);
          unit.samples.push({ at: new Date().toISOString(), issue });
          return;
        }
        const now = identity(status);
        unit.identity ??= now;
        for (const issue of [
          ...problems(status),
          ...compare(unit.identity, now),
        ])
          unit.issues.add(issue);
        const { serial: _serial, model: _model, ...telemetry } = status;
        unit.samples.push({
          ...telemetry,
          at: new Date().toISOString(),
          roundTripMs: Number((performance.now() - started).toFixed(2)),
        });
      }),
    );
    if (units.some((unit) => unit.issues.size)) break;
    if (round + 1 < reads) await delay(250);
  }
  const devices = units.map(({ role, address, identity, samples }) => ({
    role,
    address,
    identity,
    samples,
  }));
  const results = units.map(
    ({ address, role, samples, issues, identity }, i) => {
      const prior = baseline?.devices[i];
      if (identity && prior)
        for (const issue of compare(prior.identity, identity))
          issues.add(issue);
      if (
        identity &&
        devices.some(
          (d) => d.role !== role && d.identity?.serial === identity.serial,
        )
      )
        issues.add("duplicate serial");
      return {
        role,
        matched:
          prior && identity ? prior.identity.serial === identity.serial : null,
        addressChanged: prior ? prior.address !== address : null,
        issues: [...issues],
        samples,
      };
    },
  );
  const ok = results.every(
    (r) => !r.issues.length && r.samples.length === reads,
  );
  return {
    report: {
      version: 1,
      mode: "status only",
      liveQualified: false,
      checksPassed: ok,
      results,
    },
    inventory: ok ? { version: 1, devices } : null,
  };
}

/** Keep raw identifiers private and never replace a previous enrollment on a failed or repeated run. */
export async function commission(args) {
  const [mode, path, ...addresses] = args;
  if (!["record", "check"].includes(mode) || !path || !addresses.length)
    throw new Error(
      "Usage: lasercube-commission.mjs record|check <private-file> <left-ip> [right-ip]",
    );
  let baseline;
  if (mode === "check") {
    try {
      baseline = JSON.parse(await readFile(path, "utf8"));
    } catch {
      throw new Error("Cannot read private inventory");
    }
  }
  const { report, inventory } = await inspectCubes(addresses, baseline);
  if (inventory && mode === "record") {
    try {
      await writeFile(path, JSON.stringify(inventory, null, 2), {
        flag: "wx",
        mode: 0o600,
      });
    } catch {
      throw new Error(
        "Cannot create private inventory. Choose a new writable file.",
      );
    }
  }
  return report;
}

if (import.meta.main) {
  try {
    const report = await commission(process.argv.slice(2));
    process.stdout.write(JSON.stringify(report, null, 2) + "\n");
    if (!report.checksPassed) process.exitCode = 1;
  } catch (error) {
    process.stderr.write(error.message + "\n");
    process.exitCode = 1;
  }
}
