// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import type { RouteLists } from "../../../lib/route-utils";
import * as types from "../../../types";
import {
  findInputRouteIdForOutputChannel,
  findOutputRouteIdForChannel,
  type OutputSpaceSelection,
} from "./output-route-follow";

/** Console-space selection used across follow tests. */
const CONSOLE: OutputSpaceSelection = { kind: "console" };
/** Multicast sACN selection used across follow tests. */
const SACN: OutputSpaceSelection = { kind: "transport", key: "Sacn:Multicast" };

/** Builds coarse parameter metadata for output follow tests. */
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

/** Builds a fixture→console route at one console address with a priority. */
function consoleRoute(
  universe: number,
  address: number,
  priority: number,
): types.OutputRoute {
  return {
    source: { type: "Fixture", data: { uids: ["a"] } },
    target: {
      type: "Console",
      data: { universe: singleUniverse(universe), address },
    },
    priority,
    clone: false,
  };
}

/**
 * Verifies route follow skips a lower-priority console route whose address is
 * replaced by a higher-priority console route, and follows the winning row instead.
 */
test("follows the highest-priority console route driving a channel", () => {
  const fixtures = { a: makeRgbFixture("a", 1) };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [consoleRoute(1, 1, 5), consoleRoute(1, 1, 0)],
  };
  assert.equal(
    findOutputRouteIdForChannel(snapshot, fixtures, CONSOLE, 1, 2),
    "output-0",
  );

  const moved: RouteLists = {
    ...snapshot,
    output: [consoleRoute(1, 100, 5), consoleRoute(1, 1, 0)],
  };
  assert.equal(
    findOutputRouteIdForChannel(moved, fixtures, CONSOLE, 1, 2),
    null,
  );
  assert.equal(
    findOutputRouteIdForChannel(moved, fixtures, CONSOLE, 1, 101),
    "output-0",
  );
});

/**
 * Verifies route follow matches the frame composer's precedence: where a console→transport
 * route and a direct fixture→transport route cover the same wire channel, direct output is
 * overlaid last and supplies the value, so follow selects it even when the console route has
 * the higher route priority. Channels only the route writes still follow the route.
 */
test("follows direct fixture output over a higher-priority console route", () => {
  const fixtures = {
    a: makeRgbFixture("a", 1),
    b: makeRgbFixture("b", 2),
  };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      consoleRoute(1, 1, 0),
      {
        source: { type: "Console", data: { universe: singleUniverse(1) } },
        target: {
          type: "Transport",
          data: { target: "sacn", universe: singleUniverse(1), address: 1 },
        },
        priority: 10,
        clone: false,
      },
      {
        source: { type: "Fixture", data: { uids: ["b"] } },
        target: {
          type: "Transport",
          data: { target: "sacn", universe: singleUniverse(1), address: 3 },
        },
        priority: 0,
        clone: false,
      },
    ],
  };

  assert.equal(
    findOutputRouteIdForChannel(snapshot, fixtures, SACN, 1, 3),
    "output-2",
  );
  assert.equal(
    findOutputRouteIdForChannel(snapshot, fixtures, SACN, 1, 1),
    "output-1",
  );
  assert.equal(
    findOutputRouteIdForChannel(snapshot, fixtures, CONSOLE, 1, 3),
    "output-0",
  );
});

/**
 * Verifies route follow only matches the channels a parameter-filtered route writes:
 * a Red-only console route at 1.1 owns address 1, not the Green/Blue addresses after it.
 */
test("follows only the parameters a filtered route writes", () => {
  const fixtures = { a: makeRgbFixture("a", 1) };
  const snapshot: RouteLists = {
    input: [],
    disabled: [],
    output: [
      {
        ...consoleRoute(1, 1, 0),
        source: { type: "Fixture", data: { uids: ["a"], param: "Red" } },
      },
    ],
  };

  assert.equal(
    findOutputRouteIdForChannel(snapshot, fixtures, CONSOLE, 1, 1),
    "output-0",
  );
  assert.equal(
    findOutputRouteIdForChannel(snapshot, fixtures, CONSOLE, 1, 2),
    null,
  );
});

/**
 * Builds a one-universe DMX range for output route follow tests.
 */
function singleUniverse(universe: number): types.DmxRange {
  return { start: universe, end: universe };
}

/**
 * Builds a route snapshot from input routes for follow behavior tests.
 */
function makeSnapshot(input: types.InputRoute[]): RouteLists {
  return {
    input,
    output: [],
    disabled: [],
  };
}

/** Verifies a transport→console input route is followed from a console channel. */
test("finds transport->console route for console output channel", () => {
  const snapshot = makeSnapshot([
    {
      source: {
        type: "Transport",
        data: {
          transport: types.RouteTransport.Sacn,
          universe: singleUniverse(1),
          address: 1,
        },
      },
      target: {
        type: "Console",
        data: {
          universe: singleUniverse(1),
          address: 1,
        },
      },
      priority: 0,
      clone: false,
    },
  ]);

  const id = findInputRouteIdForOutputChannel(snapshot, CONSOLE, 1, 10);
  assert.equal(id, "input-0");
});

/** Verifies a transport→transport input route is followed from its wire channel. */
test("finds transport->transport route for selected transport output channel", () => {
  const snapshot = makeSnapshot([
    {
      source: {
        type: "Transport",
        data: {
          transport: types.RouteTransport.Sacn,
          universe: singleUniverse(1),
          address: 1,
        },
      },
      target: {
        type: "Transport",
        data: {
          target: "sacn",
          universe: singleUniverse(1),
          address: 1,
        },
      },
      priority: 0,
      clone: false,
    },
  ]);

  const id = findInputRouteIdForOutputChannel(snapshot, SACN, 1, 10);
  assert.equal(id, "input-0");
});

/** Verifies transport-targeted input routes are not followed from console space. */
test("does not match transport target when console is selected", () => {
  const snapshot = makeSnapshot([
    {
      source: {
        type: "Transport",
        data: {
          transport: types.RouteTransport.Sacn,
          universe: singleUniverse(1),
          address: 1,
        },
      },
      target: {
        type: "Transport",
        data: {
          target: "sacn",
          universe: singleUniverse(1),
          address: 1,
        },
      },
      priority: 0,
      clone: false,
    },
  ]);

  const id = findInputRouteIdForOutputChannel(snapshot, CONSOLE, 1, 10);
  assert.equal(id, null);
});

/** Verifies follow only matches channels inside the source→target copy window. */
test("respects source/target address copy window", () => {
  const snapshot = makeSnapshot([
    {
      source: {
        type: "Transport",
        data: {
          transport: types.RouteTransport.Sacn,
          universe: singleUniverse(1),
          address: 500,
        },
      },
      target: {
        type: "Transport",
        data: {
          target: "sacn",
          universe: singleUniverse(1),
          address: 1,
        },
      },
      priority: 0,
      clone: false,
    },
  ]);

  assert.equal(
    findInputRouteIdForOutputChannel(snapshot, SACN, 1, 12),
    "input-0",
  );
  assert.equal(findInputRouteIdForOutputChannel(snapshot, SACN, 1, 14), null);
});
