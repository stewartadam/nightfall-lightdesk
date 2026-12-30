// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Visualizer DMX transformation utilities.
 * Derives normalized visualizer values from ParameterState output.
 */

import { cieChromaticityToFullBrightnessRgb } from "../../../lib/color-path-preview";
import {
  type CieColor,
  type FixtureElement,
  type FixtureGeometry,
  type GeometryNode,
  ParameterValuePolarity,
  PhysicalUnit,
} from "../../../types";
import {
  attributeOutputKey,
  type EvaluatedChannel,
  evaluateElementChannels,
  evaluateFixtureChannels,
  type UnlinkedDimmer,
} from "./channel-evaluation";
import {
  applyPhysicalColor,
  collectPhysical,
  definesSourceColor,
  type PhysicalState,
  resetPhysicalState,
  STROBE_ATTRIBUTE,
} from "./gdtf-physical";
import { writeOpticalReadouts } from "./optical-readouts";

/** Visualizer-friendly parameter state */
export interface VisualizerDmx {
  intensity: number;
  red: number;
  green: number;
  blue: number;
  white: number;
  frost: number;
  prism: number;
  uv: number;
  pan?: number;
  tilt?: number;
  /** Pan angle in degrees from the profile's physical range, when it declares one. */
  panDegrees?: number;
  /** Tilt angle in degrees from the profile's physical range, when it declares one. */
  tiltDegrees?: number;
  /** Continuous pan rotation speed in degrees per second; 0 when not spinning. */
  panRotation: number;
  /** Continuous tilt rotation speed in degrees per second; 0 when not spinning. */
  tiltRotation: number;
  /** Normalized zoom (1 = focused), only when the element has a zoom channel. */
  zoom?: number;
  /** Beam angle in degrees from the profile's zoom function, when it states one. */
  zoomDegrees?: number;
  /** Iris aperture as a fraction of the open beam, when the element has an iris. */
  iris?: number;
  /** Pan and tilt movement speed in degrees per second, when the profile states one. */
  positionSpeed?: number;
  strobeShutter: number;
  /** Strobe frequency in hertz from the profile, while a strobe function is active. */
  strobeHz?: number;
}

const DEFAULT_PAN_RANGE_DEG = 540;
const DEFAULT_TILT_RANGE_DEG = 270;

/**
 * Profile function attributes whose physical value drives movement:
 * positions in degrees and continuous rotation in degrees per second.
 */
const MOVEMENT_FUNCTIONS: Record<
  string,
  "panDegrees" | "tiltDegrees" | "panRotation" | "tiltRotation"
> = {
  Pan: "panDegrees",
  Tilt: "tiltDegrees",
  PanRotate: "panRotation",
  TiltRotate: "tiltRotation",
};

/** Smallest physical span, in degrees, taken as a position function's real range. */
const MIN_POSITION_SPAN_DEG = 1;

/**
 * Returns true when a position channel's physical value is a usable angle:
 * its active channel set or, failing that, its function states an angular
 * range. Profiles that leave both empty or at GDTF's 0-1 default fall back
 * to the normalized position instead of moving through at most one degree.
 */
function statesAngles(channel: EvaluatedChannel): boolean {
  const set = channel.set;
  if (set?.physical_from !== undefined && set.physical_to !== undefined) {
    return (
      Math.abs(set.physical_to - set.physical_from) > MIN_POSITION_SPAN_DEG
    );
  }
  const fn = channel.function;
  return (
    fn !== undefined &&
    Math.abs(fn.physical_to - fn.physical_from) > MIN_POSITION_SPAN_DEG
  );
}

/** GDTF attribute of a channel that sets how fast pan and tilt move. */
const POSITION_SPEED_ATTRIBUTE = "PositionMSpeed";

/** Reusable DMX object pool to avoid allocations in hot path */
const dmxPool: VisualizerDmx[] = [];
let dmxPoolIndex = 0;

/** Reset pool index at start of frame */
export function resetDmxPool(): void {
  dmxPoolIndex = 0;
}

