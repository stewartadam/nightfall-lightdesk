// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

export interface AvailableShowfile {
  name: string;
  path: string;
  has_saved_snapshot?: boolean;
  hasSavedSnapshot?: boolean;
  modified_ms?: number | null;
  modifiedMs?: number | null;
  validation_status?: "unchecked";
  validationStatus?: "unchecked";
  load_error?: string | null;
  loadError?: string | null;
  draft?: AvailableShowfileDraft | null;
  revisions?: AvailableShowfileRevision[];
}

export interface AvailableShowfileDraft {
  showfile_name?: string;
  showfileName?: string;
  name: string;
  path: string;
  modified_ms?: number | null;
  modifiedMs?: number | null;
  saved_modified_ms?: number | null;
  savedModifiedMs?: number | null;
  validation_status?: "unchecked";
  validationStatus?: "unchecked";
  load_error?: string | null;
  loadError?: string | null;
}

export interface AvailableShowfileRevision {
  name: string;
  path: string;
  modified_ms?: number | null;
  modifiedMs?: number | null;
  validation_status?: "unchecked";
  validationStatus?: "unchecked";
  load_error?: string | null;
  loadError?: string | null;
}

export interface DeletedShowfile {
  /** Trash entry id passed back to restore the show. */
  id: string;
  name: string;
  deletedAtMs: number;
  /** Time after which the backend purges the entry. */
  expiresAtMs: number;
  /**
   * Name the show can be restored under: its own while no other show uses it, otherwise
   * the next free numbered name.
   */
  restoreName: string;
  /** Whether the entry holds a show as it was before its conversion to the current layout. */
  beforeConversion: boolean;
}

/** Names a deleted show the way the Recently deleted list and its messages show it. */
export function deletedShowfileLabel(entry: DeletedShowfile): string {
  return entry.beforeConversion
    ? `${entry.name}, before conversion`
    : entry.name;
}

/** Shows of an earlier version that wait to be converted to the current storage layout. */
export interface PendingShowfileConversion {
  /** Number of shows that will be converted. */
  shows: number;
}

/** Formats a number of bytes for progress text, such as "1.4 GB". */
export function diskSpaceLabel(bytes: number): string {
  const megabytes = Math.max(1, bytes / 1_000_000);
  if (megabytes < 1000) return `${Math.ceil(megabytes)} MB`;
  return `${(Math.ceil(megabytes / 100) / 10).toFixed(1)} GB`;
}

export interface AvailableShowfilesResponse {
  showfiles: AvailableShowfile[];
  trash?: DeletedShowfile[];
  /** Present while shows of an earlier version wait to be converted. */
  conversion?: PendingShowfileConversion;
}

/** Returns the most recently deleted trash entry for a show name, if any. */
export function newestDeletedShowfile(
  trash: readonly DeletedShowfile[],
  name: string,
): DeletedShowfile | undefined {
  return trash
    .filter((entry) => entry.name === name)
    .reduce<DeletedShowfile | undefined>(
      (newest, entry) =>
        !newest || entry.deletedAtMs > newest.deletedAtMs ? entry : newest,
      undefined,
    );
}

/** Describes what deleting a show moves to the trash, for the confirmation prompt. */
export function deleteShowfileMessage(showfile: AvailableShowfile): string {
  const parts: string[] = [];
  if (showfile.draft) parts.push("its unsaved draft");
  const backupCount = showfile.revisions?.length ?? 0;
  if (backupCount > 0) {
    parts.push(`${backupCount} backup${backupCount === 1 ? "" : "s"}`);
  }
  const extras = parts.length > 0 ? `, along with ${parts.join(" and ")},` : "";
  return `"${showfile.name}"${extras} will move to Recently deleted. You can restore it for 7 days.`;
}

type TimestampedShowfileItem =
  AvailableShowfile | AvailableShowfileDraft | AvailableShowfileRevision;

type LoadableShowfileItem = TimestampedShowfileItem;

/** Reads the backend load error while tolerating snake-case response mocks. */
export function showfileLoadError(
  item: LoadableShowfileItem,
): string | null | undefined {
  return item.loadError ?? item.load_error;
}

/** Formats a showfile modified timestamp for operator-facing display. */
export function formatModifiedTime(modifiedMs?: number | null): string {
  if (typeof modifiedMs !== "number") return "Unknown";
  return new Intl.DateTimeFormat(undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(new Date(modifiedMs));
}

/** Reads the backend timestamp while tolerating legacy camelCase mocks. */
export function modifiedTimeMs(
  item: TimestampedShowfileItem,
): number | null | undefined {
  return item.modified_ms ?? item.modifiedMs;
}

/** Returns a finite timestamp from an available showfile item. */
export function numericModifiedTimeMs(
  item: TimestampedShowfileItem,
): number | null {
  const value = modifiedTimeMs(item);
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

/** Returns the newest timestamp represented by a showfile group. */
export function showfileGroupModifiedTimeMs(
  showfile: AvailableShowfile,
): number | null {
  const timestamps = [
    numericModifiedTimeMs(showfile),
    showfile.draft ? numericModifiedTimeMs(showfile.draft) : null,
    ...(showfile.revisions ?? []).map(numericModifiedTimeMs),
  ].filter((value): value is number => value !== null);
  return timestamps.length > 0 ? Math.max(...timestamps) : null;
}

/** Returns the showfile groups tied for the newest known update timestamp. */
export function mostRecentlyUpdatedShowfileNames(
  showfiles: AvailableShowfile[],
): Set<string> {
  const names = new Set<string>();
  let newestTimestamp = Number.NEGATIVE_INFINITY;
  for (const showfile of showfiles) {
    const timestamp = showfileGroupModifiedTimeMs(showfile);
    if (timestamp === null) continue;
    if (timestamp > newestTimestamp) {
      names.clear();
      newestTimestamp = timestamp;
    }
    if (timestamp === newestTimestamp) {
      names.add(showfile.name);
    }
  }
  return names;
}

/** Returns the canonical showfile name that owns a draft entry. */
export function draftShowfileName(
  draft: AvailableShowfileDraft,
  fallback: string,
): string {
  return draft.showfile_name ?? draft.showfileName ?? fallback;
}

/** Returns the saved showfile folder name used as the visible revision label. */
export function savedShowfileRevisionName(showfile: AvailableShowfile): string {
  return showfileRevisionPathLabel(
    showfile.path,
    `${showfile.name}.nightfall-show`,
  );
}

/**
 * Returns the short path shown beside a listed entry. A draft is shown with its show's
 * folder. An earlier save has a folder name without the show name, so it gets the fallback
 * name. Anything else is shown by its folder name.
 */
export function showfileRevisionPathLabel(
  path: string,
  fallback: string,
): string {
  const pathParts = path.split(/[\\/]/).filter(Boolean);
  const folder = pathParts[pathParts.length - 1];
  const parent = pathParts[pathParts.length - 2];
  if (parent === "revisions") return fallback;
  if (folder === "draft" && parent) return `${parent}/draft`;
  return folder || fallback;
}

/** Returns whether a showfile has a saved snapshot row to display. */
export function hasSavedShowfileRevision(showfile: AvailableShowfile): boolean {
  const hasSavedSnapshot =
    showfile.has_saved_snapshot ?? showfile.hasSavedSnapshot;
  if (typeof hasSavedSnapshot === "boolean") return hasSavedSnapshot;
  return modifiedTimeMs(showfile) != null;
}
