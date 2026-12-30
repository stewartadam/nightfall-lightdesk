// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  fixtureGeometries,
  fixtures,
  groups,
  routes,
  routeValidationSettings,
} from "../../state/appStores";
import type * as types from "../../types";
import { setAttributeMetadata } from "../attribute-metadata";
import { jsonValuesEqual } from "../json-equal";
import { acceptLaserAssets, acceptLaserFrame } from "../laser-output";
import { getLogger } from "../logger";
import { setStoreAction } from "../nanostore-action";
import { opaqueToSolidStores } from "../solid-opaque";
import { arrayToUidMap } from "./handler-utils";
import type { WsMessageHandlerRegistry } from "./message-registry";
import type { AnyWsMessage } from "./types";

const log = getLogger(import.meta.url);

/** Registers fixture, DMX route, geometry, and group snapshot handlers. */
export function registerFixtureHandlers(
  registry: WsMessageHandlerRegistry<AnyWsMessage>,
): void {
  registry.register("LaserAssets", (message) =>
    acceptLaserAssets(message.data),
  );
  registry.register("LaserPlayback", (message, delivery) =>
    acceptLaserFrame(message.data, delivery.postedAtMs),
  );
  registry.register("FixtureDefinitions", (message) => {
    const previous = fixtures.get();
    for (const fixture of message.data) {
      adoptDefinition(fixture, previous[fixture.identifiers.uid]);
    }
    setStoreAction(
      fixtures,
      "Receive FixtureDefinitions",
      arrayToUidMap(message.data),
    );
  });

  registry.register("AttributeMetadata", (message) => {
    setAttributeMetadata(message.data);
  });

  registry.register("FixtureGeometries", (message) => {
    setStoreAction(
      fixtureGeometries,
      "Receive FixtureGeometries",
      message.data,
    );
  });

  registry.register("GroupDefinitions", (message) => {
    setStoreAction(
      groups,
      "Receive GroupDefinitions",
      arrayToUidMap(message.data),
    );
  });

  registry.register("Routes", (message) => {
    setStoreAction(
      routes,
      "Receive Routes",
      message.data as types.RoutesSnapshot,
    );
  });

  registry.register("RouteValidationSettings", (message) => {
    setStoreAction(
      routeValidationSettings,
      "Receive RouteValidationSettings",
      message.data as types.RouteValidationSettings,
    );
  });

  registry.register("FixtureCommand", (message) => {
    handleFixtureCommand(message.data as unknown as types.FixtureCommand);
  });
}

/**
 * Keeps a fixture's profile definition (its elements) out of the deep Solid
 * stores that mirror the fixture snapshot. The definition is most of the
 * snapshot's size and only ever arrives whole, so stores hold each element by
 * reference instead of walking and proxying it on every FixtureDefinitions.
 *
 * Elements equal to the ones already held keep their previous object, so a
 * snapshot only replaces (and re-renders) the elements that actually changed.
 */
function adoptDefinition(
  fixture: types.Fixture,
  previous: types.Fixture | undefined,
): void {
  const elements = fixture.elements;
  for (let index = 0; index < elements.length; index++) {
    const held = previous?.elements[index];
    if (held && jsonValuesEqual(held, elements[index])) {
      elements[index] = held;
    } else {
      opaqueToSolidStores(elements[index]);
    }
  }
}

/** Placement vector update that sets either every component or a single axis. */
type AxisUpdate<V> =
  | { type: "All"; data: V }
  | { type: "X" | "Y" | "Z"; data: number };

/**
 * Applies one placement vector update and returns the resulting vector, or
 * `null` when it changes nothing so unchanged fixtures keep store identity.
 * Single-axis updates mutate `current`, which must be a private copy.
 */
function applyAxisUpdate<V extends { x: number; y: number; z: number }>(
  current: V,
  update: AxisUpdate<V>,
): V | null {
  if (update.type === "All") {
    const next = update.data;
    return current.x !== next.x || current.y !== next.y || current.z !== next.z
      ? next
      : null;
  }
  const axis = update.type === "X" ? "x" : update.type === "Y" ? "y" : "z";
  if (current[axis] === update.data) return null;
  current[axis] = update.data as V[typeof axis];
  return current;
}

