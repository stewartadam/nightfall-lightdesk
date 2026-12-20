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
      darkness: 500,
      look: { exposureEv: 1.5, haze: 9, bloom: "bright" },
      showOrbitTargetIndicator: true,
      snapPointsEnabled: true,
    }),
  );

  const settings = await importVisualizerSettings();

  assert.equal(settings.visualizerCameraRotationMode.get(), "center-locked");
  assert.equal(settings.visualizerHighlightSelection.get(), false);
  assert.equal(settings.visualizerDarkness.get(), 100);
  assert.deepEqual(settings.visualizerLook.get(), {
    exposureEv: 1.5,
    haze: 2,
    hazeVariation: 0.5,
    bloom: 1,
  });
  assert.equal(settings.visualizerShowOrbitTargetIndicator.get(), true);
  assert.equal(settings.visualizerSnapPointsEnabled.get(), true);
});

test("visualizer setting atoms persist updates into the legacy storage key", async () => {
  const settings = await importVisualizerSettings();

  settings.visualizerDarkness.set(25);
  settings.visualizerLook.set({
    exposureEv: -1,
    haze: 0.5,
    hazeVariation: 0.2,
    bloom: 1.5,
  });
  settings.visualizerSnapPointsEnabled.set(true);

  const stored = JSON.parse(getTestStorage()[STORAGE_KEY]);

  assert.equal(stored.darkness, 25);
  assert.deepEqual(stored.look, {
    exposureEv: -1,
    haze: 0.5,
    hazeVariation: 0.2,
    bloom: 1.5,
  });
  assert.equal(stored.snapPointsEnabled, true);
  assert.equal(stored.highlightSelection, true);
});
