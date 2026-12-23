// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import * as types from "../types/index";
import { fixtureElementIdsInDmxOrder } from "./dmx";
import {
  buildFixturePatchMapFromRoutes,
  collectConsoleFixtureSpans,
  type RouteLists,
} from "./route-utils";

/**
 * Builds parameter metadata for route utility tests.
 */
function makeParam(attribute: types.Attribute): types.ParameterMetadata {
  return {
    resolution: types.DmxValueResolution.Coarse,
    attribute,
    min: 0,
    max: 255,
    offset: { type: "Absolute", data: { value: 0 } },
    is_inverted: false,
    is_snap: false,
    merge_type: types.MergeStrategy.HTP,
    scaled_by_intensity_masters: true,
  };
}

/** Verifies an element patched by several output routes keeps one entry per route. */
test("buildFixturePatchMapFromRoutes keeps multiple output routes per element", () => {
  const uid = "fixtureuid";

  const fixture: types.Fixture = {
    identifiers: { id: 1, uid, label: "Fixture 1" },
    make: "Test",
    model: "Test",
    mode: "Test",
    elements: [
      {
        label: "Element 1",
        parameters: [makeParam({ type: "Intensity" })],
      },
    ],
  };

  const source: types.OutputSource = { type: "Fixture", data: { uids: [uid] } };

  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      {
        source,
        target: {
          type: "Transport",
          data: {
            target: "sacn",
            universe: { start: 1, end: 1 },
            address: 1,
          },
        },
        priority: 0,
        clone: false,
      },
      {
        source,
        target: {
          type: "Transport",
          data: {
            target: "artnet",
            universe: { start: 1, end: 1 },
            address: 1,
          },
        },
        priority: 0,
        clone: false,
      },
    ],
  };

  const patchMap = buildFixturePatchMapFromRoutes(snapshot, {
    [uid]: fixture,
  });

  assert.ok(patchMap[uid]);
  assert.ok(patchMap[uid]["1"]);
  assert.equal(patchMap[uid]["1"].length, 2);
  assert.deepEqual(patchMap[uid]["1"].map((p) => p.transport?.type).sort(), [
    "ArtNet",
    "Sacn",
  ]);
});

/** Verifies routes to custom network DMX targets resolve to their configured transport. */
test("buildFixturePatchMapFromRoutes resolves custom network dmx targets", () => {
  const uid = "fixtureuid";

  const fixture: types.Fixture = {
    identifiers: { id: 1, uid, label: "Fixture 1" },
    make: "Test",
    model: "Test",
    mode: "Test",
    elements: [
      {
        label: "Element 1",
        parameters: [makeParam({ type: "Intensity" })],
      },
    ],
  };

  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      {
        source: { type: "Fixture", data: { uids: [uid] } },
        target: {
          type: "Transport",
          data: {
            target: "artnode4",
            universe: { start: 4, end: 4 },
            address: 50,
          },
        },
        priority: 0,
        clone: false,
      },
    ],
  };

  const patchMap = buildFixturePatchMapFromRoutes(
    snapshot,
    { [uid]: fixture },
    {
      targets: [
        {
          id: "artnode4",
          protocol: types.NetworkDmxProtocol.ArtNet,
          delivery: {
            type: "Unicast",
            data: { ip: "10.0.0.4" },
          },
        },
      ],
    },
  );

  assert.equal(patchMap[uid]["1"][0].transport?.type, "ArtNet");
  assert.deepEqual(patchMap[uid]["1"][0].transport, {
    type: "ArtNet",
    data: {
      mode: { type: "Unicast", data: { ip: "10.0.0.4" } },
    },
  });
});

/** Builds parameter metadata placed at explicit 1-based footprint offsets. */
function makeExplicitParam(
  attribute: types.Attribute,
  offsets: number[],
): types.ParameterMetadata {
  return {
    ...makeParam(attribute),
    resolution:
      offsets.length === 2
        ? types.DmxValueResolution.Fine
        : types.DmxValueResolution.Coarse,
    dmx_slots: { type: "Explicit", data: { dmx_break: 1, offsets } },
  };
}

