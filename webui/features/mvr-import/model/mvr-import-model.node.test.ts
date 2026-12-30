// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import { test } from "node:test";
import * as types from "../../../types";
import {
  formatPatch,
  importBlockedReason,
  importDoneMessage,
  libraryKey,
  missingTypeNames,
  numberingOption,
  rigImportTabCount,
  rigImportTabs,
  withMappingMode,
  withRemoval,
  withTypeMapping,
} from "./mvr-import-model";

/** Builds a library entry with the given modes. */
function libraryFixture(
  model: string,
  modes: string[],
): types.AvailableFixtureInfo {
  return {
    make: "Robe",
    model,
    modes,
    source_format: "gdtf",
    asset_etag: `etag-${model}`,
  } as types.AvailableFixtureInfo;
}

/** Numbering controls turn into the engine's option, clamping bad numbers. */
test("numbering option clamps the number", () => {
  assert.deepEqual(numberingOption("FromFile", 5), { type: "FromFile" });
  assert.deepEqual(numberingOption("Offset", 100.7), {
    type: "Offset",
    data: { by: 100 },
  });
  assert.deepEqual(numberingOption("Sequential", 0), {
    type: "Sequential",
    data: { start: 1 },
  });
  assert.deepEqual(numberingOption("Offset", Number.NaN), {
    type: "Offset",
    data: { by: 0 },
  });
});

/** Patches show one address, or each break when there are several. */
test("patch formatting", () => {
  assert.equal(formatPatch([]), "Unpatched");
  assert.equal(formatPatch([{ dmx_break: 1, universe: 2, address: 1 }]), "2.1");
  assert.equal(
    formatPatch([
      { dmx_break: 1, universe: 1, address: 1 },
      { dmx_break: 2, universe: 1, address: 40 },
    ]),
    "1.1 (break 1), 1.40 (break 2)",
  );
});

/** Choosing a stand-in replaces the previous one with the fixture's first mode; clearing removes it. */
test("type mappings", () => {
  const library = [
    libraryFixture("Esprite", ["Mode 1", "Mode 2"]),
    libraryFixture("Spiider", ["Standard"]),
  ];
  let mappings = withTypeMapping(
    [],
    "Wash.gdtf",
    libraryKey(library[0]),
    library,
  );
  assert.deepEqual(mappings, [
    {
      spec: "Wash.gdtf",
      make: "Robe",
      model: "Esprite",
      revision: "etag-Esprite",
      mode: "Mode 1",
    },
  ]);
  mappings = withMappingMode(mappings, "Wash.gdtf", "Mode 2");
  assert.equal(mappings[0]?.mode, "Mode 2");
  mappings = withTypeMapping(
    mappings,
    "Wash.gdtf",
    libraryKey(library[1]),
    library,
  );
  assert.equal(mappings.length, 1);
  assert.equal(mappings[0]?.model, "Spiider");
  assert.deepEqual(withTypeMapping(mappings, "Wash.gdtf", "", library), []);
});

/**
 * The blocked-import banner names what keeps the import from changing the show, most
 * actionable first, and stays empty while the import would change something.
 */
test("import blocked reason", () => {
  const Status = types.FixtureImportStatus;
  const preview = (
    statuses: types.FixtureImportStatus[],
    newFixtures = 0,
    sceneryChanges = 0,
  ) => ({
    new_fixtures: newFixtures,
    updated_fixtures: 0,
    scenery_changes: sceneryChanges,
    removed: 0,
    groups: [],
    fixtures: statuses.map((status) => ({ status })),
    scenery: [] as { status: types.SceneryImportStatus }[],
    dropped: [] as unknown[],
  });
  assert.equal(importBlockedReason(preview([Status.New], 1)), undefined);
  assert.equal(importBlockedReason(preview([], 0, 2)), undefined);
  assert.match(
    importBlockedReason(
      preview([Status.NeedsFixtureType, Status.NeedsFixtureType]),
    ) ?? "",
    /^2 fixtures have a fixture type Nightfall can't load/,
  );
  assert.match(
    importBlockedReason(preview([Status.AlreadyInShow, Status.Unchanged])) ??
      "",
    /^1 fixture in the show differs from the file/,
  );
  assert.equal(
    importBlockedReason(preview([Status.Unchanged])),
    "Nothing to import: the show already matches this file.",
  );
  assert.match(
    importBlockedReason({ ...preview([Status.Unchanged]), dropped: [{}] }) ??
      "",
    /pick it on the Not in file tab/,
  );
  assert.equal(
    importBlockedReason({
      ...preview([Status.Unchanged]),
      dropped: [{}],
      removed: 1,
    }),
    undefined,
  );
});

