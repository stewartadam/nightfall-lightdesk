// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import { createSocket } from "node:dgram";
import { once } from "node:events";
import { createServer } from "node:net";
import test from "node:test";
import { decodeDiscovery, inspect } from "./etherdream-status.mjs";

const host = "127.0.0.1";
const baseline = {
  serial: "020304050607",
  capacity: 8000,
  maxPointsPerSecond: 35000,
};

/** Use synthetic metadata and distinct nonzero status fields to expose offset mistakes. */
function announcement() {
  const packet = Buffer.alloc(36);
  packet.write(baseline.serial, "hex");
  packet.writeUInt16LE(8000, 10);
  packet.writeUInt32LE(35000, 12);
  packet.writeUInt16LE(41, 26);
  packet.writeUInt32LE(30000, 28);
  packet.writeUInt32LE(123456, 32);
  return packet;
}

/** Confirm fragmented TCP greetings work and the client never transmits application data. */
test("Ether Dream probe reads both channels without sending commands", async (t) => {
  const udp = createSocket("udp4");
  udp.bind(0, host);
  await once(udp, "listening");
  t.after(() => udp.close());
  const packet = announcement();
  let received = 0;
  const server = createServer((socket) => {
    socket.on("data", (chunk) => {
      received += chunk.length;
    });
    socket.write("a");
    setTimeout(
      () =>
        socket.write(Buffer.concat([Buffer.from("?"), packet.subarray(16)])),
      20,
    );
    udp.send(packet, 7654, host);
  });
  server.listen(7765, host);
  await once(server, "listening");
  const report = await inspect(host, baseline);
  await new Promise((resolve) => server.close(resolve));
  assert.equal(received, 0);
  assert.deepEqual(report.udp.status, report.tcp.status);
  assert.equal(report.tcp.status.bufferedPoints, 41);
  assert.equal(report.tcp.status.pointCount, 123456);
  assert.equal(report.tcp.status.pointsPerSecond, 30000);
  assert.deepEqual(report.udp.laserOsComparison, {
    sameIdentifier: true,
    sameCapacity: true,
    sameMaxRate: true,
  });
  assert.equal(report.liveQualified, false);
  assert.ok(!JSON.stringify(report).includes(host));
  assert.ok(!JSON.stringify(report).includes(baseline.serial));
});

/** A short greeting is independent of discovery failure and cannot imply an idle scanner. */
test("partial replies and missing broadcasts stay explicit", async () => {
  const server = createServer((socket) => socket.end("a?"));
  server.listen(7765, host);
  await once(server, "listening");
  try {
    const report = await inspect(host);
    assert.equal(report.udp.issue, "no matching broadcast");
    assert.equal(report.tcp.issue, "short greeting");
    assert.equal(report.tcp.received, 2);
    assert.equal(report.tcp.status, undefined);
  } finally {
    server.close();
  }
});

/** A different network identifier can be reported but cannot be used to bind a projector. */
test("compares mode differences and rejects impossible metadata", async () => {
  const packet = announcement();
  packet[0] = 4;
  assert.equal(
    decodeDiscovery(packet, baseline).laserOsComparison.sameIdentifier,
    false,
  );
  packet.writeUInt16LE(40, 10);
  assert.ok(decodeDiscovery(packet).issue);
  assert.ok(decodeDiscovery(packet.subarray(0, 35)).issue);
  await assert.rejects(inspect("255.255.255.255"), /unicast/);
});