/** Get a DMX object from pool, creating if needed */
function getDmxFromPool(): VisualizerDmx {
  if (dmxPoolIndex >= dmxPool.length) {
    dmxPool.push({
      intensity: 0,
      red: 0,
      green: 0,
      blue: 0,
      white: 0,
      frost: 0,
      prism: 0,
      uv: 0,
      panRotation: 0,
      tiltRotation: 0,
      strobeShutter: 0,
    });
  }
  const dmx = dmxPool[dmxPoolIndex++];
  // Reset to defaults
  dmx.intensity = 0;
  dmx.red = 0;
  dmx.green = 0;
  dmx.blue = 0;
  dmx.white = 0;
  dmx.frost = 0;
  dmx.prism = 0;
  dmx.uv = 0;
  dmx.pan = undefined;
  dmx.tilt = undefined;
  dmx.panDegrees = undefined;
  dmx.tiltDegrees = undefined;
  dmx.panRotation = 0;
  dmx.tiltRotation = 0;
  dmx.zoom = undefined;
  dmx.positionSpeed = undefined;
  dmx.strobeShutter = 0;
  dmx.zoomDegrees = undefined;
  return dmx;
}

/** Display RGB of a profile color, components 0-1. */
type ColorContribution = {
  r: number;
  g: number;
  b: number;
};

/**
 * Mapping from attribute type string to DMX property name. Colors reach the
 * element through their functions' emitter colors; `White` is also kept as
 * its own level for renderers with white segments.
 */
const ATTR_TO_PROP: Record<string, keyof VisualizerDmx> = {
  Intensity: "intensity",
  White: "white",
  Frost: "frost",
  Prism: "prism",
  Pan: "pan",
  Tilt: "tilt",
  Zoom: "zoom",
  StrobeShutter: "strobeShutter",
};

/** Convert a parameter-space output value into the normalized visualizer range. */
function normalizeParameterOutput(
  value: number,
  param: Pick<
    FixtureElement["parameters"][number],
    "min" | "max" | "value_polarity"
  >,
): number {
  const range = param.max - param.min;
  if (range <= 0) return 0;
  if (param.value_polarity === ParameterValuePolarity.Signed) {
    const center = param.min >= 0 ? 0 : (param.min + param.max) / 2;
    return (value - center) / range;
  }
  return (value - param.min) / range;
}

/**
 * Convert signed pan/tilt logical degree offsets to the renderer's normalized range.
 */
function normalizeSignedPositionOutput(
  value: number,
  attrType: string,
): number {
  if (attrType === "Pan") {
    return value / DEFAULT_PAN_RANGE_DEG;
  }
  if (attrType === "Tilt") {
    return value / DEFAULT_TILT_RANGE_DEG;
  }
  return value;
}

/** Display colors of profile CIE colors, keyed by chromaticity. */
const cieDisplayColors = new Map<string, ColorContribution>();

/** Returns the display RGB of a profile CIE color, caching conversions for the render loop. */
function cieDisplayColor(color: CieColor): ColorContribution {
  const key = `${color.x},${color.y}`;
  let cached = cieDisplayColors.get(key);
  if (!cached) {
    const rgb = cieChromaticityToFullBrightnessRgb(color);
    cached = { r: rgb.red, g: rgb.green, b: rgb.blue };
    cieDisplayColors.set(key, cached);
  }
  return cached;
}

/**
 * Returns whether a profile shutter function strobes at its current value: a GDTF
 * strobe attribute stating a frequency above 0 Hz, which `collectPhysical` records as
 * the element's `strobeHz`. Plain `ShutterN` functions and 0 Hz leave the beam steady.
 */
function profileStrobes(channel: EvaluatedChannel): boolean {
  const fn = channel.function;
  return (
    fn !== undefined &&
    STROBE_ATTRIBUTE.test(fn.attribute) &&
    channel.physical > 0
  );
}

/**
 * Returns the on/off intensity scale for a strobe shutter at a render time: a square
 * wave at the profile's `strobeHz` while a strobe function is active, else steady.
 */
