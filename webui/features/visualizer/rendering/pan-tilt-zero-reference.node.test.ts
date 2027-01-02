// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test, { before } from "node:test";
import {
  Group,
  MathUtils,
  Mesh,
  Quaternion,
  Scene,
  Vector3,
} from "three/webgpu";
import {
  type Attribute,
  AxisType,
  BeamType,
  DmxValueResolution,
  type FixtureElement,
  type FixtureGeometry,
  type FixturePhysical,
  GeometryType,
  MergeStrategy,
  OpticalFunctionKind,
  ParameterValuePolarity,
  PhysicalUnit,
  type Transform,
} from "../../../types";
import { bindElementOpticalParameters } from "../model/optical-bindings";
import { fixturePhysicalSignature } from "../model/physical-signature";
import type { RenderableFixture } from "../model/types";
import { loadFixtureEvaluation } from "./channel-evaluation";
import { EmitterOpticalState } from "./effects/emitter-optical-state";
import { fixedUp, fixedUpElement } from "./fixed-up-profiles.test-support";
import { FixtureManager } from "./fixture-manager";
import { createGdtfJoints, updateGdtfJoints } from "./gdtf-joints";
import {
  applyStrobeShutterIntensity,
  extractElementDmxData as extractRawElementDmxData,
  extractFixtureDmxData as extractRawFixtureDmxData,
  extractVisualizerDmx as extractRawVisualizerDmx,
  fixtureIntensityValueFromOutputs,
  strobeShutterOutputScale,
} from "./visualizer-dmx";

/** Extracts one element's visualizer record after fixing up its colors as the engine does on patch. */
const extractElementDmxData: typeof extractRawElementDmxData = (
  output,
  element,
  fixtureIntensity,
) =>
  extractRawElementDmxData(output, fixedUpElement(element), fixtureIntensity);

/** Extracts a fixture's visualizer records after fixing up its colors as the engine does on patch. */
const extractFixtureDmxData: typeof extractRawFixtureDmxData = (
  elements,
  outputs,
) => extractRawFixtureDmxData(fixedUp(elements), outputs);

/** Extracts one element's visualizer values after fixing up its colors as the engine does on patch. */
const extractVisualizerDmx: typeof extractRawVisualizerDmx = (
  output,
  element,
  fixtureIntensity,
) => extractRawVisualizerDmx(output, fixedUpElement(element), fixtureIntensity);

before(() => loadFixtureEvaluation());

/**
 * Asserts that numeric values match within the tolerance used by geometry comparisons.
 */
function approx(actual: number, expected: number, epsilon = 1e-6): void {
  assert.ok(
    Math.abs(actual - expected) <= epsilon,
    `expected ${actual} to be within ${epsilon} of ${expected}`,
  );
}

/**
 * Builds an identity fixture transform for pan/tilt zero-reference fixtures.
 */
function identityTransform(): Transform {
  return {
    elements: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1],
  };
}

/**
 * Builds a geometry payload with no nodes, the smallest tree the fixture manager can draw.
 */
function emptyGeometry(): FixtureGeometry {
  return {
    nodes: [],
    roots: [],
  };
}

/**
 * Builds parameter metadata for fixture elements used by zero-reference tests.
 */
function parameter(
  attributeType: Exclude<Attribute["type"], "Custom">,
  max = 255,
): FixtureElement["parameters"][number] {
  return {
    attribute: { type: attributeType },
    is_inverted: false,
    is_snap: false,
    max,
    min: 0,
    merge_type: MergeStrategy.LTP,
    offset: { type: "Absolute", data: { value: 0 } },
    resolution:
      attributeType === "Tilt"
        ? DmxValueResolution.Fine
        : DmxValueResolution.Coarse,
    scaled_by_intensity_masters: attributeType === "Intensity",
    value_polarity:
      attributeType === "Pan" || attributeType === "Tilt"
        ? ParameterValuePolarity.Signed
        : ParameterValuePolarity.Unsigned,
  };
}