/** Applies fixture placement deltas while leaving fixture CRUD to provider snapshots. */
function handleFixtureCommand(command: types.FixtureCommand) {
  log.trace("Handling FixtureCommand:", command);

  // Most fixture commands are handled via FixtureDefinitions/Routes snapshots.
  // Placement updates are handled directly as deltas to avoid full fixture re-sync churn.
  switch (command.type) {
    case "UpdateFixturePlacements": {
      const startMs = performance.now();
      const requestedUpdates = command.data.updates.length;
      const fixtureMap = fixtures.get();
      const fixtureUidById = new Map<number, string>();
      for (const [uid, fixture] of Object.entries(fixtureMap)) {
        fixtureUidById.set(fixture.identifiers.id, uid);
      }

      let nextFixtureMap: typeof fixtureMap | null = null;
      let changedFixtureCount = 0;

      for (const update of command.data.updates) {
        const { id, position, rotation } = update;
        const uid = fixtureUidById.get(id);
        if (!uid) {
          log.warn(`Fixture ${id} not found for placement update`);
          continue;
        }

        const sourceFixtureMap = nextFixtureMap ?? fixtureMap;
        const fixture = sourceFixtureMap[uid];
        if (!fixture) {
          log.warn(`Fixture ${id} (${uid}) not found for placement update`);
          continue;
        }

        const currentPlacement: types.FixturePlacement = fixture.placement ?? {
          position: { x: 0, y: 0, z: 0 },
          rotation: { x: 0, y: 0, z: 0 },
        };
        const updatedPlacement: types.FixturePlacement = {
          ...currentPlacement,
          position: { ...currentPlacement.position },
          rotation: { ...currentPlacement.rotation },
        };
        let hasChanges = false;
        const nextPosition = position
          ? applyAxisUpdate(updatedPlacement.position, position)
          : null;
        if (nextPosition) {
          updatedPlacement.position = nextPosition;
          hasChanges = true;
        }
        const nextRotation = rotation
          ? applyAxisUpdate(updatedPlacement.rotation, rotation)
          : null;
        if (nextRotation) {
          updatedPlacement.rotation = nextRotation;
          hasChanges = true;
        }

        if (hasChanges) {
          if (!nextFixtureMap) {
            nextFixtureMap = { ...fixtureMap };
          }
          nextFixtureMap[uid] = {
            ...fixture,
            placement: updatedPlacement,
          };
          changedFixtureCount += 1;
        }
      }

      if (nextFixtureMap) {
        const storeMutationStartMs = performance.now();
        setStoreAction(fixtures, "Update Fixture Placements", nextFixtureMap);
        const storeMutationMs = performance.now() - storeMutationStartMs;
        const totalMs = performance.now() - startMs;
        log.trace(
          `UpdateFixturePlacements requested=${requestedUpdates} changed=${changedFixtureCount} storeMutationMs=${storeMutationMs.toFixed(2)} totalMs=${totalMs.toFixed(2)}`,
        );
      } else {
        const totalMs = performance.now() - startMs;
        log.trace(
          `UpdateFixturePlacements requested=${requestedUpdates} changed=0 totalMs=${totalMs.toFixed(2)}`,
        );
      }
      break;
    }

    case "UpdateFixturePatch": {
      const { id } = command.data;
      log.trace(`Patch update for fixture ${id} - waiting for Routes message`);
      // Patch updates are handled via the "Routes" message sent by send_routes_on_change
      // Don't try to manually update here - the backend will send the complete route state
      break;
    }

    case "SetDmxChannels": {
      // DMX channel commands don't affect fixture state directly
      // They update parameter outputs which are handled via ParameterState messages
      log.trace("SetDmxChannels command received (handled via ParameterState)");
      break;
    }

    default:
      log.trace(
        "Ignoring FixtureCommand (handled via FixtureDefinitions):",
        command.type,
      );
  }
}