export function strobeShutterOutputScale(
  strobeShutter: number | undefined,
  timeSeconds: number,
  strobeHz?: number,
): number {
  if (
    strobeShutter === undefined ||
    strobeShutter <= 0 ||
    strobeHz === undefined
  ) {
    return 1;
  }

  const phase = (timeSeconds * strobeHz) % 1;
  return phase < 0.5 ? 1 : 0;
}

/** Applies strobe shutter gating to an already-normalized intensity value. */
export function applyStrobeShutterIntensity(
  intensity: number,
  strobeShutter: number | undefined,
  timeSeconds: number,
  strobeHz?: number,
): number {
  return (
    intensity * strobeShutterOutputScale(strobeShutter, timeSeconds, strobeHz)
  );
}

/**
 * Extract normalized DMX values from ParameterState output for a single element.
 *
 * The element is evaluated on its own, so mode masters and relations naming
 * other elements are ignored; renderers use {@link extractFixtureDmxData}.
 * Uses object pooling to avoid allocations in hot path.
 * @param output The output record from ParameterState (attribute name -> value)
 * @param element Element metadata containing parameter definitions
 * @returns Normalized DMX values for visualizer rendering (pooled object, valid until resetDmxPool)
 */
export function extractVisualizerDmx(
  output: Record<string, number>,
  element: FixtureElement,
  fixtureIntensity: number | undefined = undefined,
): VisualizerDmx {
  return visualizerDmxFromChannels(
    evaluateElementChannels(element, output),
    element,
    fixtureIntensity,
  );
}

/**
 * Derives visualizer values for one element from its evaluated channels.
 *
 * An intensity channel that masters emitter channels of its own element
 * reaches them through relations, so it does not also dim the element. Elements
 * without an effective intensity take their brightness from the brightest
 * color component, with colors rescaled so brightness is not applied twice,
 * scaled by the fixture-level dimmer when one is given.
 */