/** Verifies explicit profile slots yield per-parameter byte addresses and advance by the full footprint. */
test("buildFixturePatchMapFromRoutes places explicit profile slots", () => {
  const uid = "explicituid";
  const nextUid = "nextuid";
  const fixture: types.Fixture = {
    identifiers: { id: 1, uid, label: "Heads" },
    make: "Test",
    model: "Test",
    mode: "Test",
    elements: [
      {
        label: "Head 1",
        parameters: [
          makeExplicitParam({ type: "Tilt" }, [1, 6]),
          makeExplicitParam({ type: "Intensity" }, [3]),
        ],
      },
      {
        label: "Head 2",
        parameters: [
          makeExplicitParam({ type: "Tilt" }, [2, 7]),
          {
            ...makeParam({ type: "Intensity" }),
            dmx_slots: { type: "Virtual" },
          },
        ],
      },
    ],
  };
  const next: types.Fixture = {
    ...fixture,
    identifiers: { id: 2, uid: nextUid, label: "Next" },
    elements: [{ label: "Main", parameters: [makeParam({ type: "Red" })] }],
  };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      {
        source: { type: "Fixture", data: { uids: [uid, nextUid] } },
        target: {
          type: "Transport",
          data: {
            target: "sacn",
            universe: { start: 1, end: 1 },
            address: 101,
          },
        },
        priority: 0,
        clone: false,
      },
    ],
  };

  const patchMap = buildFixturePatchMapFromRoutes(snapshot, {
    [uid]: fixture,
    [nextUid]: next,
  });

  assert.deepEqual(patchMap[uid]["1"][0].parameterAddresses, [
    [101, 106],
    [103],
  ]);
  assert.equal(patchMap[uid]["1"][0].address, 101);
  assert.deepEqual(patchMap[uid]["2"][0].parameterAddresses, [[102, 107], []]);
  assert.equal(patchMap[uid]["2"][0].address, 102);
  assert.equal(patchMap[nextUid]["1"][0].address, 108);
});

/** Verifies a break-2 route places only that break's parameters from its own address. */
test("buildFixturePatchMapFromRoutes places additional dmx breaks", () => {
  const uid = "breakuid";
  const fixture: types.Fixture = {
    identifiers: { id: 1, uid, label: "Lamp" },
    make: "Test",
    model: "Test",
    mode: "Test",
    elements: [
      {
        label: "Main",
        parameters: [
          makeExplicitParam({ type: "Intensity" }, [1]),
          {
            ...makeExplicitParam({ type: "Red" }, [2]),
            dmx_slots: {
              type: "Explicit",
              data: { dmx_break: 2, offsets: [2] },
            },
          },
        ],
      },
    ],
  };
  const transport = (address: number): types.OutputTarget => ({
    type: "Transport",
    data: { target: "sacn", universe: { start: 1, end: 1 }, address },
  });
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      {
        source: { type: "Fixture", data: { uids: [uid] } },
        target: transport(10),
        priority: 0,
        clone: false,
      },
      {
        source: { type: "FixtureBreak", data: { uids: [uid], dmx_break: 2 } },
        target: transport(200),
        priority: 0,
        clone: false,
      },
    ],
  };

  const patchMap = buildFixturePatchMapFromRoutes(snapshot, {
    [uid]: fixture,
  });

  assert.deepEqual(patchMap[uid]["1"][0].parameterAddresses, [[10], []]);
  assert.deepEqual(patchMap[uid]["1"][1].parameterAddresses, [[], [201]]);
});

/** Builds a one-element RGB fixture occupying three coarse channels. */
function makeRgbFixture(uid: string, id: number): types.Fixture {
  return {
    identifiers: { id, uid, label: `Fixture ${id}` },
    make: "Test",
    model: "RGB",
    mode: "3ch",
    elements: [
      {
        label: "Cell",
        parameters: [
          makeParam({ type: "Red" }),
          makeParam({ type: "Green" }),
          makeParam({ type: "Blue" }),
        ],
      },
    ],
  };
}

/** Builds a fixture→console route for consecutive fixtures at one console address. */
function consoleRoute(
  uids: string[],
  universe: number,
  address: number,
): types.OutputRoute {
  return {
    source: { type: "Fixture", data: { uids } },
    target: {
      type: "Console",
      data: { universe: { start: universe, end: universe }, address },
    },
    priority: 0,
    clone: false,
  };
}

