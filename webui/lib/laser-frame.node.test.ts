// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { Vector3 } from "three/webgpu";
import { disposeFixtureWithRenderer } from "../features/visualizer/rendering/fixture-renderers/renderer-registry";
import {
  buildVirtualLaser,
  updateVirtualLaser,
} from "../features/visualizer/rendering/fixture-renderers/virtual-laser-renderer";
import { calibrationFor, validateHistory } from "./laser-calibration";
import { freshLaserFrame, type LaserFrame, virtualCycle } from "./laser-frame";
import type { LaserLibrary } from "./laser-library";
import { defaultZone, mapZone } from "./laser-zones";
import { loadWasmBridge } from "./wasm-module";

const uid = "1".repeat(32);
/** A delayed renderer cannot extend a source's age by replaying old controls. */
test("virtual preview expires on producer time and rejects missing clock anchors", () => {
  const frame = { generation: 1, seq: 1, published_ms: 100, projectors: {} };
  assert.equal(freshLaserFrame(frame, 100), false);
  assert.equal(freshLaserFrame({ ...frame, epochMs: 1000 }, 1099), false);
  assert.equal(freshLaserFrame({ ...frame, epochMs: 1000 }, 1599), true);
  assert.equal(freshLaserFrame({ ...frame, epochMs: 1000 }, 1600), false);
});
const pattern = "2".repeat(32);
const library: LaserLibrary = {
  patterns: [
    {
      id: pattern,
      name: "Pair",
      shape: "disconnected",
      scale: 61,
      rotation: 28,
    },
  ],
  projectors: [
    {
      fixture_uid: uid,
      layers: [
        {
          id: "3".repeat(32),
          pattern_id: pattern,
          phase: 17,
          speed: 15,
          intensity: 80,
        },
        {
          id: "4".repeat(32),
          pattern_id: pattern,
          phase: 200,
          speed: -7,
          intensity: 40,
        },
      ],
    },
  ],
};

/** Use asymmetric steering to expose reversed axes and rotation order mistakes. */
function publication(controls: Record<string, number>, ms = 100): LaserFrame {
  return {
    generation: 1,
    seq: 1,
    published_ms: ms,
    projectors: {
      [uid]: {
        Intensity: 1,
        Red: 0,
        Green: 1,
        Blue: 1,
        Zoom: 1,
        ScanX: 0.18,
        ScanY: 0.95,
        ScanRotation: 0.12,
        ...controls,
      },
    },
  };
}

/** Independently project the renderer's actual triangle endpoints into the default
 * zone and compare them to every unblanked edge in virtual playback order. */
function comparePreview(frame: LaserFrame): Float32Array {
  const source = virtualCycle(frame, uid, library);
  assert.ok(source?.length);
  const zone = frame.configurations?.[uid]?.zone;
  const cycle = zone ? mapZone(source, zone).samples : source;
  const controls = frame.projectors[uid];
  const fixture = buildVirtualLaser(uid, "Aperture", 1);
  const data = fixture.laserData;
  try {
    updateVirtualLaser(
      data,
      new Map([
        [
          "Aperture",
          {
            ...controls,
            intensity: controls.Intensity,
            red: controls.Red,
            green: controls.Green,
            blue: controls.Blue,
            zoom: controls.Zoom,
          },
        ],
      ]),
      library,
      (controls.ShowTimeMs ?? frame.published_ms) / 1000,
      false,
      frame,
    );
    const edges: number[] = [];
    for (let i = 3; i < cycle.length; i += 3) {
      if (!cycle[i - 1] && !cycle[i + 2]) edges.push(i - 3, i);
    }
    assert.ok(edges.length);
    const ray = new Vector3();
    let index = 0;
    for (const mesh of [
      ...(data.calibrated ? [data.calibrated.mesh] : []),
      ...data.patterns.values(),
      ...Array.from(data.layers.values(), (entry) => entry.mesh),
    ]) {
      if (!mesh.visible) continue;
      mesh.updateMatrix();
      const positions = mesh.geometry.getAttribute("position");
      for (let i = 0; i < positions.count; i++) {
        if (i % 3 === 0) continue;
        // X points left in the model. A 30° maximum half-angle gives a
        // diagonal unit-depth ray length of sqrt(1 + 2 tan²(30°)).
        const radius = positions.getZ(i) * (zone ? 1 : Math.sqrt(5 / 3));
        ray
          .fromBufferAttribute(positions, i)
          .applyMatrix4(mesh.matrix)
          .applyQuaternion(data.sweep.quaternion);
        const offset = edges[index++];
        assert.ok(Math.abs(cycle[offset] + ray.x / radius) < 1e-6);
        assert.ok(Math.abs(cycle[offset + 1] - ray.y / radius) < 1e-6);
      }
    }
    assert.equal(index, edges.length);
    return cycle;
  } finally {
    disposeFixtureWithRenderer({ ...fixture, rendererType: "virtual-laser" });
  }
}

