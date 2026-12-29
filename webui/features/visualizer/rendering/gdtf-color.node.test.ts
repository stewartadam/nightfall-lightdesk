// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/** Tests for rendering GDTF emitter colors and color wheel slots. */

import assert from "node:assert/strict";
import test, { before } from "node:test";
import { cieChromaticityToFullBrightnessRgb } from "../../../lib/color-path-preview";
import {
  type Attribute,
  DmxValueResolution,
  type FixtureElement,
  type FixtureGeometry,
  type GeometryNode,
  GeometryType,
  MergeStrategy,
  type ParameterFunction,
  type ParameterMetadata,
  ParameterValuePolarity,
} from "../../../types";
import { loadFixtureEvaluation } from "./channel-evaluation";
import { fixedUpElement } from "./fixed-up-profiles.test-support";
import {
  extractFixtureDmxData,
  extractVisualizerDmx as extractRawVisualizerDmx,
  resetDmxPool,
} from "./visualizer-dmx";

/** Extracts visualizer values after fixing up colors as the engine does on patch. */
const extractVisualizerDmx: typeof extractRawVisualizerDmx = (
  output,
  element,
  fixtureIntensity,
) => extractRawVisualizerDmx(output, fixedUpElement(element), fixtureIntensity);

before(() => loadFixtureEvaluation());

/** Builds 8-bit parameter metadata with optional profile functions. */
function parameter(
  attribute: Attribute,
  functions?: ParameterFunction[],
): ParameterMetadata {
  return {
    resolution: DmxValueResolution.Coarse,
    attribute,
    value_polarity: ParameterValuePolarity.Unsigned,
    min: 0,
    max: 255,
    offset: { type: "Absolute", data: { value: 0 } },
    is_inverted: false,
    is_snap: false,
    merge_type: MergeStrategy.LTP,
    scaled_by_intensity_masters: false,
    functions,
  };
}

/** Builds a whole-range function with optional emitter color and wheel sets. */
function fn(
  attribute: string,
  extra: Partial<ParameterFunction> = {},
): ParameterFunction {
  return {
    name: attribute,
    attribute,
    dmx_from: 0,
    dmx_to: 255,
    physical_from: 0,
    physical_to: 1,
    ...extra,
  };
}

/** Asserts a value lies within a tolerance of the expected value. */
function near(actual: number, expected: number, message: string): void {
  assert.ok(
    Math.abs(actual - expected) < 0.02,
    `${message}: expected ${expected}, got ${actual}`,
  );
}

/** Verifies sRGB primaries and the D65 white point convert to their display colors. */
test("CIE chromaticities convert to full-brightness display colors", () => {
  const white = cieChromaticityToFullBrightnessRgb({ x: 0.3127, y: 0.329 });
  near(white.red, 1, "white red");
  near(white.green, 1, "white green");
  near(white.blue, 1, "white blue");
  const red = cieChromaticityToFullBrightnessRgb({ x: 0.64, y: 0.33 });
  near(red.red, 1, "red primary");
  near(red.green, 0, "red primary green");
});

/** Verifies an additive emitter mixes its measured chromaticity rather than an attribute-name guess. */
test("emitter colors drive additive mixing", () => {
  resetDmxPool();
  const element: FixtureElement = {
    label: "Cell",
    parameters: [
      parameter({ type: "Intensity" }),
      parameter({ type: "Custom", data: { label: "ColorAdd_Lime" } }, [
        fn("ColorAdd_Lime", {
          emitter_color: { x: 0.405, y: 0.54, Y: 60 },
        }),
      ]),
    ],
  };
  const dmx = extractVisualizerDmx(
    { Intensity: 255, ColorAdd_Lime: 255 },
    element,
  );
  assert.ok(dmx.green > dmx.red, "lime is greener than red");
  assert.ok(dmx.red > dmx.blue + 0.3, "lime has a strong red component");
  near(dmx.intensity, 1, "intensity");
});

/** Verifies the active color wheel slot filters a lamp that has no additive color. */
test("color wheel slots filter a white lamp", () => {
  resetDmxPool();
  const wheel = fn("Color1", {
    wheel: "Color Wheel",
    sets: [
      {
        name: "Open",
        dmx_from: 0,
        dmx_to: 9,
        wheel_slot: 1,
        color: { x: 0.3127, y: 0.329, Y: 100 },
      },
      {
        name: "Red",
        dmx_from: 10,
        dmx_to: 255,
        wheel_slot: 2,
        color: { x: 0.64, y: 0.33, Y: 21 },
      },
    ],
  });
  const element: FixtureElement = {
    label: "Head",
    parameters: [
      parameter({ type: "Intensity" }),
      parameter({ type: "Custom", data: { label: "Color1" } }, [wheel]),
    ],
  };

  const open = extractVisualizerDmx({ Intensity: 255, Color1: 0 }, element);
  near(open.red, 1, "open red");
  near(open.green, 1, "open green");

  // The red filter passes its measured 21% of white light.
  const red = extractVisualizerDmx({ Intensity: 255, Color1: 20 }, element);
  near(red.red, 0.21, "red slot red");
  near(red.green, 0, "red slot green");
  near(red.blue, 0, "red slot blue");
});

/**
 * Verifies an element whose only channel is a dimmer, like a strobe's white tube segment,
 * emits white light at the dimmer's level rather than staying dark for lack of color channels.
 */
test("a dimmer-only lamp emits white at its level", () => {
  resetDmxPool();
  const element: FixtureElement = {
    label: "White Segment 1",
    parameters: [parameter({ type: "Intensity" })],
  };

  const half = extractVisualizerDmx({ Intensity: 128 }, element);
  near(half.red, 1, "lamp red");
  near(half.green, 1, "lamp green");
  near(half.blue, 1, "lamp blue");
  near(half.intensity, 0.5, "dimmer level");

  const off = extractVisualizerDmx({ Intensity: 0 }, element);
  near(off.intensity, 0, "dark at zero");
});