/** The import toast names what changed and the file it came from, then what it removed. */
test("import done message", () => {
  const base = {
    file_name: "rig.mvr",
    groups: [],
    scenery_changes: 0,
    removed: 0,
  };
  assert.equal(
    importDoneMessage({ ...base, new_fixtures: 2, updated_fixtures: 1 }),
    "Added 2 fixtures and updated 1 fixture from rig.mvr",
  );
  assert.equal(
    importDoneMessage({
      ...base,
      new_fixtures: 1,
      updated_fixtures: 0,
      scenery_changes: 17,
    }),
    "Added 1 fixture and imported 17 scenery objects from rig.mvr",
  );
  assert.equal(
    importDoneMessage({ ...base, new_fixtures: 0, updated_fixtures: 0 }),
    "Refreshed the groups from rig.mvr",
  );
  assert.equal(
    importDoneMessage({
      ...base,
      new_fixtures: 1,
      updated_fixtures: 0,
      removed: 3,
    }),
    "Added 1 fixture from rig.mvr and removed 3 imported objects it no longer has",
  );
  assert.equal(
    importDoneMessage({
      ...base,
      new_fixtures: 0,
      updated_fixtures: 0,
      removed: 1,
    }),
    "Removed 1 imported object that rig.mvr no longer has",
  );
});

/** Picking a row adds its UID once, and unpicking it takes it out. */
test("removal picks", () => {
  assert.deepEqual(withRemoval([], "a", true), ["a"]);
  assert.deepEqual(withRemoval(["a"], "a", true), ["a"]);
  assert.deepEqual(withRemoval(["a", "b"], "a", false), ["b"]);
});

/** Groups, scenery and Not in file tabs appear only when the preview has rows for them, and counts follow the rows. */
test("review tabs follow the preview", () => {
  const preview = {
    fixture_types: [{}, {}],
    groups: [],
    scenery: [{}],
    fixtures: [{}, {}, {}],
    dropped: [],
  } as unknown as types.RigImportPreview;
  assert.deepEqual(rigImportTabs(preview), ["types", "scenery", "fixtures"]);
  assert.equal(rigImportTabCount(preview, "types"), 2);
  assert.equal(rigImportTabCount(preview, "scenery"), 1);
  assert.equal(rigImportTabCount(preview, "fixtures"), 3);
  assert.deepEqual(rigImportTabs({ ...preview, scenery: [] }), [
    "types",
    "fixtures",
  ]);
  const dropped = {
    ...preview,
    dropped: [{}, {}],
  } as unknown as types.RigImportPreview;
  assert.deepEqual(rigImportTabs(dropped), [
    "types",
    "scenery",
    "fixtures",
    "dropped",
  ]);
  assert.equal(rigImportTabCount(dropped, "dropped"), 2);
});

/** Only missing types with both names are looked up on GDTF Share. */
test("missing type names", () => {
  const type = (
    spec: string,
    status: types.FixtureTypeStatus["type"],
    make?: string,
    model?: string,
  ) => ({ spec, status: { type: status }, make, model });
  const preview = {
    fixture_types: [
      type("Acme@Wash.gdtf", "Missing", "Acme", "Wash"),
      type("Wash.gdtf", "Missing"),
      type("Acme@Spot.gdtf", "FoundInLibrary", "Acme", "Spot"),
      type("Acme@Beam.gdtf", "Mapped", "Robe", "Spiider"),
    ],
  } as unknown as types.RigImportPreview;
  assert.deepEqual(missingTypeNames(preview), [
    {
      spec: "Acme@Wash.gdtf",
      name: { manufacturer: "Acme", fixture: "Wash" },
    },
  ]);
});
