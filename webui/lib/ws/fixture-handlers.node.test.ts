// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { createStore, reconcile } from "solid-js/store";
import { fixtureGeometries, fixtures } from "../../state/appStores";
import type * as types from "../../types";
import { getFixtureAttributeNames } from "../fixture-attributes";
import { registerFixtureHandlers } from "./fixture-handlers";
import { WsMessageHandlerRegistry } from "./message-registry";
import type { AnyWsMessage } from "./types";

/** Builds a minimal fixture whose elements expose the given attribute types. */
function fixture(uid: string, attributes: string[][]): types.Fixture {
  return {
    identifiers: { uid, id: 1 },
    make: "Make",
    model: "Model",
    mode: "Mode",
    elements: attributes.map((types, index) => ({
      id: index + 1,
      parameters: types.map((type) => ({ attribute: { type } })),
    })),
  } as unknown as types.Fixture;
}

/** Lists fixtures with a type of their own each, plus `shared` pairs of UID and type index. */
function byType(
  fixtures: types.Fixture[],
  shared: [string, number][] = [],
): types.FixturesByType {
  return {
    types: fixtures.map(({ make, model, mode, elements }) => ({
      make,
      model,
      mode,
      elements: structuredClone(elements),
    })),
    patch: [
      ...fixtures.map(({ identifiers }, type) => ({ identifiers, type })),
      ...shared.map(([uid, type]) => ({ identifiers: { uid, id: 2 }, type })),
    ],
  } as unknown as types.FixturesByType;
}

/** Dispatches one FixtureDefinitions snapshot through the production handler. */
function receive(
  registry: WsMessageHandlerRegistry<AnyWsMessage>,
  data: types.FixturesByType,
) {
  registry.dispatch({ type: "FixtureDefinitions", data } as AnyWsMessage);
}

/**
 * Verifies a snapshot keeps the element objects it already held when they are unchanged,
 * replaces only changed ones, and marks every held element so Solid stores do not proxy it.
 */
test("FixtureDefinitions keeps unchanged elements and marks them opaque", () => {
  const registry = new WsMessageHandlerRegistry<AnyWsMessage>();
  registerFixtureHandlers(registry);

  receive(registry, byType([fixture("a", [["Intensity"], ["Red"]])]));
  const [first, second] = fixtures.get().a.elements;
  assert.notEqual(Object.getPrototypeOf(first), Object.prototype);
  assert.notEqual(Object.getPrototypeOf(second), Object.prototype);

  receive(registry, byType([fixture("a", [["Intensity"], ["Green"]])]));
  const [nextFirst, nextSecond] = fixtures.get().a.elements;
  assert.equal(nextFirst, first);
  assert.notEqual(nextSecond, second);
  assert.notEqual(Object.getPrototypeOf(nextSecond), Object.prototype);
});

/** Verifies a fixture's cached attribute names follow its elements when they are replaced. */
test("getFixtureAttributeNames refreshes when a fixture's elements change", () => {
  const target = fixture("b", [["Intensity"], ["Red"]]);
  assert.deepEqual([...getFixtureAttributeNames(target)], ["Intensity", "Red"]);
  assert.equal(
    getFixtureAttributeNames(target),
    getFixtureAttributeNames(target),
  );

  target.elements[1] = fixture("b", [["Blue"]]).elements[0];
  assert.deepEqual(
    [...getFixtureAttributeNames(target)],
    ["Intensity", "Blue"],
  );
});

/**
 * Verifies fixtures of one type share its element objects, while an offset changes only the
 * fixture it belongs to and an unchanged snapshot keeps every object, offset ones included.
 */
test("FixtureDefinitions shares a type's elements and keeps offsets apart", () => {
  const registry = new WsMessageHandlerRegistry<AnyWsMessage>();
  registerFixtureHandlers(registry);
  /** Builds the same list each time, with an offset on fixture "d" only, listed first. */
  const list = () => {
    const data = byType([fixture("c", [["Intensity"], ["Red"]])], [["d", 0]]);
    data.patch[1].offsets = [
      { element: 2, parameter: 1, offset: { type: "Absolute", value: 5 } },
      { element: 9, parameter: 1, offset: { type: "Absolute", value: 5 } },
    ] as unknown as types.PatchedParameterOffset[];
    data.patch.reverse();
    return data;
  };

  receive(registry, list());
  const { c, d } = fixtures.get();
  assert.equal(c.elements[0], d.elements[0]);
  assert.notEqual(c.elements, d.elements);
  assert.equal(c.elements[1].parameters[0].offset, undefined);
  assert.deepEqual(d.elements[1].parameters[0].offset, {
    type: "Absolute",
    value: 5,
  });
  assert.equal(d.elements.length, 2);

  receive(registry, list());
  const next = fixtures.get();
  for (const index of [0, 1]) {
    assert.equal(next.c.elements[index], c.elements[index]);
    assert.equal(next.d.elements[index], d.elements[index]);
  }
});

/**
 * Verifies fixtures of one type share a geometry object that a Solid store never merges into,
 * so giving one fixture another geometry leaves the other fixture's alone.
 */
test("FixtureGeometries shares geometry without tying fixtures together", () => {
  const registry = new WsMessageHandlerRegistry<AnyWsMessage>();
  registerFixtureHandlers(registry);
  /** Builds a geometry told apart by its root node index. */
  const geometry = (root: number) => ({ nodes: [], roots: [root] });
  /** Dispatches one geometry snapshot through the production handler. */
  const send = (data: types.SharedFixtureGeometries) =>
    registry.dispatch({ type: "FixtureGeometries", data } as AnyWsMessage);

  send({ geometries: [geometry(1)], fixtures: { a: 0, b: 0 } });
  const first = fixtureGeometries.get();
  assert.equal(first.a, first.b);
  const [store, setStore] = createStore({ value: first });

  send({ geometries: [geometry(2), geometry(1)], fixtures: { a: 0, b: 1 } });
  const second = fixtureGeometries.get();
  assert.equal(second.b, first.b);
  setStore("value", reconcile(second));
  assert.deepEqual([...store.value.a.roots], [2]);
  assert.deepEqual([...store.value.b.roots], [1]);
});