/** Carries classified physical zoom to both rendering modes without interpreting raw percentages as degrees. */
test("physical zoom survives visualizer and worker DMX extraction", () => {
  const zoom = {
    ...parameter("Zoom"),
    functions: [
      {
        name: "Zoom",
        attribute: "Zoom",
        dmx_from: 0,
        dmx_to: 255,
        physical_from: 5,
        physical_to: 45,
        physical_unit: PhysicalUnit.Angle,
        optical: { kind: OpticalFunctionKind.Zoom, wheel: 0 },
      },
    ],
  };
  const element: FixtureElement = { label: "Head", parameters: [zoom] };
  assert.equal(extractVisualizerDmx({ Zoom: 255 }, element).zoomDegrees, 45);
  assert.equal(extractElementDmxData({ Zoom: 255 }, element).zoomDegrees, 45);
  approx(extractVisualizerDmx({ Zoom: 255 }, element).zoom!, 1);
  const raw: FixtureElement = {
    label: "Head",
    parameters: [parameter("Zoom")],
  };
  assert.equal(extractVisualizerDmx({ Zoom: 128 }, raw).zoomDegrees, undefined);
  assert.equal(
    extractElementDmxData({ Zoom: 128 }, raw).zoomDegrees,
    undefined,
  );
});

/**
 * Normalized zoom is reported only for elements with a zoom channel, so apertures without one
 * keep their native optics instead of an assumed mid-zoom, including after pooled-state reuse.
 */
test("normalized zoom is absent without a zoom channel", () => {
  const element: FixtureElement = {
    label: "Head",
    parameters: [parameter("Zoom"), parameter("Frost")],
  };
  const values = { Zoom: 153, Frost: 102 };
  const dmx = extractVisualizerDmx(values, element);
  approx(dmx.zoom!, 0.6);
  approx(dmx.frost, 0.4);
  approx(extractElementDmxData(values, element).zoom, 0.6);
  const fixed: FixtureElement = {
    label: "Head",
    parameters: [parameter("Frost")],
  };
  assert.equal(extractVisualizerDmx({ Frost: 102 }, fixed).zoom, undefined);
  assert.equal(extractElementDmxData({ Frost: 102 }, fixed).zoom, undefined);
});

/** Cross-element mode masters select gobo index or rotation through the payload shared by main and worker rendering. */
test("fixture DMX selects indexed and rotating gobo modes across elements", () => {
  const control = { type: "Custom", data: { label: "Control" } } as const;
  const base: FixtureElement = {
    label: "Base",
    parameters: [customParameter("Control")],
  };
  const head: FixtureElement = {
    label: "Head",
    parameters: [
      {
        ...customParameter("GoboRot"),
        functions: [
          {
            name: "Index",
            attribute: "Gobo1Pos",
            optical: { kind: OpticalFunctionKind.GoboIndex, wheel: 1 },
            dmx_from: 0,
            dmx_to: 255,
            physical_from: 0,
            physical_to: 90,
            physical_unit: PhysicalUnit.Angle,
            mode_master: {
              master: { element: 0, attribute: control },
              dmx_from: 0,
              dmx_to: 127,
            },
          },
          {
            name: "Rotate",
            attribute: "Gobo1PosRotate",
            optical: { kind: OpticalFunctionKind.GoboRotate, wheel: 1 },
            dmx_from: 0,
            dmx_to: 255,
            physical_from: -180,
            physical_to: 180,
            physical_unit: PhysicalUnit.AngularSpeed,
            mode_master: {
              master: { element: 0, attribute: control },
              dmx_from: 128,
              dmx_to: 255,
            },
          },
        ],
      },
    ],
  };
  const state = new EmitterOpticalState(
    {
      mesh: new Mesh(),
      controlledElement: "Head",
      opticalParameters: bindElementOpticalParameters([head]),
    },
    () => {
      throw new Error("Rotation must not request wheel media");
    },
  );
  /** Evaluates both elements together, as the renderer's DMX snapshot does. */
  const colors = (value: number | undefined) =>
    new Map(
      extractFixtureDmxData(
        [base, head],
        [
          value === undefined ? undefined : { Control: value },
          { GoboRot: 255 },
        ],
      ).map(([label, dmx]) => [
        label,
        { ...dmx, red: 1, green: 1, blue: 1, intensity: 1 },
      ]),
    );
  const [gobo] = state.gobos;
  state.update(colors(127), 10);
  approx(gobo.rotation, Math.PI / 2);
  state.update(colors(128), 10.5);
  approx(gobo.rotation, Math.PI);
  // A master without output reads as DMX 0, so the indexed function returns.
  state.update(colors(undefined), 11);
  approx(gobo.rotation, Math.PI / 2);
});

