// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import * as types from "../types/index";
import {
  findSceneObjectVersionConflictIds,
  hasSceneObjectLibraryVersionWarning,
  objectLibraryVersionMap,
} from "./asset-version";

test("findSceneObjectVersionConflictIds returns IDs with older versions", () => {
  const sceneObjectMap: Record<string, types.SceneObject> = {
    a: {
      identifiers: { id: 10, uid: "a", label: "Road Case A" },
      object_type: types.SceneObjectType.Custom,
      placement: {
        position: { x: 0, y: 0, z: 0 },
        rotation: { x: 0, y: 0, z: 0 },
      },
      properties: {
        type: "Custom",
        data: {
          model_path: "show-token-a",
          scale: 1,
          color_override: undefined,
          library_object_name: "Road Case",
          library_object_version: "v1",
        },
      },
    },
    b: {
      identifiers: { id: 11, uid: "b", label: "Road Case B" },
      object_type: types.SceneObjectType.Custom,
      placement: {
        position: { x: 0, y: 0, z: 0 },
        rotation: { x: 0, y: 0, z: 0 },
      },
      properties: {
        type: "Custom",
        data: {
          model_path: "show-token-b",
          scale: 1,
          color_override: undefined,
          library_object_name: "Road Case",
          library_object_version: "v2",
        },
      },
    },
  };

  assert.deepEqual(
    findSceneObjectVersionConflictIds(sceneObjectMap, "Road Case", "v2"),
    [10],
  );
});

test("findSceneObjectVersionConflictIds treats missing stored version as conflict", () => {
  const sceneObjectMap: Record<string, types.SceneObject> = {
    a: {
      identifiers: { id: 12, uid: "a", label: "Road Case A" },
      object_type: types.SceneObjectType.Custom,
      placement: {
        position: { x: 0, y: 0, z: 0 },
        rotation: { x: 0, y: 0, z: 0 },
      },
      properties: {
        type: "Custom",
        data: {
          model_path: "show-token-a",
          scale: 1,
          color_override: undefined,
          library_object_name: "Road Case",
          library_object_version: undefined,
        },
      },
    },
  };

  assert.deepEqual(
    findSceneObjectVersionConflictIds(sceneObjectMap, "Road Case", "v2"),
    [12],
  );
});

test("hasSceneObjectLibraryVersionWarning is true when library version differs", () => {
  const versions = objectLibraryVersionMap([
    {
      name: "Road Case",
      category: "Props",
      description: "",
      scale: 1,
      tags: [],
      model_path: "lib-token",
      asset_version: "v2",
    },
  ]);

  const sceneObject: types.SceneObject = {
    identifiers: { id: 20, uid: "uid-20", label: "Road Case" },
    object_type: types.SceneObjectType.Custom,
    placement: {
      position: { x: 0, y: 0, z: 0 },
      rotation: { x: 0, y: 0, z: 0 },
    },
    properties: {
      type: "Custom",
      data: {
        model_path: "show-token",
        scale: 1,
        color_override: undefined,
        library_object_name: "Road Case",
        library_object_version: "v1",
      },
    },
  };

  assert.equal(
    hasSceneObjectLibraryVersionWarning(sceneObject, versions),
    true,
  );
});

test("hasSceneObjectLibraryVersionWarning is true when object has no stored version", () => {
  const versions = objectLibraryVersionMap([
    {
      name: "Road Case",
      category: "Props",
      description: "",
      scale: 1,
      tags: [],
      model_path: "lib-token",
      asset_version: "v2",
    },
  ]);

  const sceneObject: types.SceneObject = {
    identifiers: { id: 21, uid: "uid-21", label: "Road Case" },
    object_type: types.SceneObjectType.Custom,
    placement: {
      position: { x: 0, y: 0, z: 0 },
      rotation: { x: 0, y: 0, z: 0 },
    },
    properties: {
      type: "Custom",
      data: {
        model_path: "show-token",
        scale: 1,
        color_override: undefined,
        library_object_name: "Road Case",
        library_object_version: undefined,
      },
    },
  };

  assert.equal(
    hasSceneObjectLibraryVersionWarning(sceneObject, versions),
    true,
  );
});
