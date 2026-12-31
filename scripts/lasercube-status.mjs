// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSocket } from "node:dgram";
import { isIPv4 } from "node:net";

// LaserCube Network full-info v0, verified against laser-dac 0.14.3
// protocols/lasercube_network/{protocol,command,status,profiles}.rs.
const FULL_INFO = 0x77;
const COMMAND_PORT = 45457;
const CONNECTIONS = [
  "Ethernet server",
  "Wi-Fi server",
  "Ethernet client",
  "Wi-Fi client",
];

/** Decode a full-info response without inferring physical safety from the output flag. */
export function decodeStatus(packet) {
  if (
    packet.length < 64 ||
    packet[0] !== FULL_INFO ||
    packet[1] !== 0 ||
    packet[2] !== 0
  ) {
    throw new Error(
      "Expected a successful LaserCube full-info v0 response of at least 64 bytes",
    );
  }
  const free = packet.readUInt16LE(19);
  const capacity = packet.readUInt16LE(21);
  if (free > capacity) throw new Error("Free buffer exceeds capacity");
  const flags = packet[5];
  const modern = packet[3] > 0 || packet[4] >= 13;
  return {
    model: packet.toString("utf8", 38, 64).split("\0")[0],
    modelNumber: packet[37],
    serial: packet.toString("hex", 26, 32).toUpperCase(),
    firmware: `${packet[3]}.${packet[4]}`,
    connection: CONNECTIONS[packet[25]] ?? `Unknown (${packet[25]})`,
    outputEnabled: Boolean(flags & 1),
    interlockFlag: Boolean(flags & (modern ? 2 : 8)),
    temperatureWarning: Boolean(flags & (modern ? 4 : 16)),
    overTemperature: Boolean(flags & (modern ? 8 : 32)),
    packetErrors: modern ? flags >>> 4 : null,
    temperatureC: packet.readInt8(24),
    pointsPerSecond: packet.readUInt32LE(10),
    maxPointsPerSecond: packet.readUInt32LE(14),
    bufferPoints: { free, capacity },
  };
}

/** Require a single explicit endpoint even when validating a pair before opening either socket. */
export function validateAddress(address) {
  if (
    !isIPv4(address) ||
    address.startsWith("0.") ||
    Number(address.split(".")[0]) >= 224
  ) {
    throw new Error(
      "Usage: node scripts/lasercube-status.mjs <unicast IPv4 address>",
    );
  }
}

/** Ask one IPv4 endpoint for status once. A connected socket filters unrelated senders. */
export async function queryStatus(address) {
  validateAddress(address);
  const socket = createSocket("udp4");
  let timer;
  try {
    const packet = await new Promise((resolve, reject) => {
      timer = setTimeout(
        () => reject(new Error("No LaserCube status reply within 2 seconds")),
        2000,
      );
      socket.once("error", reject);
      socket.once("message", resolve);
      socket.connect(COMMAND_PORT, address, () =>
        socket.send(Buffer.from([FULL_INFO])),
      );
    });
    return decodeStatus(packet);
  } finally {
    clearTimeout(timer);
    socket.close();
  }
}

if (import.meta.main) {
  try {
    const status = await queryStatus(
      process.argv.length === 3 ? process.argv[2] : undefined,
    );
    process.stdout.write(`${JSON.stringify(status, null, 2)}\n`);
  } catch (error) {
    process.stderr.write(`LaserCube status unavailable: ${error.message}\n`);
    process.exitCode = 1;
  }
}