function visualizerDmxFromChannels(
  channels: (EvaluatedChannel | undefined)[],
  element: FixtureElement,
  fixtureIntensity: number | undefined,
): VisualizerDmx {
  const dmx = getDmxFromPool();
  let addRed = 0;
  let addGreen = 0;
  let addBlue = 0;
  let hasIntensity = false;
  let filterRed = 1;
  let filterGreen = 1;
  let filterBlue = 1;
  let hasFilter = false;
  let declaresIntensityControl = elementDeclaresIntensityControl(element);
  const physical = resetPhysicalState(physicalState);

  for (const channel of channels) {
    if (!channel) continue;
    const param = channel.parameter;
    const attrType = param.attribute.type;
    const prop = ATTR_TO_PROP[attrType];
    if (prop === "intensity" && channel.mastersOwnEmitters) {
      declaresIntensityControl = false;
      continue;
    }
    if (collectPhysical(physical, channel)) continue;

    const normalized =
      attrType === "Pan" || attrType === "Tilt"
        ? param.value_polarity === ParameterValuePolarity.Signed
          ? normalizeSignedPositionOutput(channel.value, attrType)
          : normalizeParameterOutput(channel.value, param)
        : channel.level;

    if (channel.function?.emitter_color) {
      const emitter = cieDisplayColor(channel.function.emitter_color);
      addRed += emitter.r * normalized;
      addGreen += emitter.g * normalized;
      addBlue += emitter.b * normalized;
      if (attrType === "UV") {
        dmx.uv = Math.max(dmx.uv, normalized);
      } else if (prop === "white") {
        dmx.white = normalized;
      } else if (prop === "intensity") {
        hasIntensity = true;
        dmx.intensity = normalized;
      }
      continue;
    }
    const slot = channel.set;
    if (slot?.color) {
      // A filter passes its measured share of white light (Y of 100).
      const filter = cieDisplayColor(slot.color);
      const transmission = Math.min(1, Math.max(0, slot.color.Y / 100));
      filterRed *= filter.r * transmission;
      filterGreen *= filter.g * transmission;
      filterBlue *= filter.b * transmission;
      hasFilter = true;
    }
    if (prop === "strobeShutter") {
      dmx.strobeShutter = profileStrobes(channel) ? 1 : 0;
      continue;
    }
    const movement = channel.function
      ? MOVEMENT_FUNCTIONS[channel.function.attribute]
      : undefined;
    if (movement === "panRotation" || movement === "tiltRotation") {
      dmx[movement] = channel.physical;
      continue;
    }
    // GDTF leaves the movement speed unitless; only a profile stating degrees per second is
    // read, since the speed scale of any other varies by fixture.
    if (
      channel.function?.attribute === POSITION_SPEED_ATTRIBUTE &&
      channel.function.physical_unit === PhysicalUnit.AngularSpeed
    ) {
      dmx.positionSpeed = channel.physical;
      continue;
    }
    if (movement && statesAngles(channel)) {
      dmx[movement] = channel.physical;
    }

    if (attrType === "Custom") continue;
    if (!prop) continue;
    if (prop === "intensity") {
      hasIntensity = true;
    }
    dmx[prop] = normalized;
  }

  dmx.red = Math.min(1, addRed);
  dmx.green = Math.min(1, addGreen);
  dmx.blue = Math.min(1, addBlue);
  if (
    !definesSourceColor(physical) &&
    !elementDeclaresAdditiveColor(element) &&
    dmx.red + dmx.green + dmx.blue <= 0
  ) {
    // A lamp without additive color emits white light, which any filters then
    // act on; a GDTF beam without color channels is white at its color
    // temperature. Additive emitters at zero stay dark instead.
    dmx.red = 1;
    dmx.green = 1;
    dmx.blue = 1;
  }
  applyPhysicalColor(physical, dmx);
  if (hasFilter) {
    dmx.red *= filterRed;
    dmx.green *= filterGreen;
    dmx.blue *= filterBlue;
  }
  if (!hasIntensity && !declaresIntensityControl) {
    const peak = Math.max(dmx.red, dmx.green, dmx.blue);
    if (peak > 0) {
      dmx.red /= peak;
      dmx.green /= peak;
      dmx.blue /= peak;
    }
    dmx.intensity = peak * (fixtureIntensity ?? 1);
  }
  dmx.intensity *= physical.transmission;
  dmx.frost = Math.max(dmx.frost, physical.frost ?? 0);
  dmx.strobeHz = dmx.strobeShutter > 0 ? physical.strobeHz : undefined;
  dmx.iris = physical.iris;
  dmx.zoomDegrees = physical.zoomDegrees;

  return dmx;
}

/** Physical state reused by every extraction in the render loop. */
const physicalState: PhysicalState = resetPhysicalState({
  cyan: 0,
  magenta: 0,
  yellow: 0,
  transmission: 1,
});

/** Visualizer values of one element, keyed by its label. */
export type LabelledElementDmx = [label: string, dmx: Record<string, number>];

/** Output of an element the console reports nothing for, so it reads as its defaults. */
const NO_OUTPUT: Record<string, number> = Object.freeze({});

/**
 * Extracts visualizer values for every element of a fixture.
 *
 * Channels are evaluated together so mode masters and relations can name
 * other elements. An element without output reads as its profile defaults,
 * which is what the fixture receives on the wire, so an unprogrammed moving
 * head's yoke still turns to its home position.
 *
 * A real dimmer that masters no relation dims the part of the fixture its
 * geometry holds, as GDTF defines: the elements on its own geometry and every
 * geometry below it that have no dimmer of their own. A dimmer on one strobe
 * segment therefore lights only that segment, while one on a moving bar's
 * tilting head dims every beam on it. Without a geometry tree, such dimmers
 * dim the whole fixture (see {@link evaluateFixtureChannels}).
 */
