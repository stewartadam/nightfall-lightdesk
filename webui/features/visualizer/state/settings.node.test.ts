// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import { afterEach, before, test } from "node:test";
import {
  cleanTestStorage,
  getTestStorage,
  setTestStorageKey,
  useTestStorageEngine,
} from "@nanostores/persistent";

const STORAGE_KEY = "nightfall-visualizer-settings";

let importCounter = 0;

before(() => {
  useTestStorageEngine();
});

afterEach(() => {
  cleanTestStorage();
});

/**
 * Imports a fresh copy of the visualizer settings module for each persistence scenario.
 */
async function importVisualizerSettings() {
  importCounter += 1;
  return import(`./settings.js?case=${importCounter}`);
}

test("visualizer settings hydrate valid persisted values and default invalid fields", async () => {
  setTestStorageKey(
    STORAGE_KEY,
    JSON.stringify({
      cameraRotationMode: "center-locked",
      highlightSelection: false,
      qualityPreset: "ultra",
      darkness: 500,
      showOrbitTargetIndicator: true,
      snapPointsEnabled: true,
    }),
  );

  const settings = await importVisualizerSettings();

  assert.equal(settings.visualizerCameraRotationMode.get(), "center-locked");
  assert.equal(settings.visualizerHighlightSelection.get(), false);
  assert.equal(settings.visualizerQualityPreset.get(), "medium");
  assert.equal(settings.visualizerDarkness.get(), 100);
  assert.equal(settings.visualizerShowOrbitTargetIndicator.get(), true);
  assert.equal(settings.visualizerSnapPointsEnabled.get(), true);
});

/** A diagnostic quality override drives rendering without being saved, and survives persisted preset changes such as startup or cross-tab settings sync. */
test("visualizer quality override applies without persisting", async () => {
  const settings = await importVisualizerSettings();

  settings.visualizerQualityOverride.set("low");
  assert.equal(settings.visualizerEffectiveQuality.get(), "low");
  assert.equal(settings.visualizerQualityPreset.get(), "medium");
  assert.notEqual(
    JSON.parse(getTestStorage()[STORAGE_KEY] ?? "{}").qualityPreset,
    "low",
  );

  settings.visualizerQualityPreset.set("high");
  assert.equal(settings.visualizerQualityOverride.get(), "low");
  assert.equal(settings.visualizerEffectiveQuality.get(), "low");
  assert.equal(JSON.parse(getTestStorage()[STORAGE_KEY]).qualityPreset, "high");
});

test("visualizer setting atoms persist updates into the legacy storage key", async () => {
  const settings = await importVisualizerSettings();

  settings.visualizerQualityPreset.set("high");
  settings.visualizerDarkness.set(25);
  settings.visualizerLaserPersistence.set(true);
  settings.visualizerSnapPointsEnabled.set(true);

  const stored = JSON.parse(getTestStorage()[STORAGE_KEY]);

  assert.equal(stored.qualityPreset, "high");
  assert.equal(stored.darkness, 25);
  assert.equal(stored.laserPersistence, true);
  assert.equal(stored.snapPointsEnabled, true);
  assert.equal(stored.highlightSelection, true);
});
