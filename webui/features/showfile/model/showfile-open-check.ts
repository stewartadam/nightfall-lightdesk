// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { OpenShowfileSelection } from "../../../lib/showfile-actions";
import type {
  ShowfileCheck,
  ShowfileCheckTarget,
  ShowfileMediaProblem,
} from "../../../lib/showfile-check";

/** Most media files a message lists by name before it counts the rest. */
export const MAX_LISTED_MEDIA_PROBLEMS = 8;

/** Returns what to check before a selection opens, or `null` when it has no stored files yet. */
export function checkTargetForSelection(
  selection: OpenShowfileSelection,
): ShowfileCheckTarget | null {
  switch (selection.type) {
    case "new":
      return null;
    case "showfile":
      return { name: selection.name };
    case "draft":
      return { name: selection.showfileName, draft: true };
    case "revision":
      return {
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
export function saveTimePhrase(savedAtMs: number, nowMs: number): string {
  const saved = new Date(savedAtMs);
  const now = new Date(nowMs);
  if (sameLocalDay(saved, now)) return `today at ${clockTime(saved)}`;
  const yesterday = new Date(nowMs);
  yesterday.setDate(now.getDate() - 1);
  if (sameLocalDay(saved, yesterday)) return `yesterday at ${clockTime(saved)}`;
  const day = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
  return `${day.format(saved)} at ${clockTime(saved)}`;
}

/**
 * Returns the title of the message for a save that cannot be opened, or for a show whose
 * latest save cannot be read.
 */
export function unopenableSaveTitle(
  showName: string,
  check: ShowfileCheck,
): string {
  if (check.save === "newer") {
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
  savedAtMs: number | null | undefined,
  nowMs: number,
): string[] {
  return typeof savedAtMs === "number"
    ? [`The preceding save is from ${saveTimePhrase(savedAtMs, nowMs)}.`]
    : [];
}

/**
 * Returns the sentences that explain a save that cannot be opened: which save it is, what the
 * operator can do instead, and when the save before it was made.
 */
export function unopenableSaveMessage(
  showName: string,
  check: ShowfileCheck,
  openShowName: string | null,
  nowMs: number,
): string {
  const when =
    typeof check.savedAtMs === "number"
      ? ` from ${saveTimePhrase(check.savedAtMs, nowMs)}`
      : "";
  const sentences =
    check.save === "newer"
      ? [
          `The ${showName} save${when} needs Nightfall ${check.nightfallVersion ?? "in a newer version"} or newer.`,
          "Update Nightfall to open it.",
        ]
      : [`The ${showName} save${when} is damaged and could not be loaded.`];
  return [
    ...sentences,
    ...alternativesSentence(showName, Boolean(check.earlierSave), openShowName),
    ...precedingSaveSentence(check.earlierSave?.savedAtMs, nowMs),
  ].join(" ");
}

/**
 * Returns the sentences for a show whose latest save cannot be read at all, when the save
 * before it was checked instead: what happened, what the operator can do, and when the save
 * that can open was made.
 */
export function unreadableLatestSaveMessage(
  showName: string,
  check: ShowfileCheck,
  openShowName: string | null,
  nowMs: number,
): string {
  return [
    `The latest ${showName} save is damaged and could not be loaded.`,
    ...alternativesSentence(showName, true, openShowName),
    ...precedingSaveSentence(check.savedAtMs, nowMs),
  ].join(" ");
}

/** Describes one media problem as a list entry, such as "song.mp3 is missing". */
export function mediaProblemLabel(problem: ShowfileMediaProblem): string {
  return problem.problem === "missing"
    ? `${problem.name} is missing`
    : `${problem.name} has changed since it was saved`;
}

/** Returns the title of the message for a show whose media is missing or changed. */
export function mediaProblemsTitle(showName: string, count: number): string {
  return count === 1
    ? `A media file of ${showName} is missing or damaged`
    : `${count} media files of ${showName} are missing or damaged`;
}