/**
 * Verifies consecutive console-bound fixtures are laid out contiguously in console numbering
 * with a `null` transport.
 */
test("buildFixturePatchMapFromRoutes lays console-bound fixtures out in console space", () => {
  const fixtures = {
    a: makeRgbFixture("a", 1),
    b: makeRgbFixture("b", 2),
  };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [consoleRoute(["a", "b"], 2, 121)],
  };

  const patchMap = buildFixturePatchMapFromRoutes(snapshot, fixtures);

  assert.deepEqual(patchMap.a["1"], [
    {
      universe: 2,
      address: 121,
      parameterAddresses: [[121], [122], [123]],
      transport: null,
    },
  ]);
  assert.deepEqual(patchMap.b["1"], [
    {
      universe: 2,
      address: 124,
      parameterAddresses: [[124], [125], [126]],
      transport: null,
    },
  ]);
});

/**
 * Verifies a console→transport passthrough adds a wire-numbered entry for console-bound
 * fixtures while keeping the console-space entry.
 */
test("buildFixturePatchMapFromRoutes remaps console passthrough to wire numbering", () => {
  const fixtures = { a: makeRgbFixture("a", 1) };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      consoleRoute(["a"], 2, 121),
      {
        source: {
          type: "Console",
          data: { universe: { start: 2, end: 2 } },
        },
        target: {
          type: "Transport",
          data: { target: "sacn", universe: { start: 10, end: 10 } },
        },
        priority: 0,
        clone: false,
      },
    ],
  };

  const patchMap = buildFixturePatchMapFromRoutes(snapshot, fixtures);

  assert.deepEqual(patchMap.a["1"], [
    {
      universe: 2,
      address: 121,
      parameterAddresses: [[121], [122], [123]],
      transport: null,
    },
    {
      universe: 10,
      address: 121,
      parameterAddresses: [[121], [122], [123]],
      transport: { type: "Sacn", data: { mode: { type: "Multicast" } } },
    },
  ]);
});

/** Verifies the highest-priority console route decides a fixture's console address. */
test("buildFixturePatchMapFromRoutes applies the highest-priority console route", () => {
  const fixtures = { a: makeRgbFixture("a", 1) };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      { ...consoleRoute(["a"], 3, 1), priority: 5 },
      consoleRoute(["a"], 2, 1),
    ],
  };

  const patchMap = buildFixturePatchMapFromRoutes(snapshot, fixtures);

  assert.deepEqual(patchMap.a["1"], [
    {
      universe: 3,
      address: 1,
      parameterAddresses: [[1], [2], [3]],
      transport: null,
    },
  ]);
});

/** Builds a two-element fixture whose elements each occupy three coarse RGB channels. */
function makeTwoCellFixture(uid: string, id: number): types.Fixture {
  const cell = makeRgbFixture(uid, id).elements[0];
  return {
    ...makeRgbFixture(uid, id),
    elements: [
      { ...cell, label: "Cell 1" },
      { ...cell, label: "Cell 2" },
    ],
  };
}

/**
 * Verifies element-scoped console routes lay out only the selected element, so the next
 * fixture follows at the filtered footprint instead of overlapping, and passthrough remaps
 * those element addresses onto the wire.
 */
test("buildFixturePatchMapFromRoutes honors element filters on console routes", () => {
  const fixtures = {
    a: makeTwoCellFixture("a", 1),
    b: makeTwoCellFixture("b", 2),
  };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      {
        ...consoleRoute(["a", "b"], 1, 1),
        source: { type: "Fixture", data: { uids: ["a", "b"], element: 2 } },
      },
      {
        source: {
          type: "Console",
          data: { universe: { start: 1, end: 1 } },
        },
        target: {
          type: "Transport",
          data: { target: "sacn", universe: { start: 7, end: 7 } },
        },
        priority: 0,
        clone: false,
      },
    ],
  };

  const patchMap = buildFixturePatchMapFromRoutes(snapshot, fixtures);
  const sacn: types.OutputTransport = {
    type: "Sacn",
    data: { mode: { type: "Multicast" } },
  };

  assert.equal(patchMap.a["1"], undefined);
  const channelsA = [[1], [2], [3]];
  const channelsB = [[4], [5], [6]];
  assert.deepEqual(patchMap.a["2"], [
    {
      universe: 1,
      address: 1,
      parameterAddresses: channelsA,
      transport: null,
    },
    {
      universe: 7,
      address: 1,
      parameterAddresses: channelsA,
      transport: sacn,
    },
  ]);
  assert.deepEqual(patchMap.b["2"], [
    {
      universe: 1,
      address: 4,
      parameterAddresses: channelsB,
      transport: null,
    },
    {
      universe: 7,
      address: 4,
      parameterAddresses: channelsB,
      transport: sacn,
    },
  ]);
});

