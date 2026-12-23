// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { BoxGeometry, Group, Mesh, MeshBasicMaterial } from "three/webgpu";
import { SceneObjectType } from "../../../types";
import { excludeFromSelection } from "./selection-exclusion";
import {
  getSceneObjectSelectionMeshes,
  getSelectionMeshes,
  getSelectionTargetObjects,
  SelectionHighlighter,
} from "./selection-utils";
import type { FixtureInstance, SceneObjectInstance } from "./types";

/**
 * Builds a minimal fixture instance with a pixel emitter for element 1 and a white segment
 * emitter for element 2, so element targets resolve to their emitter meshes.
 */
function emitterInstance(): FixtureInstance {
  const pixel = new Mesh(new BoxGeometry(1, 1, 1), new MeshBasicMaterial());
  const segment = new Mesh(new BoxGeometry(1, 1, 1), new MeshBasicMaterial());
  const housing = new Mesh(new BoxGeometry(1, 1, 1), new MeshBasicMaterial());
  housing.name = "Housing";
  return {
    uid: "fixture-a",
    group: housing,
    nodeObjects: new Map(),
    emitters: new Map([
      ["Pixel_0", { mesh: pixel, controlledElement: "Pixel 1" }],
      ["White_0", { mesh: segment, controlledElement: "White 1" }],
    ]),
    elementLabels: ["Pixel 1", "White 1"],
  } as unknown as FixtureInstance;
}

/** Returns the mesh of the emitter named `name` on `instance`. */
function emitterMesh(instance: FixtureInstance, name: string) {
  return instance.emitters.get(name)?.mesh;
}

/** Build fixture instances keyed by UID for selection highlighter tests. */
function fixtureInstances(): Map<string, FixtureInstance> {
  const instance = emitterInstance();
  return new Map([[instance.uid, instance]]);
}

/** Verifies whole-fixture outlines skip flagged beam/emitter meshes nested in the fixture group. */
test("getSelectionMeshes skips meshes flagged with excludeFromSelection", () => {
  const body = new Mesh(new BoxGeometry(1, 1, 1), new MeshBasicMaterial());
  const emitter = excludeFromSelection(
    new Mesh(new BoxGeometry(1, 1, 1), new MeshBasicMaterial()),
  );
  const beam = excludeFromSelection(
    new Mesh(new BoxGeometry(1, 1, 1), new MeshBasicMaterial()),
  );
  emitter.add(beam);
  const group = new Group();
  group.add(body, emitter);

  const instance = {
    uid: "fixture-gdtf",
    group,
    nodeObjects: new Map(),
    emitters: new Map(),
  } as unknown as FixtureInstance;

  assert.deepEqual(getSelectionMeshes(instance), [body]);
});

test("SelectionHighlighter keeps active span objects separate from general selection", () => {
  const instances = fixtureInstances();
  const instance = instances.get("fixture-a");
  assert.ok(instance);

  const highlighter = new SelectionHighlighter(instances);
  highlighter.setSelection(new Set(["fixture-a"]));
  highlighter.setActiveSelectionTargets([
    { fixtureUid: "fixture-a", elementIndex: 2 },
  ]);

  assert.deepEqual(highlighter.getSelectedObjects(), [instance.group]);
  assert.deepEqual(highlighter.getActiveTargetObjects(), [
    emitterMesh(instance, "White_0"),
  ]);
});

/** Verifies programmer-value highlights can coexist with active selection highlights. */
test("SelectionHighlighter keeps programmer value objects separate from active selection", () => {
  const instances = fixtureInstances();
  const instance = instances.get("fixture-a");
  assert.ok(instance);

  const highlighter = new SelectionHighlighter(instances);
  highlighter.setSelection(new Set(["fixture-a"]));
  highlighter.setProgrammerValues(new Set(["fixture-a"]));

  assert.deepEqual(highlighter.getSelectedObjects(), [instance.group]);
  assert.deepEqual(highlighter.getProgrammerValueObjects(), [instance.group]);
});

test("SelectionHighlighter includes selected scene object meshes", () => {
  const objectMesh = new Mesh(
    new BoxGeometry(1, 1, 1),
    new MeshBasicMaterial(),
  );
  const objectGroup = new Group();
  objectGroup.add(objectMesh);
  const objectInstance: SceneObjectInstance = {
    uid: "scene-object-a",
    objectType: SceneObjectType.Truss,
    group: objectGroup,
    propertiesHash: "hash",
  };

  const highlighter = new SelectionHighlighter(new Map());
  highlighter.setSceneObjectInstances(
    new Map([[objectInstance.uid, objectInstance]]),
  );
  highlighter.setSelection(new Set(["scene-object-a"]));

  assert.deepEqual(getSceneObjectSelectionMeshes(objectInstance), [objectMesh]);
  assert.deepEqual(highlighter.getSelectedObjects(), [objectMesh]);
});

test("getSelectionTargetObjects resolves fixture element indexes to emitter meshes", () => {
  const instance = emitterInstance();
  const highlighted = getSelectionTargetObjects(instance, {
    fixtureUid: "fixture-a",
    elementIndex: 2,
  });

  assert.equal(highlighted.length, 1);
  assert.equal(highlighted[0], emitterMesh(instance, "White_0"));
});

test("getSelectionTargetObjects falls back to fixture meshes for unknown elements", () => {
  const instance = emitterInstance();
  const highlighted = getSelectionTargetObjects(instance, {
    fixtureUid: "fixture-a",
    elementIndex: 99,
  });

  assert.equal(highlighted.length, 1);
  assert.equal(highlighted[0], instance.group);
});
