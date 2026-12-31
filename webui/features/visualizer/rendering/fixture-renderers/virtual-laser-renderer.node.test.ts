// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { Color } from "three/webgpu";
import type { LaserLibrary } from "../../../../lib/laser-library";
import { loadWasmBridge } from "../../../../lib/wasm-module";
import { FixtureLayout } from "../../../../types";
import { isExcludedFromSelection } from "../../model/selection-exclusion";
import { resolveQualityProfile } from "../quality-profile";
import {
  buildFixtureWithoutGeometry,
  disposeFixtureWithRenderer,
  updateFixtureColors,
} from "./renderer-registry";
import { updateVirtualLaser } from "./virtual-laser-renderer";

/** Build the same virtual projector as a geometry-free patched fixture. */
function projector() {
  const instance = buildFixtureWithoutGeometry(
    "virtual",
    [],
    undefined,
    resolveQualityProfile("high"),
    FixtureLayout.VirtualLaser,
  );
  assert.ok(instance?.laserData);
  assert.equal(instance.rendererType, "virtual-laser");
  return { instance, data: instance.laserData };
}

/** Each visible pair forms a sheet triangle, while gaps and return moves stay dark. */
test("laser sweeps follow optimized WASM paths without bridging blanked travel", async () => {
  await loadWasmBridge();
  const { instance, data } = projector();
  for (const [pattern, Pattern, segments] of [
    ["fan", 0, 128],
    ["line", 0.2, 128],
    ["wave", 0.4, 328],
    ["circle", 0.5, 448],
    ["tunnel", 0.7, 512],
    ["disconnected", 1, 96],
  ] as const) {
    updateFixtureColors(
      instance,
      new Map([
        ["0", { red: 0, green: 0.5, blue: 1, intensity: 0.8, Pattern }],
      ]),
    );
    const mesh = data.patterns.get(pattern);
    assert.ok(mesh?.visible);
    assert.ok(isExcludedFromSelection(mesh));
    assert.equal(
      data.sweep.children.filter((child) => child.visible).length,
      1,
    );
    const points = mesh.geometry.getAttribute("position");
    assert.equal(points.count, segments * 3);
    for (let i = 0; i < points.count; i += 3) {
      assert.equal(points.getZ(i), 0);
      assert.ok(points.getZ(i + 1) > 0 && points.getZ(i + 2) > 0);
      if (pattern === "disconnected") {
        assert.ok(points.getX(i + 1) * points.getX(i + 2) > 0);
      }
    }
  }
  disposeFixtureWithRenderer(instance);
});

/** The optical axes move around a fixed lens, independently of the housing. */
test("laser position and rotation preserve the aperture origin", async () => {
  await loadWasmBridge();
  const { instance, data } = projector();
  const origin = data.sweep.position.clone();
  const control = {
    red: 1,
    green: 1,
    blue: 1,
    intensity: 1,
    ScanX: 128 / 255,
    ScanY: 0.5,
    ScanRotation: 0,
  };
  const colors = new Map([["0", control]]);
  updateFixtureColors(instance, colors);
  assert.equal(data.sweep.quaternion.w, 1);
  control.ScanX = 1;
  control.ScanY = 0;
  control.ScanRotation = 0.25;
  updateFixtureColors(instance, colors);
  assert.equal(data.sweep.rotation.x, Math.PI / 9);
  assert.equal(data.sweep.rotation.y, -Math.PI / 9);
  assert.equal(data.sweep.rotation.z, -Math.PI / 2);
  assert.ok(data.sweep.position.equals(origin));
  assert.equal(instance.group.quaternion.w, 1);
  instance.group.position.set(2, 3, -4);
  instance.group.rotation.set(0.2, 0.4, 0.6);
  data.depth.align(data.sweep);
  const camera = data.depth.camera;
  assert.ok(
    camera.position.equals(data.sweep.getWorldPosition(origin.clone())),
  );
  assert.ok(
    camera
      .getWorldDirection(origin.clone())
      .distanceTo(data.sweep.getWorldDirection(origin.clone())) < 1e-6,
  );
  disposeFixtureWithRenderer(instance);
});