/**
 * Verifies a parameter-filtered console route patches only the selected parameter: an
 * RGB element bound for Red at console 1.1 claims address 1 alone, so the next fixture
 * starts at 2 and addresses 2/3 are not labelled Green/Blue of the first fixture. The
 * passthrough window carries exactly those channels onto the wire.
 */
test("buildFixturePatchMapFromRoutes patches only the filtered parameter", () => {
  const fixtures = {
    a: makeRgbFixture("a", 1),
    b: makeRgbFixture("b", 2),
  };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      {
        ...consoleRoute(["a", "b"], 1, 1),
        source: { type: "Fixture", data: { uids: ["a", "b"], param: "green" } },
      },
      {
        source: { type: "Console", data: { universe: { start: 1, end: 1 } } },
        target: {
          type: "Transport",
          data: { target: "sacn", universe: { start: 4, end: 4 }, address: 11 },
        },
        priority: 0,
        clone: false,
      },
    ],
  };

  const patchMap = buildFixturePatchMapFromRoutes(snapshot, fixtures);
  const sacn: types.OutputTransport = {
    type: "Sacn",
    data: { mode: { type: "Multicast" } },
  };
  const green = (address: number) => [[], [address], []];

  assert.deepEqual(patchMap.a["1"], [
    {
      universe: 1,
      address: 1,
      transport: null,
      parameterAddresses: green(1),
    },
    {
      universe: 4,
      address: 11,
      transport: sacn,
      parameterAddresses: green(11),
    },
  ]);
  assert.deepEqual(patchMap.b["1"], [
    {
      universe: 1,
      address: 2,
      transport: null,
      parameterAddresses: green(2),
    },
    {
      universe: 4,
      address: 12,
      transport: sacn,
      parameterAddresses: green(12),
    },
  ]);
});

/**
 * Verifies a higher-priority parameter-filtered console route moves only that parameter,
 * leaving the element's other parameters at the lower-priority route's addresses, as the
 * engine's per-parameter console layout does.
 */
test("buildFixturePatchMapFromRoutes replaces console addresses per parameter", () => {
  const fixtures = { a: makeRgbFixture("a", 1) };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      consoleRoute(["a"], 1, 1),
      {
        ...consoleRoute(["a"], 2, 50),
        source: { type: "Fixture", data: { uids: ["a"], param: "Red" } },
        priority: 5,
      },
    ],
  };

  const patchMap = buildFixturePatchMapFromRoutes(snapshot, fixtures);

  assert.deepEqual(patchMap.a["1"], [
    {
      universe: 1,
      address: 2,
      transport: null,
      parameterAddresses: [[], [2], [3]],
    },
    {
      universe: 2,
      address: 50,
      transport: null,
      parameterAddresses: [[50], [], []],
    },
  ]);
});

/** Builds a two-head fixture whose GDTF-style offsets interleave heads and split fine bytes. */
function makeInterleavedFixture(uid: string): types.Fixture {
  const explicit = (
    attribute: types.Attribute,
    offsets: number[],
  ): types.ParameterMetadata => ({
    ...makeParam(attribute),
    resolution:
      offsets.length === 2
        ? types.DmxValueResolution.Fine
        : types.DmxValueResolution.Coarse,
    dmx_slots: { type: "Explicit", data: { dmx_break: 1, offsets } },
  });
  return {
    identifiers: { id: 1, uid, label: "Interleaved" },
    make: "Test",
    model: "Interleaved",
    mode: "8ch",
    elements: [
      {
        label: "Head 1",
        parameters: [
          explicit({ type: "Tilt" }, [1, 5]),
          explicit({ type: "Intensity" }, [3]),
        ],
      },
      {
        label: "Head 2",
        parameters: [
          explicit({ type: "Tilt" }, [2, 6]),
          explicit({ type: "Intensity" }, [8]),
        ],
      },
    ],
  };
}

