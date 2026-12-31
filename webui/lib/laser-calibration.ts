// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { atom } from "nanostores";
import { defaultZone, type LaserZone, zoneError } from "./laser-zones";

/** A simulation binding is local to this workspace and never conveys permission to emit. */
export interface Calibration {
  uid: string;
  revision: number;
  binding: string;
  zone: LaserZone;
  at: string;
}
export const calibrationKey = "nightfall.virtual-laser.calibration.v1";
const limit = 256;
export let calibrationError: string | null = null;

/** Validate the complete revision chain before exposing any restored configuration. */
export function validateHistory(records: Calibration[]) {
  if (!Array.isArray(records) || records.length > limit)
    throw new Error("Invalid calibration archive");
  const current = new Map<string, string>();
  for (const [index, record] of records.entries()) {
    if (
      !record ||
      typeof record.uid !== "string" ||
      !record.uid.trim() ||
      record.revision !== index + 1 ||
      typeof record.at !== "string" ||
      !Number.isFinite(Date.parse(record.at)) ||
      typeof record.binding !== "string" ||
      !record.binding.trim() ||
      record.binding.length > 96
    )
      throw new Error("Invalid calibration revision");
    const error = zoneError(record.zone);
    if (error) throw new Error(error);
    const binding = record.binding.trim().toLowerCase();
    if (
      binding.startsWith("virtual:") &&
      binding !== "virtual:" + record.uid.toLowerCase()
    )
      throw new Error("Reserved virtual binding");
    current.delete(record.uid);
    if ([...current.values()].includes(binding))
      throw new Error("Virtual binding already assigned");
    current.set(record.uid, binding);
  }
  return records;
}

/** Reject corrupted local state as a whole instead of bypassing a missing mask. */
function restore(): Calibration[] {
  if (typeof window === "undefined") return [];
  try {
    const raw = window.localStorage.getItem(calibrationKey);
    return raw === null ? [] : validateHistory(JSON.parse(raw));
  } catch {
    calibrationError =
      "Invalid or inaccessible local calibration archive. Restore local storage and reload.";
    return [];
  }
}

export const calibrationHistory = atom<Calibration[]>(restore());

/** Latest assignment per fixture, with deterministic independent defaults. */
export function calibrationFor(uid: string): Calibration {
  return (
    [...calibrationHistory.get()]
      .reverse()
      .find((record) => record.uid === uid) ?? {
      uid,
      revision: 0,
      binding: "virtual:" + uid,
      zone: defaultZone(),
      at: "",
    }
  );
}

/** Commit one validated snapshot atomically, leaving the previous revision intact on failure. */
export function saveCalibration(uid: string, binding: string, zone: LaserZone) {
  if (calibrationError) throw new Error(calibrationError);
  const history = calibrationHistory.get();
  if (history.length >= limit)
    throw new Error(
      "Calibration archive full. Export or archive the local history before editing.",
    );
  const stored = window.localStorage.getItem(calibrationKey);
  if ((stored ?? "[]") !== JSON.stringify(history))
    throw new Error(
      "Calibration changed in another tab. Reload before editing.",
    );
  const records = validateHistory([
    ...history,
    {
      uid,
      binding: binding.trim(),
      zone: JSON.parse(JSON.stringify(zone)),
      revision: history.length + 1,
      at: new Date().toISOString(),
    },
  ]);
  window.localStorage.setItem(calibrationKey, JSON.stringify(records));
  calibrationHistory.set(records);
}
