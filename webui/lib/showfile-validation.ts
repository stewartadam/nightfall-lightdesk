// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { decodeApiProblem } from "./api";
import { showfileUrl } from "./showfile-api";

/** One asset of a show that is missing or no longer has its saved contents. */
export interface ShowfileAssetProblem {
  /** Name of the file as the show refers to it, such as `timeline-audio/song.mp3`. */
  name: string;
  problem: "missing" | "changed";
}

/** What the backend found when it validated a show that is about to open. */
export interface ShowfileValidation {
  /** Whether the show data of the validated save can be opened. */
  save: "ok" | "damaged" | "newer";
  /** Whether the validated save is the show's newest one. */
  latest: boolean;
  /** When the validated save was made, in milliseconds since the Unix epoch. */
  saved_at_ms?: number | null;
  /** Version that wrote the validated save. */
  nightfall_version?: string | null;
  /** The save before the validated one, which has not been validated. */
  earlier_save?: { revision: string; saved_at_ms: number } | null;
  /** Whether the show has a working draft. */
  has_draft: boolean;
  /** Assets that are missing or changed. */
  asset_problems: ShowfileAssetProblem[];
}

/** What a validation looks at: a show's newest save, one of its saves, or its working draft. */
export interface ShowfileValidationTarget {
  id: string;
  name: string;
  revision?: string;
  draft?: boolean;
}

/** How many bytes of assets a running validation has read. */
export interface ShowfileValidationProgress {
  bytes_done: number;
  bytes_total: number;
}

type ShowfileValidationLine =
  | ({ type: "progress" } & ShowfileValidationProgress)
  | { type: "result"; validation: ShowfileValidation }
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
 * Asks the backend to validate the stored files of a show that is about to open, and reports
 * progress while assets are read. Rejects when the validation could not run, or when `signal`
 * ends the request.
 */
export async function validateShowfile(
  target: ShowfileValidationTarget,
  onProgress: (progress: ShowfileValidationProgress) => void,
  signal?: AbortSignal,
): Promise<ShowfileValidation> {
  const response = await fetch(showfileUrl(target.id, "/validate"), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      revision: target.revision,
      draft: target.draft || undefined,
    }),
    signal,
  });
  if (!response.ok || !response.body) {
    throw new Error(
      (await decodeApiProblem(response))?.detail || `HTTP ${response.status}`,
    );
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
      const line = JSON.parse(text) as ShowfileValidationLine;
      if (line.type === "progress") onProgress(line);
      else if (line.type === "result") return line.validation;
      else throw new Error(line.message);
    }
    if (done) throw new Error("The validation ended without a result.");
  }
}
