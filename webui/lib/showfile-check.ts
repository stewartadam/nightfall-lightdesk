// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { getBackendUrl } from "./api";

/** One media file of a show that is missing or no longer has its saved contents. */
export interface ShowfileMediaProblem {
  /** Name of the file as the show refers to it, such as `timeline-audio/song.mp3`. */
  name: string;
  problem: "missing" | "changed";
}

/** What the backend found when it checked a show that is about to open. */
export interface ShowfileCheck {
  /** Whether the show data of the checked save can be opened. */
  save: "ok" | "damaged" | "newer";
  /** Whether the checked save is the show's newest one. */
  latest: boolean;
  /**
   * Whether the show has a save after the checked one that cannot be read at all, so the
   * checked save is not what the operator saved last.
   */
  unreadableNewerSave?: boolean;
  /** When the checked save was made, in milliseconds since the Unix epoch. */
  savedAtMs?: number | null;
  /** Version that wrote the checked save. */
  nightfallVersion?: string | null;
  /** The save before the checked one, which has not been checked. */
  earlierSave?: { revision: string; savedAtMs: number } | null;
  /** Whether the show has a working draft. */
  hasDraft: boolean;
  /** Media files that are missing or changed. */
  media: ShowfileMediaProblem[];
}

/** What a check looks at: a show's newest save, one of its saves, or its working draft. */
export interface ShowfileCheckTarget {
  name: string;
  revision?: string;
  draft?: boolean;
}

/** How much media a running check has read. */
export interface ShowfileCheckProgress {
  bytesDone: number;
  bytesTotal: number;
}

type ShowfileCheckLine =
  | ({ type: "progress" } & ShowfileCheckProgress)
  | { type: "result"; check: ShowfileCheck }
  | { type: "failed"; message: string };

/**
 * Splits the text received so far into complete lines and the unfinished rest, so a streamed
 * answer can be read one JSON line at a time however it was cut into chunks.
 */
export function splitCompleteLines(buffered: string): {
  lines: string[];
  rest: string;
} {
  const parts = buffered.split("\n");
  const rest = parts.pop() ?? "";
  return { lines: parts.filter((line) => line.trim() !== ""), rest };
}

/**
 * Asks the backend to check the stored files of a show that is about to open, and reports
 * progress while media is read. Rejects when the check could not run.
 */
export async function checkShowfile(
  target: ShowfileCheckTarget,
  onProgress: (progress: ShowfileCheckProgress) => void,
): Promise<ShowfileCheck> {
  const query = new URLSearchParams({ name: target.name });
  if (target.revision) query.set("revision", target.revision);
  if (target.draft) query.set("draft", "true");
  const response = await fetch(
    `${getBackendUrl()}/api/showfiles/check?${query}`,
  );
  if (!response.ok || !response.body) {
    throw new Error((await response.text()) || `HTTP ${response.status}`);
  }
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let buffered = "";
  for (;;) {
    const { done, value } = await reader.read();
    buffered += value ?? "";
    const { lines, rest } = splitCompleteLines(
      done ? `${buffered}\n` : buffered,
    );
    buffered = rest;
    for (const text of lines) {
      const line = JSON.parse(text) as ShowfileCheckLine;
      if (line.type === "progress") onProgress(line);
      else if (line.type === "result") return line.check;
      else throw new Error(line.message);
    }
    if (done) throw new Error("The check ended without a result.");
  }
}
