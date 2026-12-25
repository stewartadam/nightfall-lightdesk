// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { atom } from "nanostores";
import { getLogger } from "./logger";
import { isTauriRuntime } from "./tauri";

const log = getLogger(import.meta.url);

/** Event the desktop shell emits whenever starting the engine moves on. */
const ENGINE_START_EVENT = "nightfall:engine-start";

/** Why the desktop shell could not start its engine. */
export interface EnginePortProblem {
  port: number;
  /** Whether another program holds the port, rather than this computer refusing it. */
  inUse: boolean;
  /** Whether that program is another Nightfall, which can be asked to quit. */
  byNightfall: boolean;
  /** The showfile that the other Nightfall has open, when it says so. */
  showfile: string | null;
  /** The programs that listen on the port, as far as the system names them. */
  holders: { pid: number; name: string }[];
  /** Why the other Nightfall still runs after the operator's last try to quit it. */
  quitFailure: QuitFailure | null;
  /** The system's reason. */
  details: string;
}

/** Why another Nightfall still runs after the operator tried to quit it. */
export type QuitFailure =
  /** It didn't answer the quit command, or agreed and then never closed. */
  | { reason: "unresponsive" }
  /** It refused the quit command, usually because its draft can't be saved. */
  | { reason: "refused"; details: string }
  /** The system didn't let this app end it. */
  | { reason: "forceFailed"; details: string };

/** How far the desktop shell has come with starting its engine. */
export type EngineStartStatus =
  | { phase: "checking" }
  | { phase: "quittingOther"; forced: boolean }
  | ({ phase: "portUnavailable" } & EnginePortProblem)
  | { phase: "started" };

/** Latest engine start status, or `null` outside the desktop app or before the shell answers. */
export const $engineStart = atom<EngineStartStatus | null>(null);

let following = false;

/** Loads the engine start status from the desktop shell and follows its changes. */
async function followEngineStart(): Promise<void> {
  if (following) return;
  following = true;
  try {
    const [{ invoke }, { listen }] = await Promise.all([
      import("@tauri-apps/api/core"),
      import("@tauri-apps/api/event"),
    ]);
    // Subscribing first means no change is missed; a change that arrives while the snapshot
    // is in flight is newer than the snapshot, so it is kept.
    let changed = false;
    await listen<EngineStartStatus>(ENGINE_START_EVENT, (event) => {
      changed = true;
      $engineStart.set(event.payload);
    });
    const snapshot = await invoke<EngineStartStatus>("engine_start_status");
    if (!changed) $engineStart.set(snapshot);
  } catch (error) {
    // The connection itself still refuses an engine that this app did not start.
    log.warn("Could not read the engine start status; connecting anyway", {
      error,
    });
    $engineStart.set({ phase: "started" });
  }
}

/**
 * Resolves once the desktop shell has started its engine, so the window never talks to another
 * program on the port. Resolves at once outside the desktop app.
 */
export async function whenEngineStarted(): Promise<void> {
  if (!isTauriRuntime()) return;
  void followEngineStart();
  if ($engineStart.get()?.phase === "started") return;
  await new Promise<void>((resolve) => {
    const unlisten = $engineStart.listen((status) => {
      if (status?.phase !== "started") return;
      unlisten();
      resolve();
    });
  });
}

/** Asks the desktop shell to try starting the engine again; the status follows through the store. */
export async function retryEngineStart(): Promise<void> {
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("retry_engine_start");
}

/**
 * Asks the Nightfall that holds the port to save its draft and quit, then starts the engine in its
 * place; the status follows through the store.
 */
export async function quitOtherEngine(): Promise<void> {
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("quit_other_engine");
}

/**
 * Ends the Nightfall that holds the port without letting it save, then starts the engine in its
 * place; the status follows through the store.
 */
export async function forceQuitOtherEngine(): Promise<void> {
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("force_quit_other_engine");
}

/** Quits the desktop app. */
export async function quitDesktopApp(): Promise<void> {
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("perform_menu_action", { actionId: "app.quit" });
}