/**
 * Builds custom parameter metadata for fixture-specific control channels.
 */
function customParameter(
  label: string,
  max = 255,
): FixtureElement["parameters"][number] {
  return {
    attribute: { type: "Custom", data: { label } },
    is_inverted: false,
    is_snap: false,
    max,
    min: 0,
    merge_type: MergeStrategy.LTP,
    offset: { type: "Absolute", data: { value: 0 } },
    resolution: DmxValueResolution.Coarse,
    scaled_by_intensity_masters: false,
  };
}

/**
 * Builds a fixture element with optional transform and parameter metadata.
 */
function element(
  label: string,
  attributeTypes: Array<Exclude<Attribute["type"], "Custom">>,
): FixtureElement {
  return {
    label,
    parameters: attributeTypes.map((attributeType) =>
      parameter(attributeType, attributeType === "Tilt" ? 540 : 255),
    ),
  };
}

/**
 * Returns a position speed channel whose profile states 180-720 degrees per second, as the
 * built-in fixtures do.
 */
function positionSpeedParameter(
  unit = PhysicalUnit.AngularSpeed,
): FixtureElement["parameters"][number] {
  return {
    ...customParameter("PositionMSpeed"),
    functions: [
      {
        name: "PositionMSpeed",
        attribute: "PositionMSpeed",
        dmx_from: 0,
        dmx_to: 255,
        physical_from: 180,
        physical_to: 720,
        physical_unit: unit,
      },
    ],
  };
}

/**
 * Verifies a position speed channel is read in the degrees per second its profile states,
 * whichever element carries it, and ignored when the profile gives it no speed unit.
 */
test("position speed comes from the profile's degrees per second", () => {
  const speed = (element: FixtureElement) =>
    extractElementDmxData({ PositionMSpeed: 255 }, element).positionSpeed;
  approx(
    speed({ label: "Control", parameters: [positionSpeedParameter()] })!,
    720,
  );
  approx(
    speed({ label: "Rotation Speed", parameters: [positionSpeedParameter()] })!,
    720,
  );
  assert.equal(
    speed({
      label: "Control",
      parameters: [positionSpeedParameter(PhysicalUnit.None)],
    }),
    undefined,
  );
  assert.equal(
    speed({ label: "Control", parameters: [customParameter("Tilt Speed")] }),
    undefined,
  );
});

/**
 * Verifies StrobeShutter keeps its raw alias, and that a shutter channel whose profile
 * gives it no functions never strobes, since nothing states a frequency.
 */
test("extract element dmx exposes strobe shutter alias", () => {
  const dmx = extractElementDmxData(
    { StrobeShutter: 128 },
    { label: "Head", parameters: [parameter("StrobeShutter")] },
  );

  approx(dmx.StrobeShutter, 128 / 255);
  assert.equal(dmx.strobeShutter, 0);
});

/** Verifies white-only emitters inherit a sibling virtual dimmer. */
test("fixture-level virtual dimmer dims white-only emitters", () => {
  const elements = [
    { label: "White Segment 1", parameters: [parameter("White")] },
    {
      label: "Top RGB Segment 1",
      parameters: [
        parameter("Intensity"),
        parameter("Red"),
        parameter("Green"),
        parameter("Blue"),
      ],
    },
  ];

  const litFixtureIntensity = fixtureIntensityValueFromOutputs(
    [{ White: 255 }, { Intensity: 128 }],
    elements,
  );
  const litDmx = extractVisualizerDmx(
    { White: 255 },
    elements[0],
    litFixtureIntensity,
  );
  approx(litDmx.white, 1);
  approx(litDmx.intensity, 128 / 255);

  const darkFixtureIntensity = fixtureIntensityValueFromOutputs(
    [{ White: 255 }, {}],
    elements,
  );
  const darkDmx = extractVisualizerDmx(
    { White: 255 },
    elements[0],
    darkFixtureIntensity,
  );
  approx(darkDmx.white, 1);
  approx(darkDmx.intensity, 0);
});

