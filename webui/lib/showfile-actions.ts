// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type * as types from "../types";
import { getBackendUrl } from "./api";
import { requireCommandSuccess } from "./command-result";
import { commandClient } from "./engine-commands";
import {
  persistCurrentShowfileName,
  showfileLoadCommandForName,
} from "./showfile-loading";

export { promptForNewShowfile } from "./new-showfile-name-prompt";

export type OpenShowfileSelection =
  | ({ type: "new" } & types.NewShowfileOptions)
  | { type: "showfile"; name: string; discardDraft?: boolean }
  | { type: "draft"; showfileName: string }
  | { type: "revision"; showfileName: string; revisionName: string };

/** Sends a ShowfileCommand through the websocket showfile action service. */
function sendShowfileCommand(command: types.ShowfileCommand): void {
  commandClient.emit("ShowfileCommand", command);
}

/** Sends a ShowfileCommand and waits for the backend command result. */
async function sendShowfileCommandAndAwait(
  command: types.ShowfileCommand,
): Promise<void> {
  const result = await commandClient.invoke("ShowfileCommand", command);
  requireCommandSuccess(result);
}

/** Change the engine host's library, or restore its default with an empty path. */
export function setShowfileFolderAndAwait(path: string): Promise<void> {
  return sendShowfileCommandAndAwait({ type: "SetShowfileFolder", data: path });
}

/** Return all connected clients to show selection after saving the draft. */
export function closeShowfileAndAwait(): Promise<void> {
  return sendShowfileCommandAndAwait({ type: "CloseShowfile" });
}

/** Builds a plain showfile save command. */
export function saveShowfileCommand(): types.ShowfileCommand {
  return { type: "SaveShowfile" };
}

/** Builds a save command targeting a named showfile folder. */
export function saveNamedShowfileCommand(name: string): types.ShowfileCommand {
  return { type: "SaveNamedShowfile", data: name };
}

/** Returns the command payload for starting a new showfile. */
function newShowfileCommand(
  options?: types.NewShowfileOptions,
): types.ShowfileCommand {
  return options
    ? { type: "NewNamedShowfile", data: options }
    : { type: "NewShowfile" };
}

/** Starts a new showfile through the backend. */
export function newShowfile(options?: types.NewShowfileOptions): void {
  sendShowfileCommand(newShowfileCommand(options));
}

/** Starts a new showfile and resolves after the backend confirms it completed. */
export async function newShowfileAndAwait(
  options?: types.NewShowfileOptions,
): Promise<void> {
  await sendShowfileCommandAndAwait(newShowfileCommand(options));
}

/** Saves the current showfile through the backend. */
export function saveShowfile(): void {
  sendShowfileCommand(saveShowfileCommand());
}

/**
 * Saves the current showfile and resolves once the backend confirms the save, rejecting
 * with its message when the save fails.
 */
export async function saveShowfileAndAwait(): Promise<void> {
  await sendShowfileCommandAndAwait(saveShowfileCommand());
}

/** Imports selected showfile domains through the backend. */
export function importShowfile(options: types.ShowfileImportOptions): void {
  sendShowfileCommand({ type: "ImportShowfile", data: options });
}

/** Sends a showfile load command for the selected showfile name. */
export function loadShowfileName(name: string): void {
  const { command } = showfileLoadCommandForName(name);
  sendShowfileCommand(command);
}

/** Loads a showfile and resolves after the backend confirms the load completed. */
export async function loadShowfileNameAndAwait(name: string): Promise<void> {
  const { command, showfileName } = showfileLoadCommandForName(name);
  await sendShowfileCommandAndAwait(command);
  persistCurrentShowfileName(showfileName);
}

/** Loads a recoverable draft showfile through the backend. */
export function loadDraftShowfile(showfileName: string): void {
  sendShowfileCommand({
    type: "LoadDraftShowfile",
    data: showfileName,
  });
}

/** Loads a recoverable draft and resolves after the backend confirms the load. */
export async function loadDraftShowfileAndAwait(
  showfileName: string,
): Promise<void> {
  await sendShowfileCommandAndAwait({
    type: "LoadDraftShowfile",
    data: showfileName,
  });
  persistCurrentShowfileName(showfileName);
}