/** Verifies an additive fixture with its emitters at zero stays dark behind a color wheel. */
test("additive emitters at zero stay dark behind a wheel", () => {
  resetDmxPool();
  const element: FixtureElement = {
    label: "Head",
    parameters: [
      parameter({ type: "Intensity" }),
      parameter({ type: "Red" }),
      parameter({ type: "Green" }),
      parameter({ type: "Blue" }),
      parameter({ type: "Custom", data: { label: "Color1" } }, [
        fn("Color1", {
          wheel: "Color Wheel",
          sets: [
            {
              name: "Open",
              dmx_from: 0,
              dmx_to: 255,
              wheel_slot: 1,
              color: { x: 0.3127, y: 0.329, Y: 100 },
            },
          ],
        }),
      ]),
    ],
  };
  const dark = extractVisualizerDmx(
    { Intensity: 255, Red: 0, Green: 0, Blue: 0, Color1: 0 },
    element,
  );
  near(dark.red, 0, "dark red");
  near(dark.green, 0, "dark green");
  near(dark.blue, 0, "dark blue");
});

/**
 * Verifies a profile shutter strobes only inside strobe functions, at the frequency their
 * physical range states, and stays steady in plain shutter functions or at 0 Hz.
 */
test("shutter functions strobe only in strobe ranges", () => {
  resetDmxPool();
  const element: FixtureElement = {
    label: "Head",
    parameters: [
      parameter({ type: "Intensity" }),
      parameter({ type: "StrobeShutter" }, [
        fn("Shutter1", { dmx_from: 0, dmx_to: 49, physical_from: 1 }),
        fn("Shutter1Strobe", {
          dmx_from: 50,
          dmx_to: 200,
          physical_from: 1,
          physical_to: 20,
        }),
        fn("Shutter1", { dmx_from: 201, dmx_to: 255, physical_from: 1 }),
      ]),
    ],
  };
  /** Returns the extracted strobe state at a raw shutter DMX value. */
  const strobeAt = (value: number) =>
    extractVisualizerDmx({ Intensity: 255, StrobeShutter: value }, element);
  assert.equal(strobeAt(30).strobeShutter, 0);
  assert.equal(strobeAt(230).strobeShutter, 0);
  assert.equal(strobeAt(50).strobeShutter, 1);
  near(strobeAt(50).strobeHz ?? 0, 1, "slowest strobe");
  near(strobeAt(200).strobeHz ?? 0, 20, "fastest strobe");

  resetDmxPool();
  const stopped: FixtureElement = {
    label: "Head",
    parameters: [
      parameter({ type: "Intensity" }),
      parameter({ type: "StrobeShutter" }, [
        fn("Shutter1Strobe", { physical_from: 0, physical_to: 0 }),
      ]),
    ],
  };
  assert.equal(
    extractVisualizerDmx({ Intensity: 255, StrobeShutter: 128 }, stopped)
      .strobeShutter,
    0,
    "a 0 Hz strobe stays steady",
  );
});

/** Builds an identity-placed geometry node for a dimmer-scope test tree. */
function node(
  name: string,
  parentIndex: number,
  geometryType: GeometryType,
): GeometryNode {
  return {
    name,
    geometry_type: geometryType,
    transform: {
      elements: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1],
    },
    parent_index: parentIndex,
  };
}

/** A white strobe segment, a red segment and a body above both, like the RGB strobe bar. */
const STROBE_SEGMENTS: FixtureElement[] = [
  { label: "White Segment 1", parameters: [parameter({ type: "Intensity" })] },
  { label: "RGB Segment 1", parameters: [parameter({ type: "Red" })] },
].map(fixedUpElement);

/**
 * Verifies a dimmer on one light only dims that light when the geometry tree shows it holds
 * nothing else: a white segment at zero leaves its red neighbour lit, while without a tree
 * the dimmer still masters the whole fixture.
 */
test("a dimmer dims only the geometry it sits on and below", () => {
  resetDmxPool();
  const geometry: FixtureGeometry = {
    nodes: [
      node("Body", -1, GeometryType.Generic),
      node("White Segment 1", 0, GeometryType.Beam),
      node("RGB Segment 1", 0, GeometryType.Beam),
    ],
    roots: [0],
  };
  const outputs: Record<string, number>[] = [{ Intensity: 0 }, { Red: 255 }];

  const [, red] = extractFixtureDmxData(STROBE_SEGMENTS, outputs, geometry);
  near(red[1].intensity, 1, "red segment beside a dark white segment");

  const [, unscoped] = extractFixtureDmxData(STROBE_SEGMENTS, outputs);
  near(unscoped[1].intensity, 0, "without geometry the dimmer masters all");
});

/**
 * Verifies a dimmer on a head dims the lights below it in the geometry tree, as a moving
 * bar's master dimmer dims every beam on its tilting head.
 */
test("a dimmer on a head dims the lights below it", () => {
  resetDmxPool();
  const elements = [
    { label: "Head", parameters: [parameter({ type: "Intensity" })] },
    { label: "Beam 1", parameters: [parameter({ type: "Red" })] },
  ].map(fixedUpElement);
  const geometry: FixtureGeometry = {
    nodes: [
      node("Head", -1, GeometryType.Axis),
      node("Beam 1", 0, GeometryType.Beam),
    ],
    roots: [0],
  };

  const [, dimmed] = extractFixtureDmxData(
    elements,
    [{ Intensity: 64 }, { Red: 255 }],
    geometry,
  );
  near(dimmed[1].intensity, 0.25, "beam at its head's dimmer level");
});