/**
 * Verifies console routes place explicit footprint slots (interleaved heads, split fine
 * bytes, a gap at slot 7) at the same console channels the engine writes, advance the next
 * fixture by the full slot footprint, and that passthrough remaps every byte onto the wire.
 */
test("buildFixturePatchMapFromRoutes places explicit slots in console space", () => {
  const fixtures = {
    a: makeInterleavedFixture("a"),
    b: makeRgbFixture("b", 2),
  };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      consoleRoute(["a", "b"], 1, 1),
      {
        source: { type: "Console", data: { universe: { start: 1, end: 1 } } },
        target: {
          type: "Transport",
          data: {
            target: "sacn",
            universe: { start: 9, end: 9 },
            address: 101,
          },
        },
        priority: 0,
        clone: false,
      },
    ],
  };

  const patchMap = buildFixturePatchMapFromRoutes(snapshot, fixtures);
  const sacn: types.OutputTransport = {
    type: "Sacn",
    data: { mode: { type: "Multicast" } },
  };

  assert.deepEqual(patchMap.a["1"], [
    {
      universe: 1,
      address: 1,
      transport: null,
      parameterAddresses: [[1, 5], [3]],
    },
    {
      universe: 9,
      address: 101,
      transport: sacn,
      parameterAddresses: [[101, 105], [103]],
    },
  ]);
  assert.deepEqual(patchMap.a["2"], [
    {
      universe: 1,
      address: 2,
      transport: null,
      parameterAddresses: [[2, 6], [8]],
    },
    {
      universe: 9,
      address: 102,
      transport: sacn,
      parameterAddresses: [[102, 106], [108]],
    },
  ]);
  assert.equal(patchMap.b["1"][0].address, 9);
  assert.equal(patchMap.b["1"][1].address, 109);
});

/**
 * Verifies an element-filtered console route on an explicit-slot fixture rebases the
 * selected element's slots onto the route address, keeping its internal gaps, as the
 * engine's rebased `WireLayout` does.
 */
test("buildFixturePatchMapFromRoutes rebases explicit slots for element filters", () => {
  const fixtures = { a: makeInterleavedFixture("a") };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      {
        ...consoleRoute(["a"], 1, 1),
        source: { type: "Fixture", data: { uids: ["a"], element: 2 } },
      },
    ],
  };

  const patchMap = buildFixturePatchMapFromRoutes(snapshot, fixtures);

  assert.equal(patchMap.a["1"], undefined);
  assert.deepEqual(patchMap.a["2"], [
    {
      universe: 1,
      address: 1,
      transport: null,
      parameterAddresses: [[1, 5], [7]],
    },
  ]);
});

/** Loads the wiring-order golden file shared with the engine's `FixtureLayout` tests. */
function goldenDmxElementOrder(): Record<string, number[]> {
  const root = process.env.NIGHTFALL_REPO_ROOT;
  assert.ok(root, "NIGHTFALL_REPO_ROOT is required");
  return JSON.parse(
    readFileSync(
      join(
        root,
        "crates/fixtures/tests/data/fixture_layout_dmx_element_order.json",
      ),
      "utf8",
    ),
  );
}

/**
 * Pins the wiring tables of layouts that saved fixtures still name to the golden file the
 * engine's `FixtureLayout::dmx_element_order` test also checks; layouts absent from it keep
 * declaration order.
 */
test("fixtureElementIdsInDmxOrder keeps saved layouts' wiring tables", () => {
  const golden = goldenDmxElementOrder();
  for (const layout of Object.values(types.FixtureLayout)) {
    const expected = golden[layout];
    const count = expected ? Math.max(...expected) : 4;
    const fixture = makeSegmentedFixture("f", count);
    fixture.layout = layout;
    assert.deepEqual(
      fixtureElementIdsInDmxOrder(fixture),
      expected ?? [1, 2, 3, 4],
      `wiring order for ${layout}`,
    );
  }
});

