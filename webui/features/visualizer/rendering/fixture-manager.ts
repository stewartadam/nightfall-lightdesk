// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Fixture management for Visualizer.
 * Handles fixture lifecycle (add/remove/update) and synchronization with stores.
 */

import type { Scene } from "three/webgpu";
import { createLogger } from "../../../lib/logger";
import { buildGeometrySignature } from "../model/geometry-signature";
import type { FixtureInstance, RenderableFixture } from "../model/types";
import {
  buildGeometryTree,
  disposeFixtureInstance,
  gdtfPlacementQuaternion,
} from "./geometry-builder";
import { SCENE_RENDER_PROFILE } from "./render-profile";

const log = createLogger("visualizer:fixture-manager");

/**
 * FixtureManager handles the lifecycle of fixture instances in the Three.js scene.
 * It synchronizes reactive fixture data from stores with Three.js objects.
 */
export class FixtureManager {
  private fixtureInstances: Map<string, FixtureInstance> = new Map();
  /** Maps fixture UID -> element label -> element index (0-based) */
  private elementLabelMaps: Map<string, Map<string, number>> = new Map();

  /** Builds fixtures into the visualizer `scene`. */
  constructor(private readonly scene: Scene) {}

  /**
   * Synchronize fixtures in the scene with the provided fixture data.
   * Adds new fixtures, removes deleted ones, and updates existing ones.
   *
   * Only fixtures whose profile carries GDTF geometry are drawn. A fixture whose geometry
   * disappears or whose photometry changes is rebuilt, and one whose geometry arrives later is
   * added on that sync.
   */
  syncFixtures(fixtures: readonly RenderableFixture[]): void {
    const startMs = performance.now();
    const existingBefore = this.fixtureInstances.size;
    let removedCount = 0;
    let addedCount = 0;
    let rebuiltWithGeometryCount = 0;
    let transformUpdateCount = 0;

    const currentUids = new Set(fixtures.map((f) => f.uid));

    // Remove fixtures that no longer exist
    for (const [uid, _instance] of this.fixtureInstances) {
      if (!currentUids.has(uid)) {
        this.removeFixture(uid);
        removedCount += 1;
      }
    }

    // Add or update fixtures
    for (const fixture of fixtures) {
      const existing = this.fixtureInstances.get(fixture.uid);

      if (!existing) {
        // Add new fixture (with or without GDTF geometry)
        this.addFixture(fixture);
        addedCount += 1;
      } else {
        const physicalChanged =
          existing.physicalSignature !== fixture.physicalSignature;

        if (
          !fixture.geometry ||
          physicalChanged ||
          existing.geometrySignature !== buildGeometrySignature(fixture)
        ) {
          log.debug(
            `Re-creating fixture ${fixture.uid} after its rendering definition changed`,
          );
          this.removeFixture(fixture.uid);
          this.addFixture(fixture);
          rebuiltWithGeometryCount += 1;
        } else {
          // Update existing fixture position/rotation
          this.updateFixtureTransform(fixture);
          transformUpdateCount += 1;
        }
      }
    }

    const totalMs = performance.now() - startMs;
    log.trace(
      `syncFixtures fixtures=${fixtures.length} existingBefore=${existingBefore} existingAfter=${this.fixtureInstances.size} removed=${removedCount} added=${addedCount} rebuiltWithGeometry=${rebuiltWithGeometryCount} transformUpdates=${transformUpdateCount} totalMs=${totalMs.toFixed(2)}`,
    );
  }

