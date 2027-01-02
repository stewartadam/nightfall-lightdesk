// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  type AvailableShowfile,
  hasSavedShowfileRevision,
  modifiedTimeMs,
} from "../features/showfile/model/showfile-discovery";

export type StartupDraftRecovery = {
  id: string;
  showfileName: string;
  hasSavedSnapshot: boolean;
  hasDraft: boolean;
  modifiedMs?: number | null;
  savedModifiedMs?: number | null;
};

/** Selects the last-used showfile when a saved snapshot or recoverable draft exists. */
export function selectStartupDraftRecovery(
  showfiles: AvailableShowfile[],
  id: string | null,
): StartupDraftRecovery | null {
  if (!id) return null;
  const showfile = showfiles.find((show) => show.id === id && !show.conflict);
  if (!showfile) return null;

  const hasSavedSnapshot = hasSavedShowfileRevision(showfile);
  const hasDraft = showfile.draft != null;
  if (!hasSavedSnapshot && !hasDraft) return null;

  return {
    id,
    showfileName: showfile.name,
    hasSavedSnapshot,
    hasDraft,
    modifiedMs: showfile.draft ? modifiedTimeMs(showfile.draft) : null,
    savedModifiedMs: modifiedTimeMs(showfile),
  };
}