/** Intensity and spread edits reuse the sweep, and destruction releases cached meshes. */
test("virtual laser responds to dimming and zoom and disposes its cached geometry", async () => {
  await loadWasmBridge();
  const { instance, data } = projector();
  const control = { red: 0, green: 0.5, blue: 1, intensity: 0.8, zoom: 0 };
  const colors = new Map([["0", control]]);
  updateFixtureColors(instance, colors);
  const mesh = data.patterns.get("fan");
  assert.ok(mesh);
  assert.ok(mesh.material.color.b > 2.3);
  assert.equal(mesh.material.color.g, mesh.material.color.b / 2);
  const aperture = data.aperture.color.clone();
  const initial = mesh.scale.x;
  control.zoom = 1;
  updateFixtureColors(instance, colors);
  assert.equal(data.patterns.get("fan"), mesh);
  assert.ok(mesh.scale.x > initial);
  assert.deepEqual(mesh.material.color.toArray(), [0, 0.4, 0.8]);
  assert.ok(data.aperture.color.equals(aperture));
  control.intensity = 0;
  updateFixtureColors(instance, colors);
  assert.equal(mesh.visible, false);
  assert.equal(data.aperture.color.getHex(), 0);
  let disposed = 0;
  mesh.geometry.addEventListener("dispose", () => disposed++);
  mesh.material.addEventListener("dispose", () => disposed++);
  data.depth.target.addEventListener("dispose", () => disposed++);
  disposeFixtureWithRenderer(instance);
  assert.equal(disposed, 3);
});

/** Two independently rotating instances of the same saved fan. */
function crossedFans(): LaserLibrary {
  return {
    patterns: [
      { id: "fan", name: "Half fan", shape: "fan", scale: 50, rotation: 30 },
    ],
    projectors: [
      {
        fixture_uid: "virtual",
        layers: [
          { id: "a", pattern_id: "fan", phase: 0, speed: 10, intensity: 100 },
          { id: "b", pattern_id: "fan", phase: 90, speed: -10, intensity: 25 },
        ],
      },
    ],
  };
}

/** Retain recent poses with a fixed energy budget and discard them on cuts. */
test("laser persistence fades previous poses and clears on blackout or seek", async () => {
  await loadWasmBridge();
  const { instance, data } = projector();
  const library = crossedFans();
  const control = { red: 1, green: 1, blue: 1, intensity: 1, LayerMode: 1 };
  const colors = new Map([["0", control]]);
  for (const seconds of [1, 1.025, 1.05, 1.05])
    updateVirtualLaser(data, colors, library, seconds, true);
  const mesh = data.layers.get("a")!.mesh;
  assert.equal(mesh.count, 3);
  const gain = new Color();
  let total = 0;
  for (let i = 0; i < mesh.count; i++) {
    mesh.getColorAt(i, gain);
    total += gain.r;
  }
  assert.ok(Math.abs(total - 1) < 1e-6);
  updateVirtualLaser(data, colors, library, 1, true);
  assert.equal(mesh.count, 1);
  updateVirtualLaser(data, colors, library, 1.02, true);
  assert.equal(mesh.count, 2);
  control.intensity = 0;
  updateVirtualLaser(data, colors, library, 1.04, true);
  assert.equal(mesh.count, 1);
  assert.equal(mesh.visible, false);
  control.intensity = 1;
  updateVirtualLaser(data, colors, library, 1.06, true);
  assert.equal(mesh.count, 1);
  updateVirtualLaser(data, colors, library, 1.08, true);
  updateVirtualLaser(data, colors, library, 1.3, true);
  assert.equal(mesh.count, 1);
  updateVirtualLaser(data, colors, library, 1.32, true);
  updateVirtualLaser(data, colors, library, 1.34, false);
  assert.equal(mesh.count, 1);
  disposeFixtureWithRenderer(instance);
});

/** Recompile the geometry and color buffers when a saved vector changes in place. */
test("same-ID vector edits replace the displayed colored stroke", async () => {
  await loadWasmBridge();
  const { instance, data } = projector();
  const library = crossedFans();
  const colors = new Map([
    ["0", { red: 1, green: 1, blue: 1, intensity: 1, LayerMode: 1 }],
  ]);
  library.patterns[0].shape = "vector";
  library.patterns[0].strokes = [
    [
      { x: -0.5, y: 0, rgb: 0xff0000 },
      { x: 0.5, y: 0, rgb: 0xff0000 },
    ],
  ];
  updateVirtualLaser(data, colors, library);
  const mesh = data.layers.get("a")!.mesh;
  assert.ok(mesh.material.vertexColors);
  assert.equal(mesh.geometry.getAttribute("color").getX(0), 1);
  const edit = structuredClone(library);
  for (const vertex of edit.patterns[0].strokes![0]) vertex.rgb = 0x00ff00;
  updateVirtualLaser(data, colors, edit);
  const replacement = data.layers.get("a")!.mesh;
  assert.notEqual(mesh, replacement);
  assert.equal(replacement.geometry.getAttribute("color").getY(0), 1);
  disposeFixtureWithRenderer(instance);
});