/** Discards a recoverable draft showfile through the backend. */
export function discardDraftShowfile(showfileName: string): void {
  sendShowfileCommand({
    type: "DiscardDraftShowfile",
    data: showfileName,
  });
}

/** Discards a recoverable draft and resolves after the backend confirms deletion. */
export async function discardDraftShowfileAndAwait(
  showfileName: string,
): Promise<void> {
  await sendShowfileCommandAndAwait({
    type: "DiscardDraftShowfile",
    data: showfileName,
  });
}

/** Moves a show that is not open, with its draft and backups, into the backend trash. */
export async function deleteShowfileAndAwait(
  showfileName: string,
): Promise<void> {
  await sendShowfileCommandAndAwait({
    type: "DeleteShowfile",
    data: showfileName,
  });
}

/**
 * Sends a showfile request that the backend answers once its file work is done, and rejects
 * with the backend's message when it fails. Work that copies a show's files goes this way
 * instead of through a command, so the engine keeps running while it lasts.
 */
async function postShowfileRequest(
  path: string,
  body?: unknown,
): Promise<Response> {
  const response = await fetch(`${getBackendUrl()}${path}`, {
    method: "POST",
    headers: body === undefined ? {} : { "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!response.ok) {
    throw new Error((await response.text()) || `HTTP ${response.status}`);
  }
  return response;
}

/**
 * Restores a deleted show from its trash entry and resolves once it is listed again. The
 * show comes back under `restoreAs` when given, and under its own name otherwise.
 */
export async function restoreDeletedShowfileAndAwait(
  trashEntryId: string,
  restoreAs?: string,
): Promise<void> {
  const restore: types.DeletedShowfileRestore = {
    entry_id: trashEntryId,
    restore_as: restoreAs,
  };
  await postShowfileRequest("/api/showfiles/trash/restore", restore);
}

/** What a conversion of the shows of an earlier version did. */
export interface ShowfileConversionOutcome {
  /** Number of shows that were converted. */
  converted: number;
  /** Why each show that could not be converted failed. */
  failed: string[];
}

/**
 * Converts the shows an earlier version stored to the current layout and resolves with what
 * was converted and what failed. The originals move to Recently deleted. Rejects when the
 * conversion could not run at all.
 */
export async function convertOldShowfilesAndAwait(): Promise<ShowfileConversionOutcome> {
  const response = await postShowfileRequest("/api/showfiles/convert");
  return (await response.json()) as ShowfileConversionOutcome;
}

/** Asks the backend to quit, which also closes the desktop app. */
export async function quitAppAndAwait(): Promise<void> {
  requireCommandSuccess(
    await commandClient.invoke("EngineCommand", { type: "Quit" }),
  );
}

/** Permanently removes every deleted show held in the backend trash. */
export async function emptyShowfileTrashAndAwait(): Promise<void> {
  await sendShowfileCommandAndAwait({ type: "EmptyShowfileTrash" });
}

/** Load a backup revision into working state without replacing its saved showfile. */
export async function loadShowfileRevisionAndAwait(
  showfileName: string,
  revisionName: string,
): Promise<void> {
  await sendShowfileCommandAndAwait({
    type: "LoadShowfileRevision",
    data: { showfile_name: showfileName, revision_name: revisionName },
  });
  persistCurrentShowfileName(showfileName);
}

/** Open the selected showfile, draft, or backup revision. */
export async function openShowfileSelection(
  selection: OpenShowfileSelection,
): Promise<void> {
  if (selection.type === "new") {
    newShowfile(selection);
    return;
  }

  if (selection.type === "draft") {
    loadDraftShowfile(selection.showfileName);
    return;
  }

  if (selection.type === "revision") {
    await loadShowfileRevisionAndAwait(
      selection.showfileName,
      selection.revisionName,
    );
    return;
  }

  if (selection.discardDraft) {
    discardDraftShowfile(selection.name);
  }
  loadShowfileName(selection.name);
}
