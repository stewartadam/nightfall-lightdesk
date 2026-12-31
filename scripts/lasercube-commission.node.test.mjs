// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { inspectCubes } from "./lasercube-commission.mjs";

const addresses = ["10.0.0.1", "10.0.0.2"];
const serials = ["010203040506", "0A0B0C0D0E0F"];
/** Use protocol-shaped readings independent of LAN access. */
function reading(serial) {
  return {
    serial,
    model: "Ultra Mk2",
    modelNumber: 10,
    firmware: "2.2",
    pointsPerSecond: 30000,
    maxPointsPerSecond: 40000,
    bufferPoints: { free: 2000, capacity: 2000 },
    outputEnabled: false,
    interlockFlag: true,
    temperatureC: 24,
    temperatureWarning: false,
    overTemperature: false,
    packetErrors: 0,
    connection: "Ethernet server",
  };
}
/** Replace both the network and inter-sample timer in deterministic pair tests. */
function sample(
  ips,
  baseline,
  query = (ip) => reading(serials[ips.indexOf(ip)]),
) {
  return inspectCubes(ips, baseline, query, async () => {});
}

/** A new address must preserve the role identity, never silently swap two units. */
test("commissioning pins each role while keeping private addresses and identifiers out of reports", async () => {
  const { report, inventory } = await sample(addresses);
  assert.equal(report.checksPassed, true);
  assert.equal(report.liveQualified, false);
  assert.equal(report.results[0].samples.length, 3);
  for (const secret of [...serials, ...addresses])
    assert.ok(!JSON.stringify(report).includes(secret));
  const moved = await sample(["10.0.1.3", "10.0.1.4"], inventory);
  assert.ok(moved.report.results.every((r) => r.addressChanged && r.matched));
  const swapped = await sample(addresses, inventory, (ip) =>
    reading(serials[1 - addresses.indexOf(ip)]),
  );
  assert.equal(swapped.inventory, null);
  assert.ok(swapped.report.results.every((r) => !r.matched));
});
/** A failed peer cannot be replaced with a second copy of the working unit. */
test("duplicate, unreachable and unstable devices cannot produce a binding", async () => {
  const duplicate = await sample(addresses, undefined, () =>
    reading(serials[0]),
  );
  assert.ok(
    duplicate.report.results.every((r) =>
      r.issues.includes("duplicate serial"),
    ),
  );
  const missing = await sample(addresses, undefined, (ip) => {
    if (ip === addresses[1]) throw new Error("socket " + ip);
    return reading(serials[0]);
  });
  assert.equal(missing.inventory, null);
  assert.equal(missing.report.results[0].samples.length, 1);
  assert.ok(!JSON.stringify(missing.report).includes(addresses[1]));
  let n = 0;
  const unstable = await sample([addresses[0]], undefined, () =>
    reading(serials[n++ % 2]),
  );
  assert.equal(unstable.inventory, null);
  assert.equal(n, 2);
});
/** Stop sampling on a changed configuration, unsafe telemetry or incompatible transport. */
test("rejects invalid identity, rate, firmware, link, FIFO and fault flags", async () => {
  const ips = addresses.slice(0, 1);
  const { inventory } = await sample(ips);
  for (const patch of [
    { serial: "000000000000" },
    { model: "unknown" },
    { firmware: "2.0" },
    { pointsPerSecond: 0 },
    { maxPointsPerSecond: 20000 },
    { connection: "Wi-Fi server" },
    { outputEnabled: true },
    { outputEnabled: null },
    { packetErrors: 1 },
    { overTemperature: true },
    { temperatureWarning: true },
    { bufferPoints: { free: 12, capacity: 2000 } },
  ]) {
    const result = await sample(ips, inventory, () => ({
      ...reading(serials[0]),
      ...patch,
    }));
    assert.equal(result.inventory, null);
  }
  let calls = 0;
  await assert.rejects(sample(["10.0.0.1", "bad"], undefined, () => calls++));
  await assert.rejects(
    sample([addresses[0], addresses[0]], undefined, () => calls++),
  );
  assert.equal(calls, 0);
});
