// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Interpretation of GDTF physical values for color and optics.
 *
 * The engine fixes up every profile when it is patched, so each attribute
 * states its physical values on one scale: hue in degrees, HSB and CIE
 * brightness and saturation in percent, color components and CIE
 * chromaticity 0-1, color temperature in Kelvin, strobes in hertz, a plain
 * shutter's transmission and an iris's aperture 0-1. This module reads those
 * values as they stand. One {@link PhysicalState} collects an element's
 * channels; the visualizer then applies it to the element's color, intensity
 * and beam.
 */

import {
  cieChromaticityToFullBrightnessRgb,
  hsvToRgb,
} from "../../../lib/color-path-preview";
import { OpticalFunctionKind, PhysicalUnit } from "../../../types";
import type { EvaluatedChannel } from "./channel-evaluation";

/** Color temperature a white source is assumed to have, in Kelvin. */
const NATIVE_KELVIN = 6500;
/** Lowest strobe frequency rendered, in hertz. */
const MIN_STROBE_HZ = 0.1;
/** GDTF strobe attributes: `ShutterNStrobe` and its pulse, random and effect variants. */
export const STROBE_ATTRIBUTE = /^Shutter\d+Strobe/;
/** Smallest iris aperture rendered, as a fraction of the open beam. */
const MIN_IRIS_APERTURE = 0.05;

/** Physical color and optics values collected from one element's channels. */
export interface PhysicalState {
  /** Color temperature the beam is corrected to, in Kelvin. */
  kelvin?: number;
  /** HSB hue in degrees. */
  hue?: number;
  /** HSB saturation 0-1. */
  saturation?: number;
  /** HSB brightness 0-1. */
  hsbBrightness?: number;
  /** CIE chromaticity x. */
  cieX?: number;
  /** CIE chromaticity y. */
  cieY?: number;
  /** CIE brightness 0-1. */
  cieBrightness?: number;
  /** Subtractive cyan 0-1. */
  cyan: number;
  /** Subtractive magenta 0-1. */
  magenta: number;
  /** Subtractive yellow 0-1. */
  yellow: number;
  /** Whether any subtractive CMY channel was collected, even one resting open at 0. */
  hasSubtractive: boolean;
  /** Fraction of light the shutter passes. */
  transmission: number;
  /** Strobe frequency in hertz, when a strobe function states it. */
  strobeHz?: number;
  /** Iris aperture as a fraction of the open beam. */
  iris?: number;
  /** Beam angle from the zoom function, in degrees. */
  zoomDegrees?: number;
  /** Frost amount 0-1 from any frost function. */
  frost?: number;
}

/** Resets a state for reuse in the render loop. */
export function resetPhysicalState(state: PhysicalState): PhysicalState {
  state.kelvin = undefined;
  state.hue = undefined;
  state.saturation = undefined;
  state.hsbBrightness = undefined;
  state.cieX = undefined;
  state.cieY = undefined;
  state.cieBrightness = undefined;
  state.cyan = 0;
  state.magenta = 0;
  state.yellow = 0;
  state.hasSubtractive = false;
  state.transmission = 1;
  state.strobeHz = undefined;
  state.iris = undefined;
  state.zoomDegrees = undefined;
  state.frost = undefined;
  return state;
}

/**
 * Returns a 0-1 amount (brightness, filter density) from a function's
 * physical value, which states a percentage for functions in percent and a
 * 0-1 amount otherwise.
 *
 * The physical value follows the authored direction and offset, so a
 * function from 25% to 100% starts at a quarter and one from full to no
 * filtering starts full. When relations changed the channel's level, the
 * function's range is evaluated at that level instead, as the fixture would
 * evaluate the DMX value the relation produces. A function without a
 * physical range falls back to the channel's level.
 */
function physicalAmount(channel: EvaluatedChannel): number {
  const fn = channel.function;
  if (!fn || fn.physical_from === fn.physical_to) return channel.level;
  const physical =
    channel.level !== channel.fraction
      ? fn.physical_from + (fn.physical_to - fn.physical_from) * channel.level
      : channel.physical;
  const amount =
    fn.physical_unit === PhysicalUnit.Percent ? physical / 100 : physical;
  return Math.min(1, Math.max(0, amount));
}

/**
 * Adds one evaluated channel to the element's physical state. Returns true
 * when the channel's function is a color or optics attribute handled here,
 * so the caller does not also treat it by attribute name.
 */