export function extractFixtureDmxData(
  elements: FixtureElement[],
  outputs: (Record<string, number> | undefined)[],
  geometry?: FixtureGeometry,
): LabelledElementDmx[] {
  const { channels, dimmerLevel, unlinkedDimmers } = evaluateFixtureChannels(
    elements,
    outputs,
  );
  const scopes =
    geometry && unlinkedDimmers.length > 0
      ? geometryScopes(elements, geometry)
      : undefined;
  const result: LabelledElementDmx[] = [];
  for (let i = 0; i < elements.length; i++) {
    const output = outputs[i] ?? NO_OUTPUT;
    const fixtureIntensity = scopes
      ? scopedDimmerLevel(scopes[i], unlinkedDimmers, channels, dimmerLevel)
      : dimmerLevel;
    result.push([
      elements[i].label,
      elementDmxData(channels[i], output, elements[i], fixtureIntensity),
    ]);
  }
  return result;
}

/** Elements on each element's geometry or above it, per geometry tree and element list. */
const geometryScopeCache = new WeakMap<
  FixtureGeometry,
  WeakMap<FixtureElement[], (ReadonlySet<number> | null)[]>
>();

/**
 * Returns, for each element, the indices of the elements whose geometry is the
 * element's own or one of its ancestors in the GDTF tree; elements take the
 * name of the geometry their channels sit on. An element the tree does not
 * name gets null, so the visualizer cannot tell what dims it.
 */
function geometryScopes(
  elements: FixtureElement[],
  geometry: FixtureGeometry,
): (ReadonlySet<number> | null)[] {
  let byElements = geometryScopeCache.get(geometry);
  if (!byElements) {
    byElements = new WeakMap();
    geometryScopeCache.set(geometry, byElements);
  }
  const cached = byElements.get(elements);
  if (cached) return cached;

  const elementByLabel = new Map(
    elements.map((element, index) => [element.label, index]),
  );
  const nodeByName = new Map(
    geometry.nodes.map((node, index) => [node.name, index]),
  );
  const scopes = elements.map((element) => {
    const own = nodeByName.get(element.label);
    if (own === undefined) return null;
    const scope = new Set<number>();
    let index: number = own;
    // Parent indices always point back towards a root, but guard against a malformed tree.
    for (let steps = 0; index >= 0 && steps < geometry.nodes.length; steps++) {
      const node: GeometryNode = geometry.nodes[index];
      const owner = elementByLabel.get(node.name);
      if (owner !== undefined) scope.add(owner);
      index = node.parent_index;
    }
    return scope;
  });
  byElements.set(elements, scopes);
  return scopes;
}

/**
 * Returns the level of the unlinked dimmers that hold an element: the
 * brightest of those on its geometry or above it, 0 when they have no output,
 * or undefined when none does. An element the geometry tree does not name
 * takes the whole fixture's level.
 */
function scopedDimmerLevel(
  scope: ReadonlySet<number> | null,
  dimmers: readonly UnlinkedDimmer[],
  channels: (EvaluatedChannel | undefined)[][],
  fixtureLevel: number | undefined,
): number | undefined {
  if (!scope) return fixtureLevel;
  let level: number | undefined;
  for (const dimmer of dimmers) {
    if (!scope.has(dimmer.element)) continue;
    const channel = channels[dimmer.element][dimmer.parameter];
    level = Math.max(level ?? 0, channel?.level ?? 0);
  }
  return level;
}

/** Additive-color declarations per element, computed once per element object. */
const elementAdditiveColorCache = new WeakMap<FixtureElement, boolean>();

/**
 * Returns true when any of the element's functions drives an emitter color,
 * which the engine's profile fix-ups give every additive color function.
 * Such an element produces its own light color, so all emitters at zero
 * means no light rather than a white lamp behind its filters.
 */
export function elementDeclaresAdditiveColor(element: FixtureElement): boolean {
  let declares = elementAdditiveColorCache.get(element);
  if (declares === undefined) {
    declares = element.parameters.some((parameter) =>
      (parameter.functions ?? []).some((fn) => fn.emitter_color !== undefined),
    );
    elementAdditiveColorCache.set(element, declares);
  }
  return declares;
}

/** Returns true when an element contains a real or virtual dimmer attribute. */
export function elementDeclaresIntensityControl(
  element: FixtureElement,
): boolean {
  return element.parameters.some(
    (parameter) => parameter.attribute.type === "Intensity",
  );
}