/** The scanner and renderer must agree on every edge, including cuts introduced by masks. */
test("calibrated masks and 3D exclusions share scan geometry with the virtual DAC", async () => {
  const { VirtualLaserDac } = await loadWasmBridge();
  const frame = publication({ ScanX: 0.5, ScanY: 0.5, ScanRotation: 0 });
  const zone = {
    ...defaultZone(),
    width: 0.9,
    height: 0.75,
    flipX: true,
    masks: [{ minX: -0.1, maxX: 0.1, minY: -1, maxY: 1 }],
    exclusions: [{ minX: 0.5, maxX: 0.6, minY: -1, maxY: 1, minZ: 2, maxZ: 3 }],
  };
  frame.configurations = { [uid]: { ...calibrationFor(uid), zone } };
  const samples = comparePreview(frame);
  const dac = new VirtualLaserDac(100);
  try {
    assert.equal(dac.submit(100, 101, samples), samples.length / 3);
    dac.blackout();
    assert.equal(dac.fault_reason(), "Blackout");
    assert.equal(dac.submit(120, 121, samples), -1);
  } finally {
    dac.free();
  }
});

/** Restored history cannot silently reassign a claimed endpoint or skip a revision. */
test("binding history validates each revision in sequence", () => {
  const a = {
    ...calibrationFor(uid),
    binding: "Main",
    revision: 1,
    at: new Date().toISOString(),
  };
  const b = { ...a, uid: pattern, revision: 2, binding: "main" };
  assert.throws(() => validateHistory([a, b]), /already assigned/);
  assert.throws(() => validateHistory([b]), /revision/);
  assert.equal(validateHistory([a, { ...b, uid }]).length, 2);
});

/** All built-in shapes preserve their blanked gaps and fit the virtual zone. */
test("virtual DAC accepts every projected preview shape unchanged", async () => {
  const { VirtualLaserDac } = await loadWasmBridge();
  const dac = new VirtualLaserDac(100);
  try {
    for (const [i, Pattern] of [0, 0.2, 0.4, 0.5, 0.7, 1].entries()) {
      const now = 100 + i * 40;
      const samples = comparePreview(publication({ Pattern }, now));
      assert.equal(dac.submit(now, now, samples), samples.length / 3);
    }
  } finally {
    dac.free();
  }
});

/** A seek, hold or loop returns the identical independent scans despite ongoing publications. */
test("show time controls geometry independently of the watchdog clock", async () => {
  await loadWasmBridge();
  const layer = { LayerMode: 1, ShowTimeMs: 1550 };
  const initial = comparePreview(publication(layer, 1800));
  assert.deepEqual(comparePreview(publication(layer, 2400)), initial);
  assert.notDeepEqual(
    comparePreview(publication({ ...layer, ShowTimeMs: 2600 }, 3400)),
    initial,
  );
  assert.deepEqual(comparePreview(publication(layer, 5000)), initial);
});

/** Rotation depends on the frame timestamp. Replaying a publication cannot extend its lifetime. */
test("rotating layers agree with the preview and latch expiry at source age", async () => {
  const { VirtualLaserDac } = await loadWasmBridge();
  const controls = { LayerMode: 1, Zoom: 0.3 };
  const start = comparePreview(publication(controls, 100));
  const later = comparePreview(publication(controls, 350));
  assert.notDeepEqual(start, later);
  const dac = new VirtualLaserDac(100);
  try {
    assert.equal(dac.submit(100, 110, start), start.length / 3);
    assert.equal(dac.submit(350, 360, later), later.length / 3);
    assert.equal(dac.submit(350, 400, later), -1);
    assert.equal(dac.poll(849.9), true);
    assert.equal(dac.poll(850), false);
    assert.equal(dac.submit(860, 860, later), -1);
  } finally {
    dac.free();
  }
});
