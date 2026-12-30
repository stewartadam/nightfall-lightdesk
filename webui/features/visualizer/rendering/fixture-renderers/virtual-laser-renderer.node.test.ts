// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { loadWasmBridge } from "../../../../lib/wasm-module";
import { FixtureLayout } from "../../../../types";
import { isExcludedFromSelection } from "../../model/selection-exclusion";
import { resolveQualityProfile } from "../quality-profile";
import {
  buildFixtureWithoutGeometry,
  disposeFixtureWithRenderer,
  updateFixtureColors,
} from "./renderer-registry";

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
  assert.deepEqual(mesh.material.color.toArray(), [0, 0.4, 0.8]);
  const initial = mesh.scale.x;
  control.zoom = 1;
  updateFixtureColors(instance, colors);
  assert.equal(data.patterns.get("fan"), mesh);
  assert.ok(mesh.scale.x > initial);
  control.intensity = 0;
  updateFixtureColors(instance, colors);
  assert.equal(mesh.visible, false);
  assert.equal(data.aperture.color.getHex(), 0);
  let disposed = 0;
  mesh.geometry.addEventListener("dispose", () => disposed++);
  mesh.material.addEventListener("dispose", () => disposed++);
  disposeFixtureWithRenderer(instance);
  assert.equal(disposed, 2);
});
