// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { persistentAtom } from "@nanostores/persistent";
import type { WritableAtom } from "nanostores";
import { atom } from "nanostores";
import {
  DEFAULT_VISUALIZER_LOOK,
  sanitizeVisualizerLook,
  type VisualizerLook,
} from "../rendering/look";
import type { VisualizerCameraRotationMode } from "../rendering/renderers/renderer-api";

const STORAGE_KEY = "nightfall-visualizer-settings";

type VisualizerSettings = {
  highlightSelection: boolean;
  snapPointsEnabled: boolean;
  darkness: number;
  look: VisualizerLook;
  cameraRotationMode: VisualizerCameraRotationMode;
  showOrbitTargetIndicator: boolean;
};

const DEFAULT_SETTINGS: VisualizerSettings = {
  highlightSelection: true,
  snapPointsEnabled: false,
  darkness: 10,
  look: DEFAULT_VISUALIZER_LOOK,
  cameraRotationMode: "camera-locked",
  showOrbitTargetIndicator: false,
};

/**
 * Returns whether a stored value is a supported camera rotation mode.
 */
function isVisualizerCameraRotationMode(
  value: unknown,
): value is VisualizerCameraRotationMode {
  return value === "camera-locked" || value === "center-locked";
}

/**
 * Merges persisted visualizer settings with current defaults and drops invalid fields.
 */
function sanitizeVisualizerSettings(value: unknown): VisualizerSettings {
  if (value === null || typeof value !== "object") {
    return DEFAULT_SETTINGS;
  }

  const parsed = value as Partial<VisualizerSettings>;
  return {
    darkness:
      typeof parsed.darkness === "number" && Number.isFinite(parsed.darkness)
        ? Math.max(0, Math.min(100, parsed.darkness))
        : DEFAULT_SETTINGS.darkness,
    look: sanitizeVisualizerLook(parsed.look),
    highlightSelection:
      typeof parsed.highlightSelection === "boolean"
        ? parsed.highlightSelection
        : DEFAULT_SETTINGS.highlightSelection,
    snapPointsEnabled:
      typeof parsed.snapPointsEnabled === "boolean"
        ? parsed.snapPointsEnabled
        : DEFAULT_SETTINGS.snapPointsEnabled,
    cameraRotationMode: isVisualizerCameraRotationMode(
      parsed.cameraRotationMode,
    )
      ? parsed.cameraRotationMode
      : DEFAULT_SETTINGS.cameraRotationMode,
    showOrbitTargetIndicator:
      typeof parsed.showOrbitTargetIndicator === "boolean"
        ? parsed.showOrbitTargetIndicator
        : DEFAULT_SETTINGS.showOrbitTargetIndicator,
  };
}

/**
 * Decodes persisted visualizer settings from localStorage.
 */
function decodeVisualizerSettings(value: string): VisualizerSettings {
  try {
    return sanitizeVisualizerSettings(JSON.parse(value));
  } catch {
    return DEFAULT_SETTINGS;
  }
}

const visualizerSettings = persistentAtom<VisualizerSettings>(
  STORAGE_KEY,
  DEFAULT_SETTINGS,
  {
    decode: decodeVisualizerSettings,
    encode: JSON.stringify,
  },
);

const initialSettings = visualizerSettings.get();
export const visualizerDarkness = atom(initialSettings.darkness);
/** Exposure, haze and bloom of the visualizer image. */
export const visualizerLook = atom<VisualizerLook>(initialSettings.look);

export const visualizerHighlightSelection = atom<boolean>(
  initialSettings.highlightSelection,
);
export const visualizerSnapPointsEnabled = atom<boolean>(
  initialSettings.snapPointsEnabled,
);
export const visualizerCameraRotationMode = atom<VisualizerCameraRotationMode>(
  initialSettings.cameraRotationMode,
);
export const visualizerShowOrbitTargetIndicator = atom<boolean>(
  initialSettings.showOrbitTargetIndicator,
);

let applyingPersistedSettings = false;

/** Returns whether two looks hold the same values, so an unchanged look is not re-applied. */
function sameLook(a: VisualizerLook, b: VisualizerLook): boolean {
  return (
    a.exposureEv === b.exposureEv &&
    a.haze === b.haze &&
    a.hazeVariation === b.hazeVariation &&
    a.bloom === b.bloom
  );
}

/**
 * Updates a field in the persisted visualizer settings object.
 */
function updateVisualizerSetting<Key extends keyof VisualizerSettings>(
  key: Key,
  value: VisualizerSettings[Key],
): void {
  if (applyingPersistedSettings) {
    return;
  }

  visualizerSettings.set({
    ...visualizerSettings.get(),
    [key]: value,
  });
}

/**
 * Keeps an exported field atom synchronized with the persisted settings atom.
 */
function syncVisualizerSetting<Key extends keyof VisualizerSettings>(
  key: Key,
  store: WritableAtom<VisualizerSettings[Key]>,
): void {
  store.listen((value) => {
    updateVisualizerSetting(key, value as VisualizerSettings[Key]);
  });
}

syncVisualizerSetting("highlightSelection", visualizerHighlightSelection);
syncVisualizerSetting("snapPointsEnabled", visualizerSnapPointsEnabled);
syncVisualizerSetting("darkness", visualizerDarkness);
syncVisualizerSetting("look", visualizerLook);
syncVisualizerSetting("cameraRotationMode", visualizerCameraRotationMode);
syncVisualizerSetting(
  "showOrbitTargetIndicator",
  visualizerShowOrbitTargetIndicator,
);

visualizerSettings.listen((settings) => {
  applyingPersistedSettings = true;
  if (visualizerDarkness.get() !== settings.darkness)
    visualizerDarkness.set(settings.darkness);
  if (!sameLook(visualizerLook.get(), settings.look))
    visualizerLook.set(settings.look);
  if (visualizerHighlightSelection.get() !== settings.highlightSelection) {
    visualizerHighlightSelection.set(settings.highlightSelection);
  }
  if (visualizerSnapPointsEnabled.get() !== settings.snapPointsEnabled) {
    visualizerSnapPointsEnabled.set(settings.snapPointsEnabled);
  }
  if (visualizerCameraRotationMode.get() !== settings.cameraRotationMode) {
    visualizerCameraRotationMode.set(settings.cameraRotationMode);
  }
  if (
    visualizerShowOrbitTargetIndicator.get() !==
    settings.showOrbitTargetIndicator
  ) {
    visualizerShowOrbitTargetIndicator.set(settings.showOrbitTargetIndicator);
  }
  applyingPersistedSettings = false;
});
