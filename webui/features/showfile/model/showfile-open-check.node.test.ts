// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import {
  type ShowfileCheck,
  splitCompleteLines,
} from "../../../lib/showfile-check";
import {
  checkTargetForSelection,
  mediaProblemLabel,
  mediaProblemsTitle,
  saveTimePhrase,
  unopenableSaveMessage,
  unopenableSaveTitle,
  unreadableLatestSaveMessage,
} from "./showfile-open-check";

/** A local time on the day the tests treat as today. */
const NOW_MS = new Date(2026, 4, 20, 18, 0).getTime();
const TODAY_MS = new Date(2026, 4, 20, 15, 40).getTime();
const YESTERDAY_MS = new Date(2026, 4, 19, 15, 40).getTime();
const LAST_WEEK_MS = new Date(2026, 4, 12, 15, 40).getTime();

/** Builds a check result for a damaged newest save with an earlier save. */
function damagedCheck(overrides: Partial<ShowfileCheck> = {}): ShowfileCheck {
  return {
    save: "damaged",
    latest: true,
    savedAtMs: TODAY_MS,
    nightfallVersion: "1.2.0",
    earlierSave: { revision: "earlier", savedAtMs: TODAY_MS - 60_000 },
    hasDraft: false,
    media: [],
    ...overrides,
  };
}

/** Verifies every kind of selection is checked through the right show, save or draft. */
test("selections map to what is checked before they open", () => {
  assert.equal(
    checkTargetForSelection({
      type: "new",
      name: "Tour",
      includeSampleData: false,
    }),
    null,
  );
  assert.deepEqual(
    checkTargetForSelection({ type: "showfile", name: "Tour" }),
    {
      name: "Tour",
    },
  );
  assert.deepEqual(
    checkTargetForSelection({ type: "draft", showfileName: "Tour" }),
    { name: "Tour", draft: true },
  );
  assert.deepEqual(
    checkTargetForSelection({
      type: "revision",
      showfileName: "Tour",
      revisionName: "20260520T224000Z-0a1b2c3d",
    }),
    { name: "Tour", revision: "20260520T224000Z-0a1b2c3d" },
  );
});

/** Verifies save times read as today, yesterday or a date. */
test("save times are worded relative to today", () => {
  assert.match(saveTimePhrase(TODAY_MS, NOW_MS), /^today at \S*3:40/);
  assert.match(saveTimePhrase(YESTERDAY_MS, NOW_MS), /^yesterday at \S*3:40/);
  assert.match(saveTimePhrase(LAST_WEEK_MS, NOW_MS), /12.* at \S*3:40/);
});

/** Verifies the damaged-save message names the damaged save, the choices and the prior save. */
test("a damaged save is explained with what the operator can do", () => {
  const check = damagedCheck();
  assert.equal(
    unopenableSaveTitle("Tour", check),
    "The Tour showfile is damaged",
  );
  const message = unopenableSaveMessage("Tour", check, "Main Stage", NOW_MS);
  assert.match(
    message,
    /^The Tour save from today at \S+( [AP]M)? is damaged and could not be loaded\./,
  );
  assert.match(
    message,
    /You can try loading an earlier revision, or return to the current Main Stage show\./,
  );
  assert.match(message, /The preceding save is from \S+ at [^.]+\.$/);
  assert.match(
    unopenableSaveMessage("Tour", check, "Tour", NOW_MS),
    /or return to Tour as you have it open\./,
  );
  assert.match(
    unopenableSaveMessage("Tour", check, null, NOW_MS),
    /You can try loading an earlier revision\. The preceding save/,
  );
  const alone = unopenableSaveMessage(
    "Tour",
    damagedCheck({ earlierSave: null }),
    null,
    NOW_MS,
  );
  assert.doesNotMatch(alone, /earlier revision|return to|preceding/);
});

/** Verifies an unreadable latest save names the save that opens instead. */
test("an unreadable latest save names the save before it", () => {
  const check = damagedCheck({ save: "ok", unreadableNewerSave: true });
  const message = unreadableLatestSaveMessage(
    "Tour",
    check,
    "Main Stage",
    NOW_MS,
  );
  assert.match(
    message,
    /^The latest Tour save is damaged and could not be loaded\./,
  );
  assert.match(message, /or return to the current Main Stage show\./);
  assert.match(message, /The preceding save is from today at [^.]+\.$/);
});

/** Verifies a save from a newer version asks for an update instead of calling it damaged. */
test("a save from a newer version asks for an update", () => {
  const check = damagedCheck({ save: "newer" });
  assert.equal(
    unopenableSaveTitle("Tour", check),
    "Tour was saved by a newer version of Nightfall",
  );
  const message = unopenableSaveMessage("Tour", check, null, NOW_MS);
  assert.match(message, /needs Nightfall 1\.2\.0 or newer\./);
  assert.match(message, /Update Nightfall to open it\./);
  assert.doesNotMatch(message, /damaged/);
});

/** Verifies media problems are counted in the title and described per file. */
test("media problems are named per file", () => {
  assert.equal(
    mediaProblemsTitle("Tour", 1),
    "A media file of Tour is missing or damaged",
  );
  assert.equal(
    mediaProblemsTitle("Tour", 3),
    "3 media files of Tour are missing or damaged",
  );
  assert.equal(
    mediaProblemLabel({ name: "timeline-audio/a.mp3", problem: "missing" }),
    "timeline-audio/a.mp3 is missing",
  );
  assert.equal(
    mediaProblemLabel({ name: "timeline-audio/a.mp3", problem: "changed" }),
    "timeline-audio/a.mp3 has changed since it was saved",
  );
});

/** Verifies a streamed answer is read line by line whatever the chunk boundaries are. */
test("streamed lines are split and the unfinished rest is kept", () => {
  assert.deepEqual(splitCompleteLines('{"a":1}\n{"b"'), {
    lines: ['{"a":1}'],
    rest: '{"b"',
  });
  assert.deepEqual(splitCompleteLines('{"a":1}\n\n{"b":2}\n'), {
    lines: ['{"a":1}', '{"b":2}'],
    rest: "",
  });
});
