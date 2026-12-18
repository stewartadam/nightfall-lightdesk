// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Test support: color functions as the engine's profile fix-ups leave them.
 *
 * The engine gives every patched color parameter a GDTF function, and every
 * additive function an emitter color (`crates/fixture-model/src/profile_fixups.rs`).
 * Visualizer tests build elements by hand, so they apply the same color
 * fix-ups here before rendering, rather than relying on render-side guesses.
 */

import type {
  CieColor,
  FixtureElement,
  ParameterFunction,
  ParameterMetadata,
} from "../../../types";
import { DmxValueResolution, PhysicalUnit } from "../../../types";

/** Highest DMX value of each parameter resolution. */
const DMX_MAX: Record<DmxValueResolution, number> = {
  [DmxValueResolution.Coarse]: 0xff,
  [DmxValueResolution.Fine]: 0xffff,
  [DmxValueResolution.UltraFine]: 0xffffff,
  [DmxValueResolution.Uber]: 0xffffffff,
};

/** GDTF attribute and color of each Nightfall color attribute, from GDTF's attribute list. */
const COLOR_ATTRIBUTES: Record<string, [string, CieColor | undefined]> = {
  Red: ["ColorAdd_R", { x: 0.64, y: 0.33, Y: 21.3 }],
  Green: ["ColorAdd_G", { x: 0.3, y: 0.6, Y: 71.5 }],
  Blue: ["ColorAdd_B", { x: 0.15, y: 0.06, Y: 7.2 }],
  Amber: ["ColorAdd_RY", { x: 0.477, y: 0.46, Y: 57 }],
  White: ["ColorAdd_W", { x: 0.313, y: 0.329, Y: 100 }],
  WarmWhite: ["ColorAdd_WW", { x: 0.319, y: 0.34, Y: 99.3 }],
  CoolWhite: ["ColorAdd_CW", { x: 0.306, y: 0.329, Y: 97.9 }],
  UV: ["ColorAdd_UV", { x: 0.176, y: 0.005, Y: 0.6 }],
  Cyan: ["ColorSub_C", undefined],
  Magenta: ["ColorSub_M", undefined],
  Yellow: ["ColorSub_Y", undefined],
};

/** Cyan, magenta and yellow on an element that also mixes red, green or blue are LEDs. */
const ADDITIVE_CMY: Record<string, [string, CieColor]> = {
  Cyan: ["ColorAdd_C", { x: 0.225, y: 0.329, Y: 78.7 }],
  Magenta: ["ColorAdd_M", { x: 0.321, y: 0.154, Y: 28.5 }],
  Yellow: ["ColorAdd_Y", { x: 0.419, y: 0.505, Y: 92.8 }],
};

/** Attributes whose presence makes an element's cyan, magenta and yellow additive. */
const ADDITIVE_PRIMARIES = new Set(["Red", "Green", "Blue"]);

/** Primaries that GDTF's indirect `ColorRGB_*` functions ask the fixture to mix. */
const INDIRECT_PRIMARIES: Record<string, string> = {
  ColorRGB_Red: "Red",
  ColorRGB_Green: "Green",
  ColorRGB_Blue: "Blue",
};

/** Emitter colors of GDTF additive attributes, keyed by attribute name. */
const EMITTER_COLORS = new Map<string, CieColor>([
  ...Object.values(COLOR_ATTRIBUTES).flatMap(([name, color]) =>
    color ? [[name, color] as const] : [],
  ),
  ...Object.values(ADDITIVE_CMY),
  ...Object.entries(INDIRECT_PRIMARIES).flatMap(([name, primary]) => {
    const color = COLOR_ATTRIBUTES[primary][1];
    return color ? [[name, color] as const] : [];
  }),
]);

/** Returns the emitter color a fixed-up function of a GDTF attribute carries. */
export function emitterColorOf(attribute: string): CieColor | undefined {
  return EMITTER_COLORS.get(attribute);
}

/**
 * Returns a parameter with its color functions fixed up: a color without
 * functions gets one over its whole DMX range, and additive functions
 * without an emitter color get their attribute's color. Cyan, magenta and
 * yellow are additive when `additive` is set, as on an element that also
 * mixes red, green or blue.
 */
function fixUpParameter(
  parameter: ParameterMetadata,
  additive: boolean,
): ParameterMetadata {
  const type = parameter.attribute.type;
  const color =
    (additive ? ADDITIVE_CMY[type] : undefined) ?? COLOR_ATTRIBUTES[type];
  let functions: ParameterFunction[] = parameter.functions ?? [];
  if (functions.length === 0 && color) {
    functions = [
      {
        name: color[0],
        attribute: color[0],
        dmx_from: 0,
        dmx_to: DMX_MAX[parameter.resolution],
        physical_from: 0,
        physical_to: 1,
        physical_unit: PhysicalUnit.ColorComponent,
      },
    ];
  }
  functions = functions.map((fn) =>
    fn.emitter_color || !EMITTER_COLORS.has(fn.attribute)
      ? fn
      : { ...fn, emitter_color: EMITTER_COLORS.get(fn.attribute) },
  );
  return functions.length > 0 ? { ...parameter, functions } : parameter;
}

/** Returns elements with their color parameters fixed up as the engine would on patch. */
export function fixedUp(elements: FixtureElement[]): FixtureElement[] {
  return elements.map((element) => {
    const additive = element.parameters.some((parameter) =>
      ADDITIVE_PRIMARIES.has(parameter.attribute.type),
    );
    return {
      ...element,
      parameters: element.parameters.map((parameter) =>
        fixUpParameter(parameter, additive),
      ),
    };
  });
}

/** Returns one element with its color parameters fixed up as the engine would on patch. */
export function fixedUpElement(element: FixtureElement): FixtureElement {
  return fixedUp([element])[0];
}
