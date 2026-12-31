// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSocket } from "node:dgram";
import { isIPv4 } from "node:net";

// Wicked Lasers UDP DAC Streaming Protocol v1.0 §§3–4 (Ultra MK2 in LaserOS mode).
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
    packet.length !== 64 ||
    packet[0] !== FULL_INFO ||
    packet[1] !== 0 ||
    packet[2] !== 0
  ) {
    throw new Error(
      "Expected a successful LaserCube full-info v0 response of exactly 64 bytes",
    );
  }
  const free = packet.readUInt16LE(19);
  const capacity = packet.readUInt16LE(21);
  if (free > capacity) throw new Error("Free buffer exceeds capacity");
  const flags = packet[5];
  const reportsOutput = packet[3] > 2 || (packet[3] === 2 && packet[4] >= 2);
  return {
    model: packet.toString("utf8", 38, 64).split("\0")[0],
    modelNumber: packet[37],
    serial: packet.toString("hex", 26, 32).toUpperCase(),
    firmware: `${packet[3]}.${packet[4]}`,
    connection: CONNECTIONS[packet[25]] ?? `Unknown (${packet[25]})`,
    outputEnabled: reportsOutput ? Boolean(flags & 1) : null,
    interlockFlag: Boolean(flags & 2),
    temperatureWarning: Boolean(flags & 4),
    overTemperature: Boolean(flags & 8),
    packetErrors: reportsOutput ? flags >>> 4 : null,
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

/** Send one read-only request with a bounded wait and filter replies by IP and port. */
async function request(address, port, opcode, timeoutMs) {
  const socket = createSocket("udp4");
  let timer;
  try {
    return await new Promise((resolve, reject) => {
      timer = setTimeout(
        () =>
          reject(
            Object.assign(new Error("No LaserCube reply"), {
              code: "ETIMEDOUT",
            }),
          ),
        timeoutMs,
      );
      socket.once("error", reject);
      socket.once("message", resolve);
      socket.connect(port, address, () =>
        socket.send(Buffer.from([opcode]), (error) => {
          if (error) reject(error);
        }),
      );
    });
  } finally {
    clearTimeout(timer);
    socket.close();
  }
}

/** A full-info read consumes the firmware's packet-error count. Never retry it silently. */
export async function queryStatus(address) {
  validateAddress(address);
  return decodeStatus(await request(address, COMMAND_PORT, FULL_INFO, 2000));
}

/** Test the MK2 LaserOS discovery channel without querying identity or clearing counters. */
export async function ping(address) {
  validateAddress(address);
  const attempts = [];
  for (let i = 0; i < 4; i++) {
    try {
      const packet = await request(address, 45456, 0x27, 150);
      const alive = packet.equals(Buffer.from([0x27, 0]));
      attempts.push(alive ? "alive" : "unexpected reply");
      return { alive, attempts };
    } catch (error) {
      attempts.push(error.code ?? "socket error");
      if (error.code !== "ETIMEDOUT") break;
    }
  }
  return { alive: false, attempts };
}

if (import.meta.main) {
  try {
    const args = process.argv.slice(2);
    const diagnostic = args[0] === "--ping";
    const status = diagnostic
      ? await ping(args.length === 2 ? args[1] : undefined)
      : await queryStatus(args.length === 1 ? args[0] : undefined);
    process.stdout.write(`${JSON.stringify(status, null, 2)}\n`);
    if (diagnostic && !status.alive) process.exitCode = 1;
  } catch (error) {
    process.stderr.write(`LaserCube status unavailable: ${error.message}\n`);
    process.exitCode = 1;
  }
}