/** Wiring order of the built-in RGB strobe bar: right half of the top row, bottom row, whites. */
const STROBE_BAR_WIRING = [
  ...Array.from({ length: 24 }, (_, index) => 48 - index),
  ...Array.from({ length: 24 }, (_, index) => 49 + index),
  ...Array.from({ length: 24 }, (_, index) => 24 - index),
];

/**
 * Builds a fixture with one intensity parameter per element. With `wiring`, element
 * `wiring[n]` sits at footprint slot `n + 1`; without it every parameter packs sequentially.
 */
function makeSegmentedFixture(
  uid: string,
  count: number,
  wiring?: number[],
): types.Fixture {
  const slotOf = new Map(wiring?.map((element, index) => [element, index + 1]));
  return {
    identifiers: { id: 1, uid, label: "Segmented" },
    make: "Test",
    model: "Segmented",
    mode: `${count}ch`,
    elements: Array.from({ length: count }, (_, index) => {
      const slot = slotOf.get(index + 1);
      const parameter = makeParam({ type: "Intensity" });
      if (slot !== undefined) {
        parameter.dmx_slots = {
          type: "Explicit",
          data: { dmx_break: 1, offsets: [slot] },
        };
      }
      return { label: `Segment ${index + 1}`, parameters: [parameter] };
    }),
  };
}

/**
 * Verifies elements follow their profile offsets when every element has an explicit slot, and
 * declaration order when the footprint is sequential or only partly explicit.
 */
test("fixtureElementIdsInDmxOrder follows the profile's footprint slots", () => {
  assert.deepEqual(
    fixtureElementIdsInDmxOrder(
      makeSegmentedFixture("f", 72, STROBE_BAR_WIRING),
    ),
    STROBE_BAR_WIRING,
  );
  assert.deepEqual(
    fixtureElementIdsInDmxOrder(makeSegmentedFixture("f", 3)),
    [1, 2, 3],
  );
  const partlyExplicit = makeSegmentedFixture("f", 3, [3, 2]);
  assert.deepEqual(fixtureElementIdsInDmxOrder(partlyExplicit), [1, 2, 3]);
});

/**
 * Verifies whole-fixture console and transport patches place the elements of a bar wired out
 * of element order at the addresses of its hardware wiring order rather than its logical
 * element order.
 */
test("buildFixturePatchMapFromRoutes lays wired fixtures out in DMX order", () => {
  const fixtures = {
    a: makeSegmentedFixture("a", 72, STROBE_BAR_WIRING),
  };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      consoleRoute(["a"], 1, 1),
      {
        source: { type: "Fixture", data: { uids: ["a"] } },
        target: {
          type: "Transport",
          data: {
            target: "sacn",
            universe: { start: 3, end: 3 },
            address: 101,
          },
        },
        priority: 0,
        clone: false,
      },
    ],
  };

  const patchMap = buildFixturePatchMapFromRoutes(snapshot, fixtures);

  for (const [position, elementId] of STROBE_BAR_WIRING.entries()) {
    const entries = patchMap.a[String(elementId)];
    assert.deepEqual(
      entries.map((entry) => [entry.universe, entry.address]),
      [
        [3, 101 + position],
        [1, 1 + position],
      ],
      `element ${elementId}`,
    );
  }
});

/**
 * Verifies console fixture spans cover each fixture from its first to its last patched
 * byte, gaps between explicit slots included, and that a parameter patched by several
 * console routes only counts where the highest-priority route puts it.
 */
test("collectConsoleFixtureSpans spans whole footprints at the winning console address", () => {
  const fixtures = {
    a: makeInterleavedFixture("a"),
    b: makeRgbFixture("b", 2),
  };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      consoleRoute(["a", "b"], 1, 11),
      { ...consoleRoute(["b"], 4, 1), priority: 5 },
    ],
  };

  assert.deepEqual(collectConsoleFixtureSpans(snapshot, fixtures), [
    { uid: "a", universe: 1, start: 11, end: 18 },
    { uid: "b", universe: 4, start: 1, end: 3 },
  ]);
});