export function collectPhysical(
  state: PhysicalState,
  channel: EvaluatedChannel,
): boolean {
  const attribute = channel.function?.attribute;
  if (!attribute) return false;
  const physical = channel.physical;
  switch (attribute) {
    case "CTO":
    case "CTC":
    case "CTB":
    case "CCT":
      state.kelvin = physical;
      return true;
    case "HSB_Hue":
      state.hue = physical;
      return true;
    case "HSB_Saturation":
      state.saturation = physical / 100;
      return true;
    case "HSB_Brightness":
      state.hsbBrightness = physicalAmount(channel);
      return true;
    case "CIE_X":
      state.cieX = physical;
      return true;
    case "CIE_Y":
      state.cieY = physical;
      return true;
    case "CIE_Brightness":
      state.cieBrightness = physicalAmount(channel);
      return true;
    case "ColorSub_C":
      state.hasSubtractive = true;
      state.cyan = physicalAmount(channel);
      return true;
    case "ColorSub_M":
      state.hasSubtractive = true;
      state.magenta = physicalAmount(channel);
      return true;
    case "ColorSub_Y":
      state.hasSubtractive = true;
      state.yellow = physicalAmount(channel);
      return true;
    case "Iris":
      state.iris = Math.min(1, Math.max(MIN_IRIS_APERTURE, physical));
      return true;
    case "Zoom":
      if (channel.function?.optical?.kind === OpticalFunctionKind.Zoom)
        state.zoomDegrees = physical;
      return false;
  }
  if (/^Frost\d*$/.test(attribute)) {
    state.frost = Math.max(state.frost ?? 0, channel.level);
    return false;
  }
  if (/^Shutter\d+$/.test(attribute)) {
    state.transmission *= Math.min(1, Math.max(0, physical));
    return false;
  }
  if (STROBE_ATTRIBUTE.test(attribute) && physical > 0) {
    state.strobeHz = Math.max(MIN_STROBE_HZ, physical);
  }
  return false;
}

/** Display RGB of Planckian color temperatures, keyed by 10 K steps. */
const kelvinColors = new Map<number, readonly [number, number, number]>();

/**
 * Returns the full-brightness display color of a black body at `kelvin`,
 * from the Kim et al. cubic approximation of the Planckian locus
 * (1667-25000 K).
 */
export function kelvinToRgb(kelvin: number): readonly [number, number, number] {
  const key = Math.round(Math.min(25000, Math.max(1667, kelvin)) / 10) * 10;
  let cached = kelvinColors.get(key);
  if (!cached) {
    const t = key;
    const x =
      t <= 4000
        ? -0.2661239e9 / t ** 3 -
          0.234358e6 / t ** 2 +
          0.8776956e3 / t +
          0.17991
        : -3.0258469e9 / t ** 3 +
          2.1070379e6 / t ** 2 +
          0.2226347e3 / t +
          0.24039;
    const y =
      t <= 2222
        ? -1.1063814 * x ** 3 - 1.3481102 * x ** 2 + 2.18555832 * x - 0.20219683
        : t <= 4000
          ? -0.9549476 * x ** 3 -
            1.37418593 * x ** 2 +
            2.09137015 * x -
            0.16748867
          : 3.081758 * x ** 3 -
            5.8733867 * x ** 2 +
            3.75112997 * x -
            0.37001483;
    const rgb = cieChromaticityToFullBrightnessRgb({ x, y });
    cached = [rgb.red, rgb.green, rgb.blue];
    kelvinColors.set(key, cached);
  }
  return cached;
}

/** An RGB color being built for one element, components 0-1. */
export interface MutableRgb {
  red: number;
  green: number;
  blue: number;
}

/**
 * Applies a physical state's color semantics to an element's color.
 *
 * HSB or CIE channels define the source color outright (scaled by their
 * brightness); a color temperature correction and subtractive CMY then
 * filter it. The correction is relative to a white source, so a beam at its
 * native temperature is unchanged.
 */
export function applyPhysicalColor(
  state: PhysicalState,
  color: MutableRgb,
): void {
  if (state.hue !== undefined || state.saturation !== undefined) {
    const rgb = hsvToRgb({
      hue: state.hue ?? 0,
      saturation: state.saturation ?? 0,
      value: state.hsbBrightness ?? 1,
    });
    color.red = rgb.red;
    color.green = rgb.green;
    color.blue = rgb.blue;
  } else if (state.cieX !== undefined && state.cieY !== undefined) {
    const rgb = cieChromaticityToFullBrightnessRgb({
      x: state.cieX,
      y: state.cieY,
    });
    const brightness = state.cieBrightness ?? 1;
    color.red = rgb.red * brightness;
    color.green = rgb.green * brightness;
    color.blue = rgb.blue * brightness;
  }
  if (state.kelvin !== undefined) {
    const [red, green, blue] = kelvinToRgb(state.kelvin);
    const [nativeRed, nativeGreen, nativeBlue] = kelvinToRgb(NATIVE_KELVIN);
    const r = red / nativeRed;
    const g = green / nativeGreen;
    const b = blue / nativeBlue;
    const peak = Math.max(r, g, b);
    color.red *= r / peak;
    color.green *= g / peak;
    color.blue *= b / peak;
  }
  color.red *= 1 - state.cyan;
  color.green *= 1 - state.magenta;
  color.blue *= 1 - state.yellow;
}

/**
 * Returns true when the state defines the source color itself (HSB or CIE),
 * so an element without additive channels is still lit in that color.
 */
export function definesSourceColor(state: PhysicalState): boolean {
  return (
    state.hue !== undefined ||
    state.saturation !== undefined ||
    (state.cieX !== undefined && state.cieY !== undefined)
  );
}
