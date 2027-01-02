// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import {
  type ShowfileValidation,
  splitCompleteLines,
} from "../../../lib/showfile-validation";
import {
  assetProblemLabel,
  assetProblemsTitle,
  saveTimePhrase,
  unopenableSaveMessage,
  unopenableSaveTitle,
  validationTargetForSelection,
} from "./showfile-open-validation";

/** A local time on the day the tests treat as today. */
const NOW_MS = new Date(2026, 4, 20, 18, 0).getTime();
const TODAY_MS = new Date(2026, 4, 20, 15, 40).getTime();
const YESTERDAY_MS = new Date(2026, 4, 19, 15, 40).getTime();
const LAST_WEEK_MS = new Date(2026, 4, 12, 15, 40).getTime();

/** Builds a validation result for a damaged newest save with an earlier save. */
function damagedValidation(
  overrides: Partial<ShowfileValidation> = {},
): ShowfileValidation {
  return {
    save: "damaged",
    latest: true,
    saved_at_ms: TODAY_MS,
    nightfall_version: "1.2.0",
    earlier_save: { revision: "earlier", saved_at_ms: TODAY_MS - 60_000 },
    has_draft: false,
    asset_problems: [],
    ...overrides,
  };
}

/** Verifies every kind of selection is validated through the right show, save or draft. */
test("selections map to what is validated before they open", () => {
  assert.equal(
    validationTargetForSelection({
      type: "new",
      name: "Tour",
      include_sample_data: false,
    }),
    null,
  );
  assert.deepEqual(
    validationTargetForSelection({
      id: "id-1",
      type: "showfile",
      name: "Tour",
    }),
    {
      id: "id-1",
      name: "Tour",
    },
  );
  assert.deepEqual(
    validationTargetForSelection({
      id: "id-1",
      type: "draft",
      showfileName: "Tour",
    }),
    { id: "id-1", name: "Tour", draft: true },
  );
  assert.deepEqual(
    validationTargetForSelection({
      id: "id-1",
      type: "revision",
      showfileName: "Tour",
      revisionName: "20260520T224000Z-0a1b2c3d",
    }),
    { id: "id-1", name: "Tour", revision: "20260520T224000Z-0a1b2c3d" },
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
  const validation = damagedValidation();
  assert.equal(
    unopenableSaveTitle("Tour", validation),
    "The Tour showfile is damaged",
  );
  const [first, second, ...rest] = unopenableSaveMessage(
    "Tour",
    validation,
    "Main Stage",
    NOW_MS,
  );
  assert.deepEqual(rest, []);
  assert.match(
    first,
    /^The Tour save from today at [^.]+ is damaged and could not be loaded\. You can try loading an earlier revision, or return to the current Main Stage show\.$/,
  );
  assert.match(second, /^The preceding save is from today at [^.]+\.$/);
  assert.match(
    unopenableSaveMessage("Tour", validation, "Tour", NOW_MS)[0],
    /or return to Tour as you have it open\.$/,
  );
  assert.match(
    unopenableSaveMessage("Tour", validation, null, NOW_MS)[0],
    /You can try loading an earlier revision\.$/,
  );
  const alone = unopenableSaveMessage(
    "Tour",
    damagedValidation({ earlier_save: null }),
    null,
    NOW_MS,
  );
  assert.equal(alone.length, 1);
  assert.doesNotMatch(alone[0], /earlier revision|return to/);
});

/** Verifies a save from a newer version asks for an update instead of calling it damaged. */
test("a save from a newer version asks for an update", () => {
  const validation = damagedValidation({ save: "newer" });
  assert.equal(
    unopenableSaveTitle("Tour", validation),
    "Tour was saved by a newer version of Nightfall",
  );
  const message = unopenableSaveMessage("Tour", validation, null, NOW_MS).join(
    " ",
  );
  assert.match(message, /needs Nightfall 1\.2\.0 or newer\./);
  assert.match(message, /Update Nightfall to open it\./);
  assert.doesNotMatch(message, /damaged/);
});

/** Verifies asset problems are counted in the title and described per file. */
test("asset problems are named per file", () => {
  assert.equal(
    assetProblemsTitle("Tour", 1),
    "A file of Tour is missing or damaged",
  );
  assert.equal(
    assetProblemsTitle("Tour", 3),
    "3 files of Tour are missing or damaged",
  );
  assert.equal(
    assetProblemLabel({ name: "timeline-audio/a.mp3", problem: "missing" }),
    "timeline-audio/a.mp3 is missing",
  );
  assert.equal(
    assetProblemLabel({ name: "timeline-audio/a.mp3", problem: "changed" }),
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