  /**
   * Add a new fixture to the scene.
   */
  private addFixture(fixture: RenderableFixture): void {
    // A profile without geometry has nothing to draw; syncing again adds it once geometry arrives.
    if (!fixture.geometry) return;

    const instance = buildGeometryTree(
      fixture.uid,
      fixture.geometry,
      fixture.elements,
      SCENE_RENDER_PROFILE.emitterDisplayGain,
    );
    instance.elementLabels = fixture.elements.map((element) => element.label);
    instance.physicalSignature = fixture.physicalSignature;
    instance.geometrySignature = buildGeometrySignature(fixture);

    // Apply fixture placement transform
    this.applyPlacement(instance, fixture);

    // Build element label -> index map for DMX lookups
    const labelMap = new Map<string, number>();
    fixture.elements.forEach((element, index) => {
      labelMap.set(element.label, index);
    });
    this.elementLabelMaps.set(fixture.uid, labelMap);

    this.scene.add(instance.group);
    this.fixtureInstances.set(fixture.uid, instance);
  }

  /**
   * Remove a fixture from the scene.
   */
  private removeFixture(uid: string): void {
    const instance = this.fixtureInstances.get(uid);
    if (!instance) return;

    this.scene.remove(instance.group);
    disposeFixtureInstance(instance);
    this.fixtureInstances.delete(uid);
    this.elementLabelMaps.delete(uid);

    log.debug(`Removed fixture ${uid}`);
  }

  /**
   * Update the transform of an existing fixture.
   */
  private updateFixtureTransform(fixture: RenderableFixture): void {
    const instance = this.fixtureInstances.get(fixture.uid);
    if (!instance) return;

    this.applyPlacement(instance, fixture);
  }

  /**
   * Apply FixturePlacement position and rotation to a fixture instance.
   * Position is in meters, rotation is in degrees (Euler angles). The geometry tree is built
   * in GDTF coordinate space (Z-up), so the placement rotation also converts it to Three.js
   * space (Y-up).
   */
  private applyPlacement(
    instance: FixtureInstance,
    fixture: RenderableFixture,
  ): void {
    const { position, rotation } = fixture;

    // Set position (already in meters)
    instance.group.position.set(position.x, position.y, position.z);
    instance.group.quaternion.copy(gdtfPlacementQuaternion(rotation));
  }

  /**
   * Get a fixture instance by UID.
   */
  getFixtureInstance(uid: string): FixtureInstance | undefined {
    return this.fixtureInstances.get(uid);
  }

  /**
   * Update a fixture position directly on its group transform.
   * Used for interactive drag previews before backend placement sync.
   */
  setFixturePosition(
    uid: string,
    position: { x: number; y: number; z: number },
  ): boolean {
    const instance = this.fixtureInstances.get(uid);
    if (!instance) {
      log.trace(`setFixturePosition uid=${uid} updated=false reason=missing`);
      return false;
    }
    instance.group.position.set(position.x, position.y, position.z);
    log.trace(
      `setFixturePosition uid=${uid} updated=true x=${position.x.toFixed(3)} y=${position.y.toFixed(3)} z=${position.z.toFixed(3)}`,
    );
    return true;
  }

  /**
   * Update fixture rotation directly on its group transform.
   * Rotation values are in degrees.
   */
  setFixtureRotation(
    uid: string,
    rotation: { x: number; y: number; z: number },
  ): boolean {
    const instance = this.fixtureInstances.get(uid);
    if (!instance) {
      log.trace(`setFixtureRotation uid=${uid} updated=false reason=missing`);
      return false;
    }
    instance.group.quaternion.copy(gdtfPlacementQuaternion(rotation));
    log.trace(
      `setFixtureRotation uid=${uid} updated=true x=${rotation.x.toFixed(3)} y=${rotation.y.toFixed(3)} z=${rotation.z.toFixed(3)}`,
    );
    return true;
  }

  /**
   * Get all fixture instances.
   */
  getAllFixtureInstances(): Map<string, FixtureInstance> {
    return this.fixtureInstances;
  }

  /**
   * Get element label map for a fixture.
   * Used for DMX element-to-emitter mapping.
   */
  getElementLabelMap(uid: string): Map<string, number> | undefined {
    return this.elementLabelMaps.get(uid);
  }

  /**
   * Dispose all resources.
   */
  dispose(): void {
    for (const [uid] of this.fixtureInstances) {
      this.removeFixture(uid);
    }
  }
}
