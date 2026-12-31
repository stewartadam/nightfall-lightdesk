// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import { createSocket } from "node:dgram";
import { once } from "node:events";
import { mkdtemp, readFile, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { commission } from "./lasercube-commission.mjs";
import { decodeStatus, ping, queryStatus } from "./lasercube-status.mjs";

/** Build a synthetic v0 reply with distinct rate and capacity fields. */
function reply() {
  const packet = Buffer.alloc(64);
  packet.set([0x77, 0, 0, 2, 2, 2]);
  packet.writeUInt32LE(30000, 10);
  packet.writeUInt32LE(40000, 14);
  packet.writeUInt16LE(1536, 19);
  packet.writeUInt16LE(2000, 21);
  packet.set([2, 1, 2, 3, 4, 5, 6], 25);
  packet[37] = 7;
  packet.write("Virtual cube", 38);
  return packet;
}

/** Verify the complete outbound command sequence against a loopback-only responder. */
test("status sends only one full-info request", async (t) => {
  const device = createSocket("udp4");
  device.bind(45457, "127.0.0.1");
  await once(device, "listening");
  t.after(() => device.close());
  const commands = [];
  device.on("message", (data, source) => {
    commands.push([...data]);
    device.send(reply(), source.port, source.address);
  });
  assert.deepEqual(await queryStatus("127.0.0.1"), {
    model: "Virtual cube",
    modelNumber: 7,
    serial: "010203040506",
    firmware: "2.2",
    connection: "Ethernet client",
    outputEnabled: false,
    interlockFlag: true,
    temperatureWarning: false,
    overTemperature: false,
    packetErrors: 0,
    temperatureC: 0,
    pointsPerSecond: 30000,
    maxPointsPerSecond: 40000,
    bufferPoints: { free: 1536, capacity: 2000 },
  });
  assert.deepEqual(commands, [[0x77]]);
});

/** Simulate dropped discovery packets and verify that only stateless pings are retried. */
test("MK2 discovery retries without full-info reads", async (t) => {
  const device = createSocket("udp4");
  device.bind(45456, "127.0.0.1");
  await once(device, "listening");
  t.after(() => device.close());
  const commands = [];
  device.on("message", (data, source) => {
    commands.push([...data]);
    if (commands.length >= 3)
      device.send(Buffer.from([0x27, 0]), source.port, source.address);
  });
  assert.deepEqual(await ping("127.0.0.1"), {
    alive: true,
    attempts: ["ETIMEDOUT", "ETIMEDOUT", "alive"],
  });
  assert.deepEqual(commands, [[0x27], [0x27], [0x27]]);
});

/** Never interpret a malformed discovery datagram as proof of availability. */
test("MK2 discovery checks the exact reply", async (t) => {
  const device = createSocket("udp4");
  device.bind(45456, "127.0.0.1");
  await once(device, "listening");
  t.after(() => device.close());
  device.on("message", (_, source) =>
    device.send(Buffer.from([0x27, 1]), source.port, source.address),
  );
  assert.equal((await ping("127.0.0.1")).alive, false);
});

/** Exercise actual UDP enrollment and prove a later run cannot replace the private evidence. */
test("commissioning saves private samples and sends only full-info queries", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "cube-test-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const file = join(directory, "inventory.json");
  const address = "127.0.0.1";
  const device = createSocket("udp4");
  device.bind(45457, address);
  await once(device, "listening");
  t.after(() => device.close());
  const commands = [];
  const packet = reply();
  packet.write("Ultra Mk2\0", 38);
  packet.writeUInt16LE(2000, 19);
  device.on("message", (data, source) => {
    commands.push([...data]);
    device.send(packet, source.port, source.address);
  });
  const report = await commission(["record", file, address]);
  assert.ok(report.checksPassed);
  assert.doesNotMatch(
    JSON.stringify(report),
    /127\.0\.0\.1|010203040506|Ultra/,
  );
  const original = await readFile(file, "utf8");
  const [unit] = JSON.parse(original).devices;
  assert.equal(unit.identity.serial, "010203040506");
  assert.deepEqual(unit.samples, report.results[0].samples);
  if (process.platform !== "win32")
    assert.equal((await stat(file)).mode & 0o777, 0o600);
  assert.ok((await commission(["check", file, address])).checksPassed);
  await assert.rejects(commission(["record", file, address]), /Cannot create/);
  assert.equal(await readFile(file, "utf8"), original);
  assert.deepEqual(commands, Array(9).fill([0x77]));
});

/** Refuse invalid telemetry instead of implying a disarmed device. */
test("rejects malformed or unsuccessful replies", () => {
  assert.throws(() => decodeStatus(reply().subarray(0, 63)));
  for (const [index, value] of [
    [0, 0],
    [1, 1],
    [2, 1],
    [20, 255],
  ]) {
    const packet = reply();
    packet[index] = value;
    assert.throws(() => decodeStatus(packet));
  }
  const enabled = reply();
  enabled[5] = 1;
  assert.equal(decodeStatus(enabled).outputEnabled, true);
});

/** Verify legacy and current firmware flags independently of the emission bit. */
test("status decodes firmware-specific fault information", () => {
  const packet = reply();
  packet.set([2, 1, 0x0e], 3);
  packet.writeInt8(-3, 24);
  const old = decodeStatus(packet);
  assert.equal(old.temperatureC, -3);
  assert.equal(old.packetErrors, null);
  assert.equal(old.outputEnabled, null);
  assert.ok(
    old.interlockFlag &&
      old.temperatureWarning &&
      old.overTemperature &&
      !old.outputEnabled,
  );
  packet.set([2, 2, 0xae], 3);
  const modern = decodeStatus(packet);
  assert.equal(modern.packetErrors, 10);
  assert.ok(
    modern.interlockFlag &&
      modern.temperatureWarning &&
      modern.overTemperature &&
      !modern.outputEnabled,
  );
});

/** Require an explicit destination and avoid discovery broadcasts. */
test("rejects non-unicast destinations and hostnames", async () => {
  for (const address of [
    undefined,
    "localhost",
    "255.255.255.255",
    "224.1.1.1",
    "0.0.0.0",
  ]) {
    await assert.rejects(queryStatus(address), /unicast/);
  }
});
