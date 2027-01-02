// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import {
  type AvailableShowfile,
  deletedShowfileLabel,
  deleteShowfileMessage,
  diskSpaceLabel,
  draftShowfileName,
  hasSavedShowfileRevision,
  modifiedTimeMs,
  mostRecentlyUpdatedShowfileIds,
  newestDeletedShowfile,
  savedShowfileRevisionName,
  showfileGroupModifiedTimeMs,
  showfileLoadError,
  showfileRevisionPathLabel,
} from "./showfile-discovery";

/** Verifies group recency includes saved, draft, and backup timestamps. */
test("showfile group recency uses its newest represented revision", () => {
  const showfile: AvailableShowfile = {
    id: "id-tour",
    name: "tour",
    path: "/shows/tour.nightfall-show",
    modified_ms: 10,
    draft: { name: "tour", path: "/tour/draft", modified_ms: 30 },
    revisions: [
      { name: "backup", path: "/tour/revisions/backup", modified_ms: 20 },
    ],
  };
  assert.equal(showfileGroupModifiedTimeMs(showfile), 30);
});

/** Verifies most-recent badges include every showfile tied at the newest time. */
test("most recent showfile names preserve timestamp ties", () => {
  const showfiles: AvailableShowfile[] = [
    { id: "id-default", name: "default", path: "/default", modified_ms: 10 },
    { id: "id-tour", name: "tour", path: "/tour", modified_ms: 20 },
    { id: "id-backup", name: "backup", path: "/backup", modified_ms: 20 },
  ];
  assert.deepEqual([...mostRecentlyUpdatedShowfileIds(showfiles)].sort(), [
    "id-backup",
    "id-tour",
  ]);
});

/** Verifies backend snake-case and compatibility camel-case fields normalize. */
test("showfile discovery normalizes response field spellings", () => {
  assert.equal(modifiedTimeMs({ name: "a", path: "/a", modified_ms: 12 }), 12);
  assert.equal(
    draftShowfileName(
      { name: "draft", path: "/draft", showfile_name: "tour" },
      "default",
    ),
    "tour",
  );
  assert.equal(
    hasSavedShowfileRevision({
      id: "id-tour",
      name: "tour",
      path: "/tour",
      has_saved_snapshot: false,
      modified_ms: 10,
    }),
    false,
  );
  assert.equal(
    showfileLoadError({ name: "broken", path: "/broken", load_error: "bad" }),
    "bad",
  );
});

/** Verifies drafts are labelled with their show folder and earlier saves by display name. */
test("showfile revision labels compact filesystem paths", () => {
  assert.equal(
    showfileRevisionPathLabel(
      "/data/shows/tour.nightfall-show/draft",
      "fallback",
    ),
    "tour.nightfall-show/draft",
  );
  assert.equal(
    showfileRevisionPathLabel(
      "/data/shows/tour.nightfall-show/revisions/20260520T010203Z-0a1b2c3d",
      "tour-20260520-010203-4.nightfall-show",
    ),
    "tour-20260520-010203-4.nightfall-show",
  );
  assert.equal(
    savedShowfileRevisionName({
      id: "id-tour",
      name: "tour",
      path: "/data/tour.nightfall-show/showfile.json",
    }),
    "showfile.json",
  );
});

/** Verifies a show kept from before its conversion is told apart from a deleted show. */
test("deleted showfile label marks shows from before their conversion", () => {
  const entry = {
    id: "tour-1",
    name: "Tour",
    deleted_at_ms: 10,
    expires_at_ms: 20,
    restore_name: "Tour",
    before_conversion: false,
  };
  assert.equal(deletedShowfileLabel(entry), "Tour");
  assert.equal(
    deletedShowfileLabel({ ...entry, before_conversion: true }),
    "Tour, before conversion",
  );
});

/** Verifies undo targets the latest trash entry for one identity after name reuse. */
test("newest deleted showfile picks the latest entry for one identity", () => {
  const trash = [
    { id: "tour-1", name: "tour", deleted_at_ms: 10, expires_at_ms: 20 },
    { id: "tour-2", name: "tour", deleted_at_ms: 30, expires_at_ms: 40 },
    { id: "other", name: "tour", deleted_at_ms: 50, expires_at_ms: 60 },
  ].map((entry) => ({
    ...entry,
    showfile_id: entry.id === "other" ? "other" : "tour",
    restore_name: entry.name,
    before_conversion: false,
  }));
  assert.equal(newestDeletedShowfile(trash, "tour")?.id, "tour-2");
  assert.equal(newestDeletedShowfile(trash, "missing"), undefined);
});

/** Verifies the delete prompt names the draft and backups that move with the show. */
test("delete showfile message lists what moves to the trash", () => {
  assert.equal(
    deleteShowfileMessage({ id: "id-tour", name: "tour", path: "/tour" }),
    '"tour" will move to Recently deleted. You can restore it for 7 days.',
  );
  assert.equal(
    deleteShowfileMessage({
      id: "id-tour",
      name: "tour",
      path: "/tour",
      draft: { name: "tour", path: "/tour/draft" },
      revisions: [
        { name: "a", path: "/tour/revisions/a" },
        { name: "b", path: "/tour/revisions/b" },
      ],
    }),
    '"tour", along with its unsaved draft and 2 backups, will move to Recently deleted. You can restore it for 7 days.',
  );
});

/** Verifies the conversion prompt rounds its disk space estimate up to a readable unit. */
test("disk space estimates round up to megabytes and tenths of gigabytes", () => {
  assert.equal(diskSpaceLabel(0), "1 MB");
  assert.equal(diskSpaceLabel(1_200_000), "2 MB");
  assert.equal(diskSpaceLabel(999_000_000), "999 MB");
  assert.equal(diskSpaceLabel(1_340_000_000), "1.4 GB");
});
