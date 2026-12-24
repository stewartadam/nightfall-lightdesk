// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Turns the backend's fixture list and geometries, which carry each fixture
 * type once, into the per-fixture maps the stores hold.
 *
 * Fixtures of one type share the type's element and geometry objects, so a
 * large rig costs the memory of its types. Shared objects are marked opaque:
 * Solid's `reconcile` merges plain objects in place, so changing one fixture
 * would otherwise change every fixture that shares the object.
 */

import type * as types from "../types";
import { jsonValuesEqual } from "./json-equal";
import { getLogger } from "./logger";
import { opaqueToSolidStores } from "./solid-opaque";

const log = getLogger(import.meta.url);

/** Whole fixtures or their geometries, keyed by fixture UID. */
type ByUid<T> = Record<string, T>;

/**
 * Returns `held` when it equals `next`, so readers of an unchanged value don't
 * re-run, and otherwise `next`, marked opaque to Solid stores.
 */
function keepUnchanged<T extends object>(held: T | undefined, next: T): T {
  return held && jsonValuesEqual(held, next) ? held : opaqueToSolidStores(next);
}

/**
 * Returns a copy of a type's elements with one fixture's own offsets applied.
 * Only the elements and parameters an offset touches are copied. An offset for
 * a parameter the type doesn't have is skipped with a warning, as the backend
 * does.
 */
function withOffsets(
  elements: readonly types.FixtureElement[],
  offsets: readonly types.PatchedParameterOffset[],
  fixtureId: number,
): types.FixtureElement[] {
  const result = elements.slice();
  for (const { element, parameter, offset } of offsets) {
    const source = result[element - 1];
    if (!source?.parameters[parameter - 1]) {
      log.warn(
        `Fixture ${fixtureId} has an offset for parameter ${element}.${parameter}, which its type doesn't have`,
      );
      continue;
    }
    const parameters = source.parameters.slice();
    parameters[parameter - 1] = { ...parameters[parameter - 1], offset };
    result[element - 1] = { ...source, parameters };
  }
  return result;
}

/**
 * Finds, for each element of each type, the object `previous` holds for it.
 * Takes it from the first fixture that has no offset on that element, since an
 * element with an offset is that fixture's own copy.
 */
function heldElements(
  list: types.FixturesByType,
  previous: ByUid<types.Fixture>,
): types.FixtureElement[][] {
  const held = list.types.map((): types.FixtureElement[] => []);
  const missing = list.types.map((type) => type.elements.length);
  for (const { identifiers, type, offsets } of list.patch) {
    const elements = previous[identifiers.uid]?.elements;
    if (!elements || !missing[type]) continue;
    const own = new Set(offsets?.map((offset) => offset.element - 1));
    const count = Math.min(elements.length, list.types[type].elements.length);
    for (let index = 0; index < count; index++) {
      if (held[type][index] || own.has(index)) continue;
      held[type][index] = elements[index];
      missing[type] -= 1;
    }
  }
  return held;
}

/**
 * Builds whole fixtures from a list that carries each type once.
 *
 * Elements equal to the ones `previous` holds keep their object, so a snapshot
 * only replaces (and re-renders) the elements that changed. A type is compared
 * once rather than once per fixture.
 */
export function expandFixtures(
  list: types.FixturesByType,
  previous: ByUid<types.Fixture>,
): ByUid<types.Fixture> {
  const held = heldElements(list, previous);
  const elementsByType = list.types.map((type, index) =>
    type.elements.map((element, position) =>
      keepUnchanged(held[index][position], element),
    ),
  );

  const fixtures: ByUid<types.Fixture> = {};
  for (const patched of list.patch) {
    const { identifiers, placement, rig_source, offsets } = patched;
    const type = list.types[patched.type];
    if (!type) {
      log.error(
        `Fixture ${identifiers.id} refers to a fixture type the list doesn't have`,
      );
      continue;
    }
    const shared = elementsByType[patched.type];
    const own = previous[identifiers.uid]?.elements;
    fixtures[identifiers.uid] = {
      identifiers,
      make: type.make,
      model: type.model,
      mode: type.mode,
      // The array and `physical` are plain, so each fixture needs its own.
      elements: offsets?.length
        ? withOffsets(shared, offsets, identifiers.id).map((element, index) =>
            element === shared[index]
              ? element
              : keepUnchanged(own?.[index], element),
          )
        : shared.slice(),
      physical: type.physical && { ...type.physical },
      placement,
      library_asset_etag: type.library_asset_etag,
      rig_source,
    };
  }
  return fixtures;
}

/**
 * Builds the geometry of each fixture from geometries that several fixtures
 * share. A geometry equal to the one `previous` holds keeps its object.
 */
export function expandGeometries(
  shared: types.SharedFixtureGeometries,
  previous: ByUid<types.FixtureGeometry>,
): ByUid<types.FixtureGeometry> {
  const kept: (types.FixtureGeometry | undefined)[] = [];
  const entries = Object.entries(shared.fixtures);
  for (const [uid, index] of entries) {
    const held = previous[uid];
    const next = shared.geometries[index];
    if (held && next && !kept[index]) kept[index] = keepUnchanged(held, next);
  }
  const geometries: ByUid<types.FixtureGeometry> = {};
  for (const [uid, index] of entries) {
    const geometry = kept[index] ?? shared.geometries[index];
    if (geometry) geometries[uid] = opaqueToSolidStores(geometry);
  }
  return geometries;
}
