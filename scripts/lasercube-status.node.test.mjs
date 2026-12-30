// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import { createSocket } from "node:dgram";
import { once } from "node:events";
import test from "node:test";
import { decodeStatus, queryStatus } from "./lasercube-status.mjs";

/** Build a synthetic v0 reply with distinct rate and capacity fields. */
function reply() {
  const packet = Buffer.alloc(64);
  packet.set([0x77, 0, 0, 1, 13, 2]);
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
    firmware: "1.13",
    connection: "Ethernet client",
    outputEnabled: false,
    pointsPerSecond: 30000,
    maxPointsPerSecond: 40000,
    bufferPoints: { free: 1536, capacity: 2000 },
  });
  assert.deepEqual(commands, [[0x77]]);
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