/**
 * Derives the fixture-level dimmer from element outputs: the level of the
 * dimmers that master no relation, or undefined when the fixture has none.
 */
export function fixtureIntensityValueFromOutputs(
  elementOutputs: (Record<string, number> | undefined)[],
  elements: FixtureElement[],
): number | undefined {
  return evaluateFixtureChannels(elements, elementOutputs).dimmerLevel;
}

/**
 * Extract dynamic normalized DMX parameter state for a single element.
 *
 * Includes:
 * - All element parameters by attribute type (e.g. "Red", "Dimmer", "Pan")
 * - Derived visualizer-friendly aliases (red/green/blue/intensity/etc.) for rendering
 */
export function extractElementDmxData(
  output: Record<string, number>,
  element: FixtureElement,
  fixtureIntensity: number | undefined = undefined,
): Record<string, number> {
  return elementDmxData(
    evaluateElementChannels(element, output),
    output,
    element,
    fixtureIntensity,
  );
}

/**
 * Builds an element's visualizer record: every parameter's normalized value
 * by attribute key, plus the derived aliases from its evaluated channels.
 */
function elementDmxData(
  channels: (EvaluatedChannel | undefined)[],
  output: Record<string, number>,
  element: FixtureElement,
  fixtureIntensity: number | undefined,
): Record<string, number> {
  const elementDmx: Record<string, number> = {};

  for (const param of element.parameters) {
    const attrKey = attributeOutputKey(param.attribute);
    const value = attributeOutputValue(output, param.attribute);
    if (value === undefined || param.max <= 0) continue;
    elementDmx[attrKey] =
      param.value_polarity === ParameterValuePolarity.Signed &&
      (param.attribute.type === "Pan" || param.attribute.type === "Tilt")
        ? normalizeSignedPositionOutput(value, param.attribute.type)
        : normalizeParameterOutput(value, param);
  }

  const dmx = visualizerDmxFromChannels(channels, element, fixtureIntensity);
  elementDmx.red = dmx.red;
  elementDmx.green = dmx.green;
  elementDmx.blue = dmx.blue;
  elementDmx.intensity = dmx.intensity;
  elementDmx.white = dmx.white;
  elementDmx.frost = dmx.frost;
  elementDmx.prism = dmx.prism;
  elementDmx.uv = dmx.uv;
  if (dmx.positionSpeed !== undefined) {
    elementDmx.positionSpeed = dmx.positionSpeed;
  }
  if (elementDmx.StrobeShutter !== undefined) {
    elementDmx.strobeShutter = dmx.strobeShutter;
  }
  if (dmx.strobeHz !== undefined) elementDmx.strobeHz = dmx.strobeHz;
  if (dmx.iris !== undefined) elementDmx.iris = dmx.iris;
  if (dmx.zoomDegrees !== undefined) elementDmx.zoomDegrees = dmx.zoomDegrees;
  writeOpticalReadouts(element, channels, elementDmx);

  if (elementDmx.Pan !== undefined && dmx.pan !== undefined) {
    elementDmx.pan = dmx.pan;
  }
  if (elementDmx.Tilt !== undefined && dmx.tilt !== undefined) {
    elementDmx.tilt = dmx.tilt;
  }
  if (dmx.panDegrees !== undefined) elementDmx.panDegrees = dmx.panDegrees;
  if (dmx.tiltDegrees !== undefined) elementDmx.tiltDegrees = dmx.tiltDegrees;
  if (dmx.panRotation !== 0) elementDmx.panRotation = dmx.panRotation;
  if (dmx.tiltRotation !== 0) elementDmx.tiltRotation = dmx.tiltRotation;
  if (elementDmx.Zoom !== undefined && dmx.zoom !== undefined) {
    elementDmx.zoom = dmx.zoom;
  }

  return elementDmx;
}

/**
 * Read a parameter output value by its canonical attribute key.
 */
function attributeOutputValue(
  output: Record<string, number>,
  attribute: FixtureElement["parameters"][number]["attribute"],
): number | undefined {
  return output[attributeOutputKey(attribute)];
}