/** Verifies emitters without a shutter channel can inherit fixture-level shutter. */
test("extract element dmx omits strobe shutter alias without shutter output", () => {
  const dmx = extractElementDmxData(
    { Red: 255, Green: 128, Blue: 0 },
    {
      label: "RGB Pixel 1",
      parameters: [parameter("Red"), parameter("Green"), parameter("Blue")],
    },
  );

  assert.equal(dmx.StrobeShutter, undefined);
  assert.equal(dmx.strobeShutter, undefined);
});

/**
 * Verifies strobe shutter intensity gating is deterministic at a render time, at the
 * profile's frequency, and stays steady when no frequency is stated.
 */
test("strobe shutter gates output intensity by phase", () => {
  const frequency = 10;
  const offPhaseSeconds = 0.5 / frequency + 0.001;

  approx(strobeShutterOutputScale(undefined, offPhaseSeconds, frequency), 1);
  approx(strobeShutterOutputScale(0, offPhaseSeconds, frequency), 1);
  approx(strobeShutterOutputScale(1, offPhaseSeconds), 1);
  approx(strobeShutterOutputScale(1, 0, frequency), 1);
  approx(strobeShutterOutputScale(1, offPhaseSeconds, frequency), 0);
  approx(applyStrobeShutterIntensity(0.8, 1, offPhaseSeconds, frequency), 0);
});

/** Verifies a white-only element lights in GDTF's near-D65 white at its white level. */
test("white-only visualizer DMX contributes visible intensity", () => {
  const whiteElement = element("Strobe Dimmer 1", ["White"]);
  const dmx = extractElementDmxData({ White: 255 }, whiteElement);

  assert.equal(dmx.white, 1);
  approx(dmx.intensity, 1);
  approx(dmx.red, 1, 0.05);
  approx(dmx.green, 1, 0.05);
  approx(dmx.blue, 1, 0.05);
});

/** Verifies logical Intensity output controls virtual white segment brightness. */
test("virtual white visualizer DMX honors logical zero intensity", () => {
  const whiteElement = element("White Segment 1", ["Intensity", "White"]);
  const dmx = extractElementDmxData({ Intensity: 0, White: 255 }, whiteElement);

  assert.equal(dmx.Intensity, 0);
  assert.equal(dmx.white, 1);
  assert.equal(dmx.intensity, 0);
  approx(dmx.red, 1, 0.05);
  approx(dmx.green, 1, 0.05);
  approx(dmx.blue, 1, 0.05);
});

/** Verifies virtual-dimmer white segments do not infer intensity from white alone. */
test("virtual white visualizer DMX stays dark without intensity output", () => {
  const whiteElement = element("White Segment 1", ["Intensity", "White"]);
  const dmx = extractElementDmxData({ White: 255 }, whiteElement);

  assert.equal(dmx.Intensity, undefined);
  assert.equal(dmx.white, 1);
  assert.equal(dmx.intensity, 0);
  approx(dmx.red, 1, 0.05);
  approx(dmx.green, 1, 0.05);
  approx(dmx.blue, 1, 0.05);
});

/**
 * Builds pan and tilt joints on identity-transform nodes, both driven by
 * `element` (null leaves the nodes unbound).
 */
function panTiltJoints(element: string | null = "Head") {
  const controlledElement = element ?? undefined;
  const panNode = new Group();
  const tiltNode = new Group();
  const geometry: FixtureGeometry = {
    nodes: [
      {
        name: "PanAxis",
        geometry_type: GeometryType.Axis,
        transform: identityTransform(),
        axes: [AxisType.Pan],
        controlled_element: controlledElement,
        parent_index: -1,
      },
      {
        name: "TiltAxis",
        geometry_type: GeometryType.Axis,
        transform: identityTransform(),
        axes: [AxisType.Tilt],
        controlled_element: controlledElement,
        parent_index: 0,
      },
    ],
    roots: [0],
  };
  const joints = createGdtfJoints(
    new Map([
      ["PanAxis", panNode],
      ["TiltAxis", tiltNode],
    ]),
    geometry,
  );
  return { panNode, tiltNode, joints };
}

