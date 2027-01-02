// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { atom } from "nanostores";

import { getLogger } from "./logger";

const log = getLogger(import.meta.url);

const ID_KEY = "nightfall.currentShowfileId";

/** Read the durable selection without using the label to resolve an absent ID. */
export function expectedStartupShowfileId(): string | null {
  try {
    return localStorage.getItem(ID_KEY);
  } catch (error) {
    log.warn(
      "Cannot read the last show ID. Startup will show the picker.",
      error,
    );
    return null;
  }
}

/** The active selection is confirmed by the host on every resync. */
export const currentShowfileId = atom<string | null>(null);

const CURRENT_SHOWFILE_STORAGE_KEY = "nightfall.currentShowfileName";

/**
 * Reads the persisted showfile name without subscribing to browser storage.
 */
function storedCurrentShowfileName(): string {
  try {
    return normalizedShowfileName(
      localStorage.getItem(CURRENT_SHOWFILE_STORAGE_KEY),
    );
  } catch (error) {
    log.warn("failed to read current showfile name", error);
    return "default";
  }
}

/** Current showfile name remembered by this frontend origin. */
export const currentShowfileName = atom<string>(storedCurrentShowfileName());
/** Monotonic counter for backend-confirmed current showfile context changes. */
export const currentShowfileRevision = atom<number>(0);
let lastConfirmedShowfileChangeId: string | null = null;

/** Applies confirmed identity once per change, preserving layouts during resync replays. */
export function applyConfirmedShowfileChange(
  name: string | null | undefined,
  changeId: string,
  id: string | null | undefined,
): void {
  const changed = lastConfirmedShowfileChangeId !== changeId;
  lastConfirmedShowfileChangeId = changeId;
  currentShowfileId.set(id ?? null);
  try {
    if (id) localStorage.setItem(ID_KEY, id);
    else localStorage.removeItem(ID_KEY);
  } catch (error) {
    log.warn(
      "Cannot remember the current show ID. Startup may show the picker.",
      error,
    );
  }
  persistCurrentShowfileName(name);
  if (changed) {
    currentShowfileRevision.set(currentShowfileRevision.get() + 1);
  }
}

/**
 * Normalizes the default showfile name for browser-side persistence and matching.
 */
export function normalizedShowfileName(
  name: string | null | undefined,
): string {
  const trimmed = name?.trim() ?? "";
  return trimmed === "" || trimmed === "default" ? "default" : trimmed;
}

/**
 * Stores the showfile name that this browser last asked the backend to load.
 */
export function persistCurrentShowfileName(
  name: string | null | undefined,
): void {
  const showfileName = normalizedShowfileName(name);
  currentShowfileName.set(showfileName);
  try {
    localStorage.setItem(CURRENT_SHOWFILE_STORAGE_KEY, showfileName);
  } catch (error) {
    log.warn("failed to persist current showfile name", error);
  }
}
