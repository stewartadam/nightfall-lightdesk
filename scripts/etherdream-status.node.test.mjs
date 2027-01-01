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
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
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

/** Enrollment is exclusive, fully masked and private, even with a public report. */
test("record only idle protocol 2 projectors in a new private file", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "nightfall-etherdream-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const path = join(root, "inventory.json");
  const fixtureUid = "1".repeat(32);
  const record = { fixtureUid, path };
  const udp = createSocket("udp4");
  udp.bind(0, host);
  await once(udp, "listening");
  t.after(() => udp.close());
  const packet = announcement();
  packet.fill(0, 16);
  packet[16] = 2;
  packet[17] = 1;
  const server = createServer((socket) => {
    socket.end(Buffer.concat([Buffer.from("a?"), packet.subarray(16)]));
    udp.send(packet, 7654, host);
  });
  server.listen(7765, host);
  await once(server, "listening");
  t.after(() => server.close());
  await assert.rejects(inspect(host, null, record), /idle/);
  packet[17] = 0;
  const report = await inspect(host, null, record);
  assert.ok(!JSON.stringify(report).includes(baseline.serial));
  const saved = JSON.parse(await readFile(path, "utf8"));
  assert.equal(saved.bindings[0].deviceId, baseline.serial);
  assert.equal(saved.bindings[0].fixtureUid, fixtureUid);
  assert.deepEqual(saved.bindings[0].exclusions, [
    { min: [-1, -1], max: [1, 1] },
  ]);
  if (process.platform !== "win32")
    assert.equal((await stat(path)).mode & 0o077, 0);
  await assert.rejects(inspect(host, null, record), /new private/);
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