/** Verifies zero pan/tilt leaves articulated nodes at their neutral pose. */
test("GDTF pan/tilt zero keeps articulated nodes at their neutral pose", () => {
  const { panNode, tiltNode, joints } = panTiltJoints();

  updateGdtfJoints(joints, new Map([["Head", { pan: 0, tilt: 0 }]]), 0, null);

  approx(panNode.quaternion.angleTo(new Quaternion()), 0);
  approx(tiltNode.quaternion.angleTo(new Quaternion()), 0);
});

/** Verifies axis nodes without a controlling element do not become joints. */
test("GDTF axis nodes without a controlling element are not articulated", () => {
  assert.equal(panTiltJoints(null).joints.length, 0);
});

/** Verifies bound joints rotate pan about Z and tilt about X from the zero reference. */
test("GDTF pan/tilt values rotate axis nodes from the zero reference", () => {
  const { panNode, tiltNode, joints } = panTiltJoints();

  updateGdtfJoints(
    joints,
    new Map([["Head", { pan: -135 / 540, tilt: 60 / 270 }]]),
    0,
    null,
  );

  approx(
    panNode.quaternion.angleTo(
      new Quaternion().setFromAxisAngle(
        new Vector3(0, 0, 1),
        MathUtils.degToRad(-135),
      ),
    ),
    0,
  );
  approx(
    tiltNode.quaternion.angleTo(
      new Quaternion().setFromAxisAngle(
        new Vector3(1, 0, 0),
        MathUtils.degToRad(60),
      ),
    ),
    0,
  );
});

/**
 * The fixture manager draws a fixture only from its GDTF geometry: one without geometry is
 * skipped until geometry arrives, a photometry change rebuilds it at the same placement, and an
 * unchanged sync keeps the same instance.
 */
test("fixture manager draws fixtures from geometry and rebuilds on photometry changes", () => {
  const manager = new FixtureManager(new Scene());
  const physical: FixturePhysical = {
    beam_type: BeamType.Spot,
    beam_angle: 8,
    field_angle: 12,
    lumens: 4200,
  };
  const fixture: RenderableFixture = {
    uid: "geometry-head",
    fixtureId: 1,
    make: "Generic",
    model: "Head",
    position: { x: 1, y: 2, z: 3 },
    rotation: { x: 0, y: 0, z: 0 },
    elements: [{ label: "Main", parameters: [] } as unknown as FixtureElement],
    physical,
    physicalSignature: fixturePhysicalSignature(physical),
  };
  manager.syncFixtures([fixture]);
  assert.equal(manager.getFixtureInstance(fixture.uid), undefined);

  const withGeometry = { ...fixture, geometry: emptyGeometry() };
  manager.syncFixtures([withGeometry]);
  const initial = manager.getFixtureInstance(fixture.uid);
  assert.ok(initial);
  assert.deepEqual(initial.elementLabels, ["Main"]);
  manager.syncFixtures([withGeometry]);
  assert.equal(manager.getFixtureInstance(fixture.uid), initial);

  manager.syncFixtures([
    {
      ...withGeometry,
      geometry: { ...withGeometry.geometry, media: { models: {}, wheels: {} } },
    },
  ]);
  const indexed = manager.getFixtureInstance(fixture.uid);
  assert.ok(indexed);
  assert.notEqual(indexed, initial);

  const updatedPhysical = { ...physical, beam_angle: 4 };
  manager.syncFixtures([
    {
      ...withGeometry,
      physical: updatedPhysical,
      physicalSignature: fixturePhysicalSignature(updatedPhysical),
    },
  ]);
  const rebuilt = manager.getFixtureInstance(fixture.uid);
  assert.ok(rebuilt);
  assert.notEqual(rebuilt, initial);
  assert.deepEqual(rebuilt.group.position.toArray(), [1, 2, 3]);

  manager.syncFixtures([fixture]);
  assert.equal(manager.getFixtureInstance(fixture.uid), undefined);
  manager.syncFixtures([]);
});
