// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { OpenShowfileSelection } from "../../../lib/showfile-actions";
import type {
  ShowfileAssetProblem,
  ShowfileValidation,
  ShowfileValidationTarget,
} from "../../../lib/showfile-validation";

/** Most assets a message lists by name before it counts the rest. */
export const MAX_LISTED_ASSET_PROBLEMS = 8;

/** Returns what to validate before a selection opens, or `null` when it has no stored files yet. */
export function validationTargetForSelection(
  selection: OpenShowfileSelection,
): ShowfileValidationTarget | null {
  switch (selection.type) {
    case "new":
      return null;
    case "showfile":
      return { id: selection.id, name: selection.name };
    case "draft":
      return { id: selection.id, name: selection.showfileName, draft: true };
    case "revision":
      return {
        id: selection.id,
        name: selection.showfileName,
        revision: selection.revisionName,
      };
  }
}

/** Returns whether two times fall on the same local calendar day. */
function sameLocalDay(a: Date, b: Date): boolean {
  return a.toDateString() === b.toDateString();
}

/** Formats a time of day the way the operator's locale writes it, such as "3:40 PM". */
function clockTime(time: Date): string {
  return new Intl.DateTimeFormat(undefined, { timeStyle: "short" }).format(
    time,
  );
}

/**
 * Formats when a save was made for a sentence: "today at 3:40 PM", "yesterday at 3:40 PM", or
 * the date and time for older saves.
 */
export function saveTimePhrase(saved_at_ms: number, nowMs: number): string {
  const saved = new Date(saved_at_ms);
  const now = new Date(nowMs);
  if (sameLocalDay(saved, now)) return `today at ${clockTime(saved)}`;
  const yesterday = new Date(nowMs);
  yesterday.setDate(now.getDate() - 1);
  if (sameLocalDay(saved, yesterday)) return `yesterday at ${clockTime(saved)}`;
  const day = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
  return `${day.format(saved)} at ${clockTime(saved)}`;
}

/**
 * Returns the title of the message for a save that cannot be opened.
 */
export function unopenableSaveTitle(
  showName: string,
  validation: ShowfileValidation,
): string {
  if (validation.save === "newer") {
    return `${showName} was saved by a newer version of Nightfall`;
  }
  return `The ${showName} showfile is damaged`;
}

/**
 * Returns the sentence that lists what the operator can do instead of opening the save, or
 * nothing when there is neither an earlier save nor an open show to go back to.
 */
function alternativesSentence(
  showName: string,
  hasEarlierSave: boolean,
  openShowName: string | null,
): string[] {
  const current =
    openShowName === null
      ? null
      : openShowName === showName
        ? `${showName} as you have it open`
        : `the current ${openShowName} show`;
  if (hasEarlierSave && current) {
    return [
      `You can try loading an earlier revision, or return to ${current}.`,
    ];
  }
  if (hasEarlierSave) return ["You can try loading an earlier revision."];
  return current ? [`You can return to ${current}.`] : [];
}

/** Returns the sentence that says when the save before the damaged one was made, if known. */
function precedingSaveSentence(
  saved_at_ms: number | null | undefined,
  nowMs: number,
): string[] {
  return typeof saved_at_ms === "number"
    ? [`The preceding save is from ${saveTimePhrase(saved_at_ms, nowMs)}.`]
    : [];
}

/**
 * Returns the paragraphs that explain a save that cannot be opened: which save it is and what
 * the operator can do instead, then when the save before it was made.
 */
export function unopenableSaveMessage(
  showName: string,
  validation: ShowfileValidation,
  openShowName: string | null,
  nowMs: number,
): string[] {
  const when =
    typeof validation.saved_at_ms === "number"
      ? ` from ${saveTimePhrase(validation.saved_at_ms, nowMs)}`
      : "";
  const sentences =
    validation.save === "newer"
      ? [
          `The ${showName} save${when} needs Nightfall ${validation.nightfall_version ?? "in a newer version"} or newer.`,
          "Update Nightfall to open it.",
        ]
      : [`The ${showName} save${when} is damaged and could not be loaded.`];
  return [
    [
      ...sentences,
      ...alternativesSentence(
        showName,
        Boolean(validation.earlier_save),
        openShowName,
      ),
    ].join(" "),
    ...precedingSaveSentence(validation.earlier_save?.saved_at_ms, nowMs),
  ];
}

/** Describes one asset problem as a list entry, such as "song.mp3 is missing". */
export function assetProblemLabel(problem: ShowfileAssetProblem): string {
  return problem.problem === "missing"
    ? `${problem.name} is missing`
    : `${problem.name} has changed since it was saved`;
}

/** Returns the title of the message for a show whose assets are missing or changed. */
export function assetProblemsTitle(showName: string, count: number): string {
  return count === 1
    ? `A file of ${showName} is missing or damaged`
    : `${count} files of ${showName} are missing or damaged`;
}
