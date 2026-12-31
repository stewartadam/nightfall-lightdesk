// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSocket } from "node:dgram";
import { readFile } from "node:fs/promises";
import { createConnection, isIPv4 } from "node:net";

// Packed little-endian layouts from https://ether-dream.com/protocol.html
/** Preserve raw state and flags so vendor differences remain visible during review. */
function status(packet, offset) {
  return {
    protocol: packet[offset],
    lightEngine: packet[offset + 1],
    playback: packet[offset + 2],
    source: packet[offset + 3],
    lightFlags: packet.readUInt16LE(offset + 4),
    playbackFlags: packet.readUInt16LE(offset + 6),
    sourceFlags: packet.readUInt16LE(offset + 8),
    bufferedPoints: packet.readUInt16LE(offset + 10),
    pointsPerSecond: packet.readUInt32LE(offset + 12),
    pointCount: packet.readUInt32LE(offset + 16),
  };
}

/** Capture the unsolicited ACK for '?' without writing even a ping to the DAC. */
async function greeting(host) {
  const socket = createConnection({ host, port: 7765 });
  const timer = setTimeout(() => socket.destroy(new Error("timeout")), 3000);
  const packet = Buffer.alloc(22);
  let received = 0;
  try {
    for await (const chunk of socket) {
      received += chunk.copy(packet, received);
      if (received === packet.length) {
        if (packet[0] !== 0x61 || packet[1] !== 0x3f)
          return { issue: "unexpected greeting header" };
        return { status: status(packet, 2) };
      }
    }
    return { issue: "short greeting", received };
  } catch (error) {
    return { issue: error.code ?? "greeting timeout", received };
  } finally {
    clearTimeout(timer);
    socket.destroy();
  }
}

/** Compare advertised capabilities locally. No network identifier leaves this function. */
export function decodeDiscovery(packet, baseline) {
  if (packet.length !== 36)
    return { issue: "unexpected discovery length", bytes: packet.length };
  const id = packet.toString("hex", 0, 6).toUpperCase();
  const capacity = packet.readUInt16LE(10);
  const maxPointsPerSecond = packet.readUInt32LE(12);
  const state = status(packet, 16);
  const result = {
    hardwareRevision: packet.readUInt16LE(6),
    softwareRevision: packet.readUInt16LE(8),
    capacity,
    maxPointsPerSecond,
    status: state,
    laserOsComparison: baseline
      ? {
          sameIdentifier: id === baseline.serial,
          sameCapacity: capacity === baseline.capacity,
          sameMaxRate: maxPointsPerSecond === baseline.maxPointsPerSecond,
        }
      : null,
  };
  if (
    !capacity ||
    !maxPointsPerSecond ||
    state.bufferedPoints > capacity ||
    /^(0{12}|F{12})$/.test(id)
  )
    result.issue = "invalid discovery metadata";
  return result;
}

/** Wait for one matching announcement without broadcasting or exposing other devices. */
async function discovery(host, baseline) {
  const socket = createSocket("udp4");
  let timer;
  try {
    return await new Promise((resolve) => {
      timer = setTimeout(
        () => resolve({ issue: "no matching broadcast" }),
        3500,
      );
      socket.once("error", (error) =>
        resolve({ issue: error.code ?? "UDP unavailable" }),
      );
      socket.on("message", (packet, peer) => {
        if (peer.address === host) resolve(decodeDiscovery(packet, baseline));
      });
      socket.bind(7654);
    });
  } finally {
    clearTimeout(timer);
    socket.close();
  }
}

/** Report TCP and UDP independently because an MK2 may support only direct addressing. */
export async function inspect(host, baseline) {
  if (
    !isIPv4(host) ||
    host.startsWith("0.") ||
    Number(host.split(".")[0]) >= 224
  )
    throw new Error("Expected one unicast IPv4 address");
  const [udp, tcp] = await Promise.all([
    discovery(host, baseline),
    greeting(host),
  ]);
  return { mode: "Ether Dream status only", liveQualified: false, tcp, udp };
}

/** Only compare against a single previously enrolled left unit. Never guess pair roles. */
async function loadBaseline(path) {
  try {
    const inventory = JSON.parse(await readFile(path, "utf8"));
    const unit = inventory.devices[0];
    const id = unit.identity;
    if (
      inventory.version === 1 &&
      inventory.devices.length === 1 &&
      unit.role === "left" &&
      typeof id.serial === "string" &&
      /^[A-F0-9]{12}$/.test(id.serial) &&
      Number.isInteger(id.capacity) &&
      Number.isInteger(id.maxPointsPerSecond)
    )
      return id;
  } catch {
    // Keep paths and inventory contents out of the shareable diagnostic.
  }
  throw new Error("Expected a private single-unit LaserOS inventory");
}

if (import.meta.main) {
  try {
    const [host, path, ...extra] = process.argv.slice(2);
    if (!host || extra.length)
      throw new Error(
        "Usage: node etherdream-status.mjs <IPv4> [private-inventory]",
      );
    const report = await inspect(host, path ? await loadBaseline(path) : null);
    process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
    if (report.tcp.issue || report.udp.issue) process.exitCode = 1;
  } catch (error) {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
  }
}
