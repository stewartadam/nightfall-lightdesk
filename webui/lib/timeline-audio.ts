// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { resolveShowfileResourceUrl } from "./showfile-resources";

const SUPPORTED_TIMELINE_AUDIO_EXTENSIONS = [".mp3", ".wav", ".m4a", ".mp4"];

/** Resolve a timeline audio reference relative to its owning showfile. */
export function resolveTimelineAudioUrl(
  audioPath: string,
  revision?: string | number,
): string {
  return resolveShowfileResourceUrl(audioPath, revision);
}

/** Return whether a browser file uses a supported timeline media extension. */
export function isSupportedTimelineAudioFile(file: File): boolean {
  const lowercaseName = file.name.toLowerCase();
  return SUPPORTED_TIMELINE_AUDIO_EXTENSIONS.some((extension) =>
    lowercaseName.endsWith(extension),
  );
}
