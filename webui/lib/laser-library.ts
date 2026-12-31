// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { computed } from "nanostores";
import { v4 as uuidv4 } from "uuid";
import { fixtures, pushToast } from "../state/appStores";
import { $settings } from "../state/settings";
import type {
  LaserLayer,
  LaserLibraryCommand,
  LaserProjector,
  ProgrammerCommand,
  LaserPattern as StoredPattern,
} from "../types";
import { commandSucceeded } from "./command-result";
import { commandClient } from "./engine-commands";
import type { LaserReferencePattern } from "./laser-reference-scan";
import { resolvedSpatialSelection } from "./resolved-selection";

export type { LaserLayer, LaserProjector };
/** Shape names are checked by the engine at the command and showfile boundaries. */
export type LaserPattern = Omit<StoredPattern, "shape"> & {
  shape: LaserReferencePattern | "vector";
};
export interface LaserLibrary {
  patterns: LaserPattern[];
  projectors: LaserProjector[];
}

/** Only the engine's accepted revision drives the shared pool and Visualizer. */
export const laserLibrary = computed(
  $settings,
  (settings) => settings.laser_library as LaserLibrary,
);

/** Surface command rejection and connection loss without discarding an unsaved draft. */
async function changeLibrary(
  command: LaserLibraryCommand,
  undoId?: string,
): Promise<boolean> {
  try {
    const result = await commandClient.invoke("LaserLibraryCommand", command, {
      undoId,
    });
    return commandSucceeded(result);
  } catch {
    pushToast("error", "Could not reach the laser library.");
  }
  return false;
}

/** Keep the same pattern ID when changing geometry referenced by existing layers. */
export function savePattern(pattern: LaserPattern) {
  return changeLibrary({ type: "SavePattern", data: pattern });
}

/** The engine refuses deletion while any projector still uses the pattern. */
export function deletePattern(id: string) {
  return changeLibrary({ type: "DeletePattern", data: { id } });
}

/** Release references held by a removed fixture without changing the programmer. */
export function clearAssignment(uid: string, expected: LaserLayer[]) {
  return changeLibrary({
    type: "SetProjector",
    data: {
      projector: { fixture_uid: uid, layers: [] },
      expected_layers: expected,
    },
  });
}

/** Assert only the scan source and optional built-in shape. Leave intensity untouched. */
async function programSource(
  uid: string,
  builtin?: number,
  undoId?: string,
): Promise<boolean> {
  const fixture = Object.values(fixtures.get()).find(
    (item) => item.identifiers.uid === uid,
  );
  if (fixture?.layout !== "virtual-laser") return false;
  const selection = resolvedSpatialSelection([{ fixture_uid: uid }]);
  if (!selection) return false;
  const values: [string, number][] = [
    ["LayerMode", builtin === undefined ? 1 : 0],
  ];
  if (builtin !== undefined) values.push(["Pattern", builtin]);
  const command: ProgrammerCommand = {
    type: "ApplyAttributeOperations",
    data: {
      selection,
      operations: values.map(([label, value]) => ({
        target: {
          type: "Attribute",
          data: { type: "Custom", data: { label } },
        },
        source: {
          type: "Direct",
          data: {
            type: "Inline",
            data: { type: "AbsolutePercent", data: { value } },
          },
        },
      })),
      transitions: {},
      transitions_by_attribute: {},
    },
  };
  try {
    const result = await commandClient.invoke("ProgrammerCommand", command, {
      undoId,
    });
    return commandSucceeded(result);
  } catch {
    pushToast("error", "Could not reach the programmer.");
  }
  return false;
}

/** Switch to the chosen built-in without deleting the projector's saved stack. */
export function applyBuiltinPattern(uid: string, value: number) {
  return programSource(uid, value);
}

/** Activate a saved stack only after the engine has accepted the complete edit.
 * An empty stack deliberately renders dark instead of falling back to the fan.
 */
export async function setProjector(
  projector: LaserProjector,
  expected: LaserLayer[],
): Promise<boolean> {
  const undoId = uuidv4().replace(/-/g, "");
  if (
    !(await changeLibrary(
      { type: "SetProjector", data: { projector, expected_layers: expected } },
      undoId,
    ))
  )
    return false;
  if (await programSource(projector.fixture_uid, undefined, undoId))
    return true;
  pushToast(
    "error",
    "Layers saved. Could not activate layer mode on the projector.",
  );
  return false;
}