/** Verify transforms and gain independently, including between engine updates. */
test("layer animation advances with the render clock and reuses one sweep per layer", async () => {
  await loadWasmBridge();
  const { instance, data } = projector();
  const library = crossedFans();
  const control = { red: 1, green: 0.5, blue: 0, intensity: 0.8, LayerMode: 0 };
  const colors = new Map([["0", control]]);
  updateFixtureColors(instance, colors, library, 0);
  const builtin = data.patterns.get("fan")!;
  assert.ok(builtin.visible);
  control.LayerMode = 0.5;
  updateFixtureColors(instance, colors, library, 0);
  assert.equal(builtin.visible, false);
  const a = data.layers.get("a")!.mesh;
  const b = data.layers.get("b")!.mesh;
  assert.ok(a.visible && b.visible);
  assert.equal(a.scale.x, builtin.scale.x / 2);
  assert.equal(a.rotation.z, -Math.PI / 6);
  assert.equal(b.material.color.r, a.material.color.r / 4);
  assert.equal(b.material.color.g, b.material.color.r / 2);
  assert.equal(b.material.color.b, 0);
  updateFixtureColors(instance, colors, library, 1);
  assert.equal(a.rotation.z, -Math.PI / 2);
  assert.equal(b.rotation.z, -Math.PI / 3);
  const edit = structuredClone(library);
  edit.projectors[0].layers.reverse();
  edit.patterns[0].scale = 100;
  updateFixtureColors(instance, colors, edit, 1);
  assert.equal(data.layers.get("a")!.mesh, a);
  assert.equal(a.scale.x, builtin.scale.x);
  assert.deepEqual([...data.layers.keys()], ["b", "a"]);
  control.intensity = 0;
  updateFixtureColors(instance, colors, edit, 2);
  assert.ok(!a.visible && !b.visible);
  assert.equal(data.aperture.color.getHex(), 0);
  disposeFixtureWithRenderer(instance);
});

/** A concentrated scan stays bright when layered, without multiplying projector power. */
test("tighter scans concentrate light while each layer shares projector time", async () => {
  await loadWasmBridge();
  const { instance, data } = projector();
  const colors = new Map([
    ["0", { red: 1, green: 0.5, blue: 0, intensity: 1, LayerMode: 1 }],
  ]);
  const library = crossedFans();
  const [first, second] = library.projectors[0].layers;
  second.intensity = 0;
  library.patterns[0].scale = 100;
  updateFixtureColors(instance, colors, library);
  const fan = data.layers.get(first.id)!.mesh;
  assert.equal(fan.material.color.r, 1);
  const narrow = structuredClone(library);
  narrow.patterns[0].scale = 4;
  updateFixtureColors(instance, colors, narrow);
  const brightness = fan.material.color.r;
  assert.ok(brightness > 20);
  const tiny = structuredClone(narrow);
  tiny.patterns[0].scale = 1;
  updateFixtureColors(instance, colors, tiny);
  assert.ok(fan.material.color.r > brightness && fan.material.color.r < 65);
  const duplicate = structuredClone(narrow);
  duplicate.projectors[0].layers[1] = { ...first, id: second.id };
  updateFixtureColors(instance, colors, duplicate);
  const copy = data.layers.get(second.id)!.mesh;
  assert.equal(fan.material.color.r, brightness / 2);
  assert.equal(copy.material.color.r, brightness / 2);
  disposeFixtureWithRenderer(instance);
});

/** No previous scan or built-in fallback can survive a rejected layer revision. */
test("missing, invalid and over-budget stacks release stale geometry and go dark", async () => {
  await loadWasmBridge();
  const { instance, data } = projector();
  const colors = new Map([
    ["0", { red: 1, green: 1, blue: 1, intensity: 1, LayerMode: 1 }],
  ]);
  const valid = crossedFans();
  const missing = crossedFans();
  missing.projectors[0].fixture_uid = "different";
  const broken = crossedFans();
  broken.projectors[0].layers[1].pattern_id = "missing";
  const overBudget = crossedFans();
  overBudget.patterns[0].shape = "tunnel";
  for (const library of [missing, broken, overBudget]) {
    updateFixtureColors(instance, colors, valid);
    assert.equal(data.layers.size, 2);
    let disposed = 0;
    for (const { mesh } of data.layers.values()) {
      mesh.geometry.addEventListener("dispose", () => disposed++);
      mesh.material.addEventListener("dispose", () => disposed++);
    }
    updateFixtureColors(instance, colors, library);
    assert.equal(disposed, 4);
    assert.equal(data.sweep.children.length, 0);
    assert.equal(data.aperture.color.getHex(), 0);
  }
  disposeFixtureWithRenderer(instance);
});
