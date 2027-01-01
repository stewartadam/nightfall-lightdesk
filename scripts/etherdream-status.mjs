// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSocket } from "node:dgram";
import { readFile, writeFile } from "node:fs/promises";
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

/** Compare advertised capabilities without putting the identifier in the report. */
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
async function discovery(host) {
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
        if (peer.address === host) resolve(packet);
      });
      socket.bind(7654);
    });
  } finally {
    clearTimeout(timer);
    socket.close();
  }
}

/** Only seed a private, fully masked rehearsal when both observations agree on idle. */
async function recordBinding({ fixtureUid, path }, packet, { tcp, udp }) {
  if (
    !/^[0-9a-f]{32}$/.test(fixtureUid) ||
    /^0+$/.test(fixtureUid) ||
    tcp.issue ||
    udp.issue ||
    udp.capacity < 1000 ||
    udp.maxPointsPerSecond < 30000 ||
    ![tcp.status, udp.status].every(
      ({ protocol, ...fields }) =>
        protocol === 2 && Object.values(fields).every((v) => v === 0),
    )
  )
    throw new Error(
      "Expected a compact fixture UUID and matching idle protocol 2 observations",
    );
  const binding = {
    fixtureUid,
    deviceId: packet.toString("hex", 0, 6).toUpperCase(),
    hardwareRevision: udp.hardwareRevision,
    softwareRevision: udp.softwareRevision,
    capacity: udp.capacity,
    maxPointsPerSecond: udp.maxPointsPerSecond,
    calibrationRevision: 1,
    exclusions: [{ min: [-1, -1], max: [1, 1] }],
  };
  try {
    await writeFile(
      path,
      `${JSON.stringify({ version: 1, bindings: [binding] }, null, 2)}\n`,
      {
        flag: "wx",
        mode: 0o600,
      },
    );
  } catch {
    throw new Error("Could not create a new private Ether Dream inventory");
  }
}

/** Report TCP and UDP independently because an MK2 may support only direct addressing. */
export async function inspect(host, baseline, record) {
  if (
    !isIPv4(host) ||
    host.startsWith("0.") ||
    Number(host.split(".")[0]) >= 224
  )
    throw new Error("Expected one unicast IPv4 address");
  const [packet, tcp] = await Promise.all([discovery(host), greeting(host)]);
  const udp = Buffer.isBuffer(packet)
    ? decodeDiscovery(packet, baseline)
    : packet;
  const report = {
    mode: "Ether Dream status only",
    liveQualified: false,
    tcp,
    udp,
  };
  if (record) await recordBinding(record, packet, report);
  return report;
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
    const recording = path === "--record";
    if (!host || extra.length !== (recording ? 2 : 0))
      throw new Error(
        "Usage: node etherdream-status.mjs <IPv4> [private-inventory | --record <fixture-uid> <new-file>]",
      );
    const report = recording
      ? await inspect(host, null, { fixtureUid: extra[0], path: extra[1] })
      : await inspect(host, path ? await loadBaseline(path) : null);
    process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
    if (report.tcp.issue || report.udp.issue) process.exitCode = 1;
  } catch (error) {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
  }
}
