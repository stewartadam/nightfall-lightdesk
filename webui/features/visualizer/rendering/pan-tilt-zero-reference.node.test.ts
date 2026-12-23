// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test, { before } from "node:test";
import { float } from "three/tsl";
import {
  Color,
  Group,
  MathUtils,
  Mesh,
  type MeshBasicMaterial,
  Quaternion,
  Scene,
  SRGBColorSpace,
  Vector3,
} from "three/webgpu";
import {
  type Attribute,
  AxisType,
  BeamType,
  DmxValueResolution,
  type FixtureElement,
  type FixtureGeometry,
  FixtureLayout,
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
import { BeamManager } from "./effects/beam-manager";
import { BeamUpdater } from "./effects/beam-updater";
import { EmitterOpticalState } from "./effects/emitter-optical-state";
import { createOpticalRenderContext } from "./effects/optical-render-context";
import { fixedUp, fixedUpElement } from "./fixed-up-profiles.test-support";
import { FixtureManager } from "./fixture-manager";
import { buildSimpleLedBar } from "./fixture-renderers/led-bar-renderer";
import {
  buildMovingHeadFixture,
  updateMovingHeadColors,
} from "./fixture-renderers/moving-head-renderer";
import {
  buildFixtureWithRenderer,
  detectRendererType,
} from "./fixture-renderers/renderer-registry";
import {
  buildRotatingWashBeamFixture,
  disposeRotatingWashBeam,
  updateRotatingWashBeamColors,
} from "./fixture-renderers/rotating-wash-beam-renderer";
import {
  buildRgbStrobeBarFixture,
  buildStrobePanelFixture,
  updateStrobePanelColors,
} from "./fixture-renderers/strobe-renderer";
import { createGdtfJoints, updateGdtfJoints } from "./gdtf-joints";
import { SCENE_RENDER_PROFILE } from "./render-profile";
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

/** Photometry of a 15°/30° built-in moving spot, as the backend sends it. */
const SPOT_PHYSICAL: FixturePhysical = {
  beamType: BeamType.Spot,
  beamAngle: 15,
  fieldAngle: 30,
  lumens: 10000,
};

/** Photometry of the built-in rotating wash, as the backend's profile normalization sends it. */
const WASH_PHYSICAL: FixturePhysical = {
  beamType: BeamType.Wash,
  beamAngle: 1,
  fieldAngle: 1.2,
  lumens: 12000,
};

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
 * Reads a box geometry size so tests can verify rendered zero-reference dimensions.
 */
function boxGeometrySize(mesh: { geometry: unknown }): {
  width: number;
  height: number;
  depth: number;
} {
  const geometry = mesh.geometry as {
    parameters?: { width?: unknown; height?: unknown; depth?: unknown };
  };
  const width = geometry.parameters?.width;
  const height = geometry.parameters?.height;
  const depth = geometry.parameters?.depth;
  if (
    typeof width !== "number" ||
    typeof height !== "number" ||
    typeof depth !== "number"
  ) {
    throw new Error("expected BoxGeometry width, height, and depth parameters");
  }
  return { width, height, depth };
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
 * Builds a minimal geometry payload for renderer-registry selection tests.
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

type MovingHeadTestDmx = {
  red: number;
  green: number;
  blue: number;
  intensity: number;
  tilt?: number;
  pan?: number;
  zoom?: number;
  frost?: number;
  "Color Wheel"?: number;
};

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
 * Builds strobe elements where the control element appears before emitters.
 */
function controlFirstStrobeElements(whiteSegmentCount = 16): FixtureElement[] {
  return [
    element("Tilt Axis", ["Tilt"]),
    {
      label: "Rotation Speed",
      parameters: [customParameter("Rotation Speed")],
    },
    { label: "Reset", parameters: [] },
    ...Array.from({ length: whiteSegmentCount }, (_, index) =>
      element(`Strobe Dimmer ${index + 1}`, ["Intensity", "White"]),
    ),
    ...Array.from({ length: 96 }, (_, index) =>
      element(`RGB Pixel ${index + 1}`, ["Intensity", "Red", "Green", "Blue"]),
    ),
  ];
}

/**
 * Builds RGB strobe bar elements used to verify emitter placement.
 */
function rgbStrobeBarElements(): FixtureElement[] {
  return [
    ...Array.from({ length: 24 }, (_, index) =>
      element(`White Segment ${index + 1}`, ["Intensity", "White"]),
    ),
    ...Array.from({ length: 24 }, (_, index) =>
      element(`Top RGB Segment ${index + 1}`, [
        "Intensity",
        "Red",
        "Green",
        "Blue",
      ]),
    ),
    ...Array.from({ length: 24 }, (_, index) =>
      element(`Bottom RGB Segment ${index + 1}`, [
        "Intensity",
        "Red",
        "Green",
        "Blue",
      ]),
    ),
  ];
}

/**
 * Builds Generic wash beam elements with control, beams, and decorative strip pixels.
 */
function rotatingWashBeamElements(): FixtureElement[] {
  return [
    {
      label: "Control",
      parameters: [
        parameter("Tilt", 270),
        customParameter("Tilt Speed"),
        parameter("Zoom"),
        parameter("Intensity"),
      ],
    },
    ...Array.from({ length: 12 }, (_, index) =>
      element(`Beam ${index + 1}`, ["Red", "Green", "Blue", "White"]),
    ),
    ...Array.from({ length: 12 }, (_, index) =>
      element(`Top Strip Pixel ${index + 1}`, [
        "Red",
        "Green",
        "Blue",
        "White",
        "Yellow",
      ]),
    ),
    ...Array.from({ length: 12 }, (_, index) =>
      element(`Bottom Strip Pixel ${index + 1}`, [
        "Red",
        "Green",
        "Blue",
        "White",
        "Yellow",
      ]),
    ),
  ];
}

/** Verifies moving-head zero pan and tilt keep the fallback model in its neutral hanging pose. */
test("fallback moving head keeps zero pan/tilt hanging straight down", () => {
  const instance = buildMovingHeadFixture("fixture-1", [
    { label: "Main", parameters: [] },
  ]);

  updateMovingHeadColors(
    instance,
    new Map([
      [
        "Main",
        {
          red: 0,
          green: 0,
          blue: 0,
          intensity: 0,
          pan: 0,
          tilt: 0,
          zoom: 0.5,
          frost: 0,
        },
      ],
    ]),
  );

  instance.group.updateMatrixWorld(true);

  const basePosition = new Vector3();
  const headPosition = new Vector3();

  instance.nodeObjects.get("Base")?.getWorldPosition(basePosition);
  instance.movingHeadData.headGroup.getWorldPosition(headPosition);
  // Apertures project along their local -Z axis.
  const beamTargetPosition = instance.emitters
    .get("MainEmitter")!
    .nodeGroup!.localToWorld(new Vector3(0, 0, -10));

  approx(instance.movingHeadData.yokeGroup.rotation.y, 0);
  approx(instance.movingHeadData.headGroup.rotation.x, 0);
  assert.ok(
    basePosition.y > headPosition.y,
    `expected hanging base above head, got base=${basePosition.y} head=${headPosition.y}`,
  );
  assert.ok(
    beamTargetPosition.y < headPosition.y,
    `expected zero tilt to aim below the head, got target=${beamTargetPosition.y} head=${headPosition.y}`,
  );
});

/** Verifies moving-head pan and tilt values are signed offsets from the zero reference. */
test("moving head pan/tilt values are applied as signed offsets from zero", () => {
  const instance = buildMovingHeadFixture("fixture-2", [
    { label: "Main", parameters: [] },
  ]);

  updateMovingHeadColors(
    instance,
    new Map([
      [
        "Main",
        {
          red: 0,
          green: 0,
          blue: 0,
          intensity: 0,
          pan: 90 / 540,
          tilt: -45 / 270,
          zoom: 0.5,
          frost: 0,
        },
      ],
    ]),
  );

  approx(instance.movingHeadData.yokeGroup.rotation.y, MathUtils.degToRad(90));
  approx(instance.movingHeadData.headGroup.rotation.x, MathUtils.degToRad(-45));
});

/** Verifies missing pan and tilt output keeps the fallback moving head in its neutral load pose. */
test("moving head keeps yoke arms on x axis when pan and tilt output is absent", () => {
  const elementWithPanTilt: FixtureElement = {
    label: "Head",
    parameters: [parameter("Pan", 540), parameter("Tilt", 270)],
  };
  const instance = buildMovingHeadFixture("fixture-missing-pan-tilt", [
    elementWithPanTilt,
  ]);
  const dmx = extractVisualizerDmx({}, elementWithPanTilt);

  assert.equal(dmx.pan, undefined);
  assert.equal(dmx.tilt, undefined);

  updateMovingHeadColors(instance, new Map([["Head", dmx]]));
  instance.group.updateMatrixWorld(true);

  const leftArm = instance.group.getObjectByName("LeftArm");
  const rightArm = instance.group.getObjectByName("RightArm");
  assert.ok(leftArm);
  assert.ok(rightArm);

  const leftPosition = new Vector3();
  const rightPosition = new Vector3();
  leftArm.getWorldPosition(leftPosition);
  rightArm.getWorldPosition(rightPosition);

  assert.ok(leftPosition.x < rightPosition.x);
  approx(leftPosition.z, rightPosition.z);
  approx(instance.movingHeadData.yokeGroup.rotation.y, 0);
  approx(instance.movingHeadData.headGroup.rotation.x, 0);
});

/** Verifies explicitly asserted zero pan and tilt keep the fallback moving head in its load pose. */
test("moving head keeps neutral pose when pan and tilt output is zero", () => {
  const elementWithPanTilt: FixtureElement = {
    label: "Head",
    parameters: [parameter("Pan", 540), parameter("Tilt", 270)],
  };
  const instance = buildMovingHeadFixture("fixture-zero-pan-tilt", [
    elementWithPanTilt,
  ]);
  const dmx = extractVisualizerDmx({ Pan: 0, Tilt: 0 }, elementWithPanTilt);

  assert.equal(dmx.pan, 0);
  assert.equal(dmx.tilt, 0);

  updateMovingHeadColors(instance, new Map([["Head", dmx]]));

  approx(instance.movingHeadData.yokeGroup.rotation.y, 0);
  approx(instance.movingHeadData.headGroup.rotation.x, 0);
});

/** Verifies signed pan and tilt outputs are treated as logical degree offsets, not raw DMX fractions. */
test("moving head treats signed pan and tilt output as degree offsets", () => {
  const elementWithPanTilt: FixtureElement = {
    label: "Head",
    parameters: [parameter("Pan", 65_535), parameter("Tilt", 65_535)],
  };
  const instance = buildMovingHeadFixture("fixture-signed-pan-tilt", [
    elementWithPanTilt,
  ]);
  const dmx = extractVisualizerDmx({ Pan: 90, Tilt: -45 }, elementWithPanTilt);
  const elementDmx = extractElementDmxData(
    { Pan: 90, Tilt: -45 },
    elementWithPanTilt,
  );

  assert.equal(dmx.pan, 90 / 540);
  assert.equal(dmx.tilt, -45 / 270);
  assert.equal(elementDmx.Pan, 90 / 540);
  assert.equal(elementDmx.Tilt, -45 / 270);
  assert.equal(elementDmx.pan, 90 / 540);
  assert.equal(elementDmx.tilt, -45 / 270);

  updateMovingHeadColors(instance, new Map([["Head", dmx]]));

  approx(instance.movingHeadData.yokeGroup.rotation.y, MathUtils.degToRad(90));
  approx(instance.movingHeadData.headGroup.rotation.x, MathUtils.degToRad(-45));
});

/** Cell anchors and selection proxies must follow fixture placement through parent transforms. */
test("fallback LED bar hangs emitters below the housing and follows fixture transforms", () => {
  const instance = buildSimpleLedBar("fixture-led", [
    { label: "Pixel 1" } as FixtureElement,
    { label: "Pixel 2" } as FixtureElement,
  ]);

  instance.group.updateMatrixWorld(true);

  const housingPosition = new Vector3();
  const emitterPosition = new Vector3();

  instance.group.getObjectByName("Housing")?.getWorldPosition(housingPosition);
  instance.emitters.get("0")?.mesh.getWorldPosition(emitterPosition);

  assert.ok(
    housingPosition.y > emitterPosition.y,
    `expected LED housing above emitters, got housing=${housingPosition.y} emitter=${emitterPosition.y}`,
  );
  const anchor = instance.emitters.get("0")!.mesh;
  const proxy = instance.ledBarData.cellSelectionMeshes[0];
  const localAnchor = anchor.position.clone();
  const localProxy = proxy.position.clone();
  instance.group.position.set(3, 4, 5);
  instance.group.rotation.set(0.2, 0.8, -0.3);
  instance.group.scale.set(2, 1, 0.5);
  instance.group.updateMatrixWorld(true);
  assert.ok(
    anchor
      .getWorldPosition(new Vector3())
      .distanceTo(localAnchor.applyMatrix4(instance.group.matrixWorld)) < 1e-10,
  );
  assert.ok(
    proxy
      .getWorldPosition(new Vector3())
      .distanceTo(localProxy.applyMatrix4(instance.group.matrixWorld)) < 1e-10,
  );
});

/** Fixture photometry is distributed across cells without inventing a combined aperture or depending on cell count. */
test("LED bars retain independent cell optics and conserve supplied fixture flux", () => {
  const physical = {
    beamType: BeamType.Wash,
    beamAngle: 2,
    fieldAngle: 6,
    lumens: 6000,
  };
  for (const count of [12, 60]) {
    const elements = Array.from(
      { length: count },
      (_, i) => ({ label: `Pixel ${i + 1}` }) as FixtureElement,
    );
    const instance = buildSimpleLedBar("optical-bar", elements, physical);
    instance.group.updateMatrixWorld(true);
    let flux = 0;
    const positions = new Set<number>();
    for (const emitter of instance.emitters.values()) {
      assert.ok(emitter.optics);
      assert.equal(emitter.optics.physical.beamAngle, 2);
      assert.equal(emitter.optics.physical.fieldAngle, 6);
      flux += emitter.optics.physical.lumens!;
      positions.add(emitter.mesh.position.x);
      const direction = new Vector3(0, 0, -1).transformDirection(
        emitter.mesh.matrixWorld,
      );
      assert.ok(direction.distanceTo(new Vector3(0, -1, 0)) < 1e-10);
    }
    assert.equal(flux, 6000);
    assert.equal(positions.size, count);
    assert.equal(physical.lumens, 6000);
    const unspecified = buildSimpleLedBar("unspecified", elements);
    assert.ok(
      [...unspecified.emitters.values()].every(
        (emitter) => emitter.optics === undefined,
      ),
    );
  }
});

/** Verifies fallback strobe panels rotate around their base attachment point. */
test("fallback strobe rotates around its base attachment point", () => {
  const instance = buildStrobePanelFixture("fixture-strobe", []);

  updateStrobePanelColors(instance, new Map());
  instance.group.updateMatrixWorld(true);

  const leftArm = instance.group.getObjectByName("LeftArm");
  const base = instance.group.getObjectByName("Base");
  const face = instance.group.getObjectByName("Face");
  const topPixel = instance.strobePanelData.pixelMeshes[0];
  const panelPosition = new Vector3();
  const basePosition = new Vector3();
  const topPixelPosition = new Vector3();

  assert.ok(leftArm);
  assert.ok(base);
  assert.ok(face);

  instance.strobePanelData.panelGroup.getWorldPosition(panelPosition);
  base.getWorldPosition(basePosition);
  topPixel.getWorldPosition(topPixelPosition);

  const leftArmSize = boxGeometrySize(
    leftArm as unknown as { geometry: unknown },
  );
  const baseSize = boxGeometrySize(base as unknown as { geometry: unknown });
  const faceLocalPosition = face as { position: { y: number } };
  const armPosition = leftArm as { position: { y: number } };
  const baseLocalPosition = base as { position: { y: number } };
  const armTopY = armPosition.position.y + leftArmSize.height / 2;
  const armBottomY = armPosition.position.y - leftArmSize.height / 2;

  approx(armBottomY, 0);
  approx(baseLocalPosition.position.y, armBottomY);
  approx(instance.strobePanelData.panelGroup.position.y, armTopY);
  approx(basePosition.y, 0);
  assert.ok(
    panelPosition.y < basePosition.y,
    `expected zero-rotation strobe model to hang below the base pivot, got panel=${panelPosition.y} base=${basePosition.y}`,
  );
  assert.ok(
    baseSize.width > leftArmSize.width * 2,
    `expected base to span between both arms, got baseWidth=${baseSize.width} armWidth=${leftArmSize.width}`,
  );
  approx(faceLocalPosition.position.y, 0);
  assert.ok(
    topPixelPosition.y < basePosition.y,
    `expected zero-rotation emitter face below the base pivot, got topPixel=${topPixelPosition.y} base=${basePosition.y}`,
  );

  instance.group.rotation.x = Math.PI;
  instance.group.updateMatrixWorld(true);
  instance.strobePanelData.panelGroup.getWorldPosition(panelPosition);
  topPixel.getWorldPosition(topPixelPosition);

  assert.ok(
    panelPosition.y > basePosition.y,
    `expected 180 degree fixture rotation to pivot around the base and lift the panel, got panel=${panelPosition.y} base=${basePosition.y}`,
  );
  assert.ok(
    topPixelPosition.y > 0,
    `expected sample-data 180 degree rotation to lift the strobe above the floor, got topPixel=${topPixelPosition.y}`,
  );
});

/** Verifies asserted zero tilt keeps the strobe matrix at its neutral reference pose. */
test("strobe matrix treats zero tilt as neutral reference", () => {
  const instance = buildStrobePanelFixture(
    "fixture-strobe-zero-tilt",
    controlFirstStrobeElements(),
  );

  updateStrobePanelColors(
    instance,
    new Map([
      ["Tilt Axis", { red: 0, green: 0, blue: 0, intensity: 0, tilt: 0 }],
    ]),
  );

  approx(
    instance.strobePanelData.panelGroup.rotation.x,
    MathUtils.degToRad(-90),
  );
});

test("strobe renderer maps control-first profiles to the physical emitters", () => {
  const instance = buildStrobePanelFixture(
    "fixture-strobe",
    controlFirstStrobeElements(),
  );

  updateStrobePanelColors(
    instance,
    new Map([
      ["RGB Pixel 1", { red: 1, green: 0, blue: 0, intensity: 1 }],
      ["RGB Pixel 78", { red: 0, green: 0, blue: 0, intensity: 1 }],
      [
        "Strobe Dimmer 1",
        { red: 0, green: 0, blue: 0, intensity: 0, white: 1 },
      ],
    ]),
  );

  const firstPixelMaterial = instance.strobePanelData.pixelMeshes[0]
    .material as MeshBasicMaterial;
  const firstWhiteMaterial = instance.strobePanelData.whiteSegmentMeshes[0]
    .material as MeshBasicMaterial;

  assert.ok(
    firstPixelMaterial.color.r > 0.9 &&
      firstPixelMaterial.color.g < 0.01 &&
      firstPixelMaterial.color.b < 0.01,
    `expected first pixel to read RGB Pixel 1, got ${firstPixelMaterial.color.r},${firstPixelMaterial.color.g},${firstPixelMaterial.color.b}`,
  );
  assert.ok(
    firstWhiteMaterial.color.r < 0.01,
    `expected first strobe segment to stay dark, got ${firstWhiteMaterial.color.r}`,
  );
});

/** Verifies the 20-segment strobe matrix profile renders and controls all twenty white segments. */
test("strobe renderer supports twenty white segments", () => {
  const instance = buildStrobePanelFixture(
    "fixture-strobe-20-segment",
    controlFirstStrobeElements(20),
  );

  updateStrobePanelColors(
    instance,
    new Map([
      [
        "Strobe Dimmer 20",
        { red: 0, green: 0, blue: 0, intensity: 1, white: 1 },
      ],
    ]),
  );

  assert.equal(instance.strobePanelData.whiteSegmentMeshes.length, 20);
  assert.equal(instance.strobePanelData.whiteSegmentElementLabels.length, 20);
  const lastWhiteMaterial = instance.strobePanelData.whiteSegmentMeshes[19]
    .material as MeshBasicMaterial;
  assert.ok(
    lastWhiteMaterial.color.r > 0.9,
    `expected the twentieth white segment to follow Strobe Dimmer 20, got ${lastWhiteMaterial.color.r}`,
  );
});

test("rgb strobe bar renderer maps requested element groups left-to-right", () => {
  const instance = buildRgbStrobeBarFixture(
    "fixture-rgb-strobe-bar",
    rgbStrobeBarElements(),
  );

  updateStrobePanelColors(
    instance,
    new Map([
      [
        "White Segment 1",
        { red: 1, green: 1, blue: 1, intensity: 1, white: 1 },
      ],
      ["Top RGB Segment 1", { red: 1, green: 0, blue: 0, intensity: 1 }],
      ["Bottom RGB Segment 24", { red: 0, green: 0, blue: 1, intensity: 1 }],
    ]),
  );

  const firstWhiteMaterial = instance.strobePanelData.whiteSegmentMeshes[0]
    .material as MeshBasicMaterial;
  const firstTopMaterial = instance.strobePanelData.pixelMeshes[0]
    .material as MeshBasicMaterial;
  const lastBottomMaterial = instance.strobePanelData.pixelMeshes[47]
    .material as MeshBasicMaterial;

  assert.ok(
    firstWhiteMaterial.color.r > 0.9 &&
      firstWhiteMaterial.color.g > 0.9 &&
      firstWhiteMaterial.color.b > 0.9,
    `expected first white segment to follow White Segment 1, got ${firstWhiteMaterial.color.r},${firstWhiteMaterial.color.g},${firstWhiteMaterial.color.b}`,
  );
  assert.ok(
    firstTopMaterial.color.r > 0.9 &&
      firstTopMaterial.color.g < 0.01 &&
      firstTopMaterial.color.b < 0.01,
    `expected first top segment to follow Top RGB Segment 1, got ${firstTopMaterial.color.r},${firstTopMaterial.color.g},${firstTopMaterial.color.b}`,
  );
  assert.ok(
    lastBottomMaterial.color.r < 0.01 &&
      lastBottomMaterial.color.g < 0.01 &&
      lastBottomMaterial.color.b > 0.9,
    `expected last bottom segment to follow Bottom RGB Segment 24, got ${lastBottomMaterial.color.r},${lastBottomMaterial.color.g},${lastBottomMaterial.color.b}`,
  );

  updateStrobePanelColors(
    instance,
    new Map([
      [
        "White Segment 1",
        { red: 1, green: 1, blue: 1, intensity: 0, white: 1 },
      ],
    ]),
  );
  assert.ok(
    firstWhiteMaterial.color.r < 0.01 &&
      firstWhiteMaterial.color.g < 0.01 &&
      firstWhiteMaterial.color.b < 0.01,
    `expected first white segment to follow vdimmer, got ${firstWhiteMaterial.color.r},${firstWhiteMaterial.color.g},${firstWhiteMaterial.color.b}`,
  );

  const firstTopMesh = instance.strobePanelData.pixelMeshes[0];
  const lastBottomMesh = instance.strobePanelData.pixelMeshes[47];
  const firstTopSize = boxGeometrySize(firstTopMesh);
  const firstWhiteSize = boxGeometrySize(
    instance.strobePanelData.whiteSegmentMeshes[0],
  );
  const housing =
    instance.strobePanelData.panelGroup.getObjectByName("Housing");
  assert.ok(housing);
  const housingSize = boxGeometrySize(
    housing as unknown as { geometry: unknown },
  );

  approx(firstTopSize.width / firstTopSize.height, 5 / 2);
  approx(firstWhiteSize.width / firstWhiteSize.height, 5);
  approx(
    firstTopMesh.position.y +
      firstTopSize.height / 2 -
      (lastBottomMesh.position.y - firstTopSize.height / 2),
    2 * 0.0254,
  );
  approx(housingSize.width, 1);
  approx(housingSize.height, 3 * 0.0254);
  approx(housingSize.depth, 3 * 0.0254);
});

/**
 * Verifies indexed non-GDTF updates still drive RGB strobe bar white segments through virtual dimmer.
 */
test("rgb strobe bar renderer maps indexed white segment virtual dimmer", () => {
  const instance = buildRgbStrobeBarFixture(
    "fixture-rgb-strobe-bar-indexed",
    rgbStrobeBarElements(),
  );

  updateStrobePanelColors(
    instance,
    new Map([
      ["0", { red: 1, green: 1, blue: 1, intensity: 1, white: 1 }],
      ["24", { red: 1, green: 0, blue: 0, intensity: 1 }],
    ]),
  );

  const firstWhiteMaterial = instance.strobePanelData.whiteSegmentMeshes[0]
    .material as MeshBasicMaterial;
  const firstTopMaterial = instance.strobePanelData.pixelMeshes[0]
    .material as MeshBasicMaterial;

  assert.ok(
    firstWhiteMaterial.color.r > 0.9 &&
      firstWhiteMaterial.color.g > 0.9 &&
      firstWhiteMaterial.color.b > 0.9,
    `expected indexed white segment to light, got ${firstWhiteMaterial.color.r},${firstWhiteMaterial.color.g},${firstWhiteMaterial.color.b}`,
  );
  assert.ok(
    firstTopMaterial.color.r > 0.9 &&
      firstTopMaterial.color.g < 0.01 &&
      firstTopMaterial.color.b < 0.01,
    `expected indexed top segment to light red, got ${firstTopMaterial.color.r},${firstTopMaterial.color.g},${firstTopMaterial.color.b}`,
  );

  updateStrobePanelColors(
    instance,
    new Map([["0", { red: 1, green: 1, blue: 1, intensity: 0, white: 1 }]]),
  );

  assert.ok(
    firstWhiteMaterial.color.r < 0.01 &&
      firstWhiteMaterial.color.g < 0.01 &&
      firstWhiteMaterial.color.b < 0.01,
    `expected indexed white segment to follow virtual dimmer, got ${firstWhiteMaterial.color.r},${firstWhiteMaterial.color.g},${firstWhiteMaterial.color.b}`,
  );
});

/**
 * Verifies explicit Generic renderers override supplied GDTF geometry in previews and scenes.
 */
test("renderer registry prefers explicit Generic renderers over GDTF geometry", () => {
  const geometry = emptyGeometry();

  assert.equal(detectRendererType(FixtureLayout.StrobeMatrix), "strobe-panel");
  const matrix = buildFixtureWithRenderer(
    "fixture-generic-gdtf-strobe",
    geometry,
    controlFirstStrobeElements(),
    undefined,
    SCENE_RENDER_PROFILE,
    FixtureLayout.StrobeMatrix,
  );
  assert.equal(matrix.rendererType, "strobe-panel");
  assert.ok(matrix.group.getObjectByName("Face"));
  assert.ok(matrix.group.getObjectByName("LeftArm"));

  const bar = buildFixtureWithRenderer(
    "fixture-generic-rgb-strobe-bar",
    geometry,
    rgbStrobeBarElements(),
    undefined,
    SCENE_RENDER_PROFILE,
    FixtureLayout.RgbStrobeBar,
  );
  assert.equal(bar.rendererType, "strobe-panel");
  assert.equal(bar.strobePanelData?.layout, "rgb-strobe-bar");

  const wash = buildFixtureWithRenderer(
    "fixture-rotating-wash-beam",
    geometry,
    rotatingWashBeamElements(),
    undefined,
    SCENE_RENDER_PROFILE,
    FixtureLayout.RotatingWashBeam,
  );
  assert.equal(wash.rendererType, "rotating-wash-beam");
  assert.equal(wash.rotatingWashBeamData?.beamEmitters.length, 12);

  const spot = buildFixtureWithRenderer(
    "fixture-generic-moving-spot",
    geometry,
    [{ label: "Main", parameters: [] }],
    undefined,
    SCENE_RENDER_PROFILE,
    FixtureLayout.MovingHead,
  );
  assert.equal(spot.rendererType, "moving-head");
  const leftArm = spot.group.getObjectByName("LeftArm");
  const rightArm = spot.group.getObjectByName("RightArm");
  assert.ok(leftArm);
  assert.ok(rightArm);
  assert.ok(leftArm.position.x < 0);
  assert.ok(rightArm.position.x > 0);
  approx(leftArm.position.z, 0);
  approx(rightArm.position.z, 0);
});

/**
 * Verifies the Generic wash beam renderer presents beams and strip pixels left-to-right.
 */
test("generic wash beam renderer maps beams and strips left-to-right", () => {
  const instance = buildRotatingWashBeamFixture(
    "fixture-rotating-wash-beam",
    rotatingWashBeamElements(),
  );

  updateRotatingWashBeamColors(
    instance,
    new Map([
      ["0", { red: 0, green: 0, blue: 0, intensity: 1, tilt: 0, zoom: 0.5 }],
      ["1", { red: 1, green: 0, blue: 0, intensity: 1 }],
      ["12", { red: 0, green: 0, blue: 1, intensity: 1 }],
      ["13", { red: 0, green: 1, blue: 0, intensity: 1 }],
      ["36", { red: 1, green: 1, blue: 0, intensity: 1 }],
    ]),
  );

  const firstBeamMaterial = instance.rotatingWashBeamData.beamEmitters[0]
    .lensMesh.material as MeshBasicMaterial;
  const lastBeamMaterial = instance.rotatingWashBeamData.beamEmitters[11]
    .lensMesh.material as MeshBasicMaterial;
  const firstTopStripMaterial = instance.rotatingWashBeamData
    .stripPixelMeshes[0].material as MeshBasicMaterial;
  const lastBottomStripMaterial = instance.rotatingWashBeamData
    .stripPixelMeshes[23].material as MeshBasicMaterial;

  assert.ok(
    firstBeamMaterial.color.r > 0.9 &&
      firstBeamMaterial.color.g < 0.01 &&
      firstBeamMaterial.color.b < 0.01,
    `expected first beam to follow Beam 1, got ${firstBeamMaterial.color.r},${firstBeamMaterial.color.g},${firstBeamMaterial.color.b}`,
  );
  assert.ok(
    lastBeamMaterial.color.r < 0.01 &&
      lastBeamMaterial.color.g < 0.01 &&
      lastBeamMaterial.color.b > 0.9,
    `expected last beam to follow Beam 12, got ${lastBeamMaterial.color.r},${lastBeamMaterial.color.g},${lastBeamMaterial.color.b}`,
  );
  assert.ok(
    firstTopStripMaterial.color.r < 0.01 &&
      firstTopStripMaterial.color.g > 0.9 &&
      firstTopStripMaterial.color.b < 0.01,
    `expected first top strip pixel to follow Top Strip Pixel 1, got ${firstTopStripMaterial.color.r},${firstTopStripMaterial.color.g},${firstTopStripMaterial.color.b}`,
  );
  assert.ok(
    lastBottomStripMaterial.color.r > 0.9 &&
      lastBottomStripMaterial.color.g > 0.9 &&
      lastBottomStripMaterial.color.b < 0.01,
    `expected last bottom strip pixel to follow Bottom Strip Pixel 12, got ${lastBottomStripMaterial.color.r},${lastBottomStripMaterial.color.g},${lastBottomStripMaterial.color.b}`,
  );

  const base = instance.nodeObjects.get("Base");
  const housing = instance.nodeObjects.get("Housing");
  assert.ok(base);
  assert.ok(housing);
  assert.equal(base.parent, instance.group);
  const housingSize = boxGeometrySize(
    housing as unknown as { geometry: unknown },
  );
  const baseRail = base.getObjectByName("BaseRail");
  assert.ok(baseRail);
  const baseRailSize = boxGeometrySize(
    baseRail as unknown as { geometry: unknown },
  );
  approx(housingSize.width, 0.922);
  approx(housingSize.height, 0.215);
  approx(baseRailSize.width, 1.0);
  const housingPosition = housing as unknown as { position: { y: number } };
  const baseRailPosition = baseRail as unknown as { position: { y: number } };
  const fixtureTopY = housingPosition.position.y + housingSize.height / 2;
  const fixtureBottomY = baseRailPosition.position.y - baseRailSize.height / 2;
  approx(fixtureTopY - fixtureBottomY, 15 * 0.0254);
  approx(baseRail.position.z, 0);
  approx(base.getObjectByName("LeftPivotSupport")?.position.z ?? NaN, 0);
  approx(base.getObjectByName("RightPivotSupport")?.position.z ?? NaN, 0);
  approx(base.getObjectByName("LeftPivotBoss")?.position.z ?? NaN, 0);
  approx(base.getObjectByName("RightPivotBoss")?.position.z ?? NaN, 0);

  instance.group.updateMatrixWorld(true);
  const beamOrigin =
    instance.rotatingWashBeamData.beamEmitters[0].beamNode.localToWorld(
      new Vector3(0, 0, 0),
    );
  const beamTip =
    instance.rotatingWashBeamData.beamEmitters[0].beamNode.localToWorld(
      new Vector3(0, -1, 0),
    );
  const beamDirection = beamTip.sub(beamOrigin).normalize();

  assert.ok(
    instance.rotatingWashBeamData.beamEmitters[0].optical.beamColor!.intensity >
      0.01,
  );
  approx(
    instance.rotatingWashBeamData.tiltGroup.rotation.x,
    MathUtils.degToRad(-90),
  );
  assert.ok(
    beamDirection.y > 0.9,
    `expected zero tilt to aim upward, got ${beamDirection.x},${beamDirection.y},${beamDirection.z}`,
  );
});

/** Verifies asserted zero tilt keeps the Generic wash beam at its neutral reference pose. */
test("generic wash beam treats zero tilt as neutral reference", () => {
  const instance = buildRotatingWashBeamFixture(
    "fixture-rotating-wash-beam-zero-tilt",
    rotatingWashBeamElements(),
  );

  updateRotatingWashBeamColors(
    instance,
    new Map([
      ["0", { red: 0, green: 0, blue: 0, intensity: 1, tilt: 0, zoom: 0.5 }],
    ]),
  );

  approx(
    instance.rotatingWashBeamData.tiltGroup.rotation.x,
    MathUtils.degToRad(-90),
  );
});

/**
 * Verifies each Generic wash lens publishes its own optical color and intensity to the shared batch.
 */
test("generic wash beam apertures keep independent optical output", () => {
  const instance = buildRotatingWashBeamFixture(
    "fixture-rotating-wash-beam-independent-apertures",
    rotatingWashBeamElements(),
  );

  updateRotatingWashBeamColors(
    instance,
    new Map([
      [
        "0",
        { red: 0, green: 0, blue: 0, intensity: 1, tilt: 135 / 270, zoom: 0.5 },
      ],
      ["1", { red: 0, green: 0, blue: 0, intensity: 0 }],
      ["2", { red: 1, green: 0, blue: 0, intensity: 1 }],
    ]),
  );

  const [firstBeam, secondBeam] = instance.rotatingWashBeamData.beamEmitters;
  assert.notEqual(firstBeam.optical.beamColor, secondBeam.optical.beamColor);
  assert.equal(firstBeam.optical.beamColor!.intensity, 0);
  assert.equal(secondBeam.optical.beamColor!.intensity, 1);
  assert.ok(
    secondBeam.optical.beamColor!.red > 0.9,
    `expected second aperture to stay red, got ${secondBeam.optical.beamColor!.red}`,
  );
});

/**
 * Verifies the Generic wash beam zero/default speed matches the moving-head baseline.
 */
test("generic wash beam zero tilt speed uses moving-head baseline", () => {
  const controlElement = rotatingWashBeamElements()[0];
  const controlDmx = extractElementDmxData(
    { "Tilt Speed": 128 },
    controlElement,
  );
  const spotSpeedDmx = extractElementDmxData(
    { "Pan/Tilt Speed": 128 },
    { label: "Head", parameters: [customParameter("Pan/Tilt Speed")] },
  );
  const strobeSpeedDmx = extractElementDmxData(
    { "Rotation Speed": 128 },
    {
      label: "Rotation Speed",
      parameters: [customParameter("Rotation Speed")],
    },
  );
  const ambiguousCustomDmx = extractElementDmxData(
    { Custom: 255 },
    controlElement,
  );
  approx(controlDmx["Tilt Speed"], 128 / 255);
  approx(controlDmx.tiltSpeed, 128 / 255);
  approx(spotSpeedDmx.tiltSpeed, 128 / 255);
  approx(strobeSpeedDmx.tiltSpeed, 128 / 255);
  approx(ambiguousCustomDmx.tiltSpeed, 3 / 13);
  assert.equal(ambiguousCustomDmx["Tilt Speed"], undefined);

  const zeroSpeed = buildRotatingWashBeamFixture(
    "fixture-rotating-wash-beam-zero-speed",
    rotatingWashBeamElements(),
  );
  const defaultSpeed = buildRotatingWashBeamFixture(
    "fixture-rotating-wash-beam-default-speed",
    rotatingWashBeamElements(),
  );
  const fast = buildRotatingWashBeamFixture(
    "fixture-rotating-wash-beam-fast",
    rotatingWashBeamElements(),
  );
  const initialControl = {
    red: 0,
    green: 0,
    blue: 0,
    intensity: 1,
    tilt: 0,
    tiltSpeed: 1,
    zoom: 0.5,
  };

  updateRotatingWashBeamColors(zeroSpeed, new Map([["0", initialControl]]));
  updateRotatingWashBeamColors(defaultSpeed, new Map([["0", initialControl]]));
  updateRotatingWashBeamColors(fast, new Map([["0", initialControl]]));

  zeroSpeed.rotatingWashBeamData.lastUpdateTime = performance.now() - 500;
  defaultSpeed.rotatingWashBeamData.lastUpdateTime = performance.now() - 500;
  fast.rotatingWashBeamData.lastUpdateTime = performance.now() - 1000;

  updateRotatingWashBeamColors(
    zeroSpeed,
    new Map([
      [
        "0",
        {
          red: 0,
          green: 0,
          blue: 0,
          intensity: 1,
          tilt: 135 / 270,
          tiltSpeed: 0,
          zoom: 0.5,
        },
      ],
    ]),
  );
  updateRotatingWashBeamColors(
    defaultSpeed,
    new Map([
      [
        "0",
        {
          red: 0,
          green: 0,
          blue: 0,
          intensity: 1,
          tilt: 135 / 270,
          zoom: 0.5,
        },
      ],
    ]),
  );
  updateRotatingWashBeamColors(
    fast,
    new Map([
      [
        "0",
        {
          red: 0,
          green: 0,
          blue: 0,
          intensity: 1,
          tilt: 135 / 270,
          tiltSpeed: 1,
          zoom: 0.5,
        },
      ],
    ]),
  );

  const initialTilt = MathUtils.degToRad(-90);
  const targetTilt = MathUtils.degToRad(45);
  const zeroSpeedTilt = zeroSpeed.rotatingWashBeamData.tiltGroup.rotation.x;
  const defaultSpeedTilt =
    defaultSpeed.rotatingWashBeamData.tiltGroup.rotation.x;
  const fastTilt = fast.rotatingWashBeamData.tiltGroup.rotation.x;

  assert.ok(zeroSpeedTilt > initialTilt && zeroSpeedTilt < targetTilt);
  approx(zeroSpeedTilt, MathUtils.degToRad(0), 0.03);
  approx(defaultSpeedTilt, MathUtils.degToRad(0), 0.03);
  approx(fastTilt, targetTilt);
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

/** Verifies strobe matrix tilt direction and emitter transforms stay in sync. */
test("strobe tilt refreshes every emitter world matrix", () => {
  const instance = buildStrobePanelFixture(
    "fixture-strobe",
    controlFirstStrobeElements(),
  );
  const emitters = [
    ...instance.strobePanelData.pixelMeshes,
    ...instance.strobePanelData.whiteSegmentMeshes,
  ];

  updateStrobePanelColors(
    instance,
    new Map([
      ["Tilt Axis", { red: 0, green: 0, blue: 0, intensity: 0, tilt: 0 }],
    ]),
  );
  instance.strobePanelData.lastUpdateTime = performance.now() - 1000;
  const neutralRotation = instance.strobePanelData.panelGroup.rotation.x;
  const neutralEmitterNormal = new Vector3(0, 0, 1).applyQuaternion(
    emitters[0].getWorldQuaternion(emitters[0].quaternion.clone()),
  );
  const neutralPositions = emitters.map((mesh) =>
    new Vector3().setFromMatrixPosition(mesh.matrixWorld),
  );
  assert.ok(
    neutralEmitterNormal.y < -0.9,
    `expected strobe emitters to face downward at neutral tilt, got ${neutralEmitterNormal.y}`,
  );

  updateStrobePanelColors(
    instance,
    new Map([
      ["Tilt Axis", { red: 0, green: 0, blue: 0, intensity: 0, tilt: -0.25 }],
      [
        "Rotation Speed",
        { red: 0, green: 0, blue: 0, intensity: 0, tiltSpeed: 0 },
      ],
    ]),
  );
  const tiltedPositions = emitters.map((mesh) =>
    new Vector3().setFromMatrixPosition(mesh.matrixWorld),
  );
  assert.ok(
    instance.strobePanelData.panelGroup.rotation.x < neutralRotation,
    "expected negative strobe tilt to rotate below the neutral angle",
  );
  approx(
    instance.strobePanelData.panelGroup.rotation.x,
    MathUtils.degToRad(-157.5),
  );

  for (let index = 0; index < emitters.length; index++) {
    assert.ok(
      neutralPositions[index].distanceTo(tiltedPositions[index]) > 1e-6,
      `expected emitter ${index} world matrix to follow panel tilt`,
    );
  }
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

/** Verifies a spot fixture with no additive RGB output still renders an open beam. */
test("moving head spot uses white beam when intensity has no RGB output", () => {
  const spotElement: FixtureElement = {
    label: "Head",
    parameters: [parameter("Intensity"), customParameter("Color Wheel")],
  };
  const instance = buildMovingHeadFixture("fixture-generic-spot-white", [
    spotElement,
  ]);
  const dmx = extractElementDmxData(
    { Intensity: 255 },
    spotElement,
  ) as MovingHeadTestDmx;

  updateMovingHeadColors(instance, new Map([["Head", dmx]]));

  const lensMesh = instance.emitters.get("MainEmitter")?.mesh;
  assert.ok(lensMesh, "expected moving-head main emitter mesh");
  const lensMaterial = (
    lensMesh as unknown as {
      material: MeshBasicMaterial;
    }
  ).material;
  assert.ok(instance.emitters.get("MainEmitter")!.beamColor!.intensity > 0.01);
  assert.ok(
    lensMaterial.color.r > 0.9 &&
      lensMaterial.color.g > 0.9 &&
      lensMaterial.color.b > 0.9,
    `expected intensity-only spot beam to render white, got ${lensMaterial.color.r},${lensMaterial.color.g},${lensMaterial.color.b}`,
  );
});

/** Verifies the Generic spot color wheel red slot drives the moving-head beam color. */
test("moving head spot decodes Generic color wheel red", () => {
  const spotElement: FixtureElement = {
    label: "Head",
    parameters: [parameter("Intensity"), customParameter("Color Wheel")],
  };
  const instance = buildMovingHeadFixture("fixture-generic-spot-red", [
    spotElement,
  ]);
  const dmx = extractElementDmxData(
    { Intensity: 255, "Color Wheel": 8 },
    spotElement,
  ) as MovingHeadTestDmx;

  updateMovingHeadColors(instance, new Map([["Head", dmx]]));

  const lensMesh = instance.emitters.get("MainEmitter")?.mesh;
  assert.ok(lensMesh, "expected moving-head main emitter mesh");
  const lensMaterial = (
    lensMesh as unknown as {
      material: MeshBasicMaterial;
    }
  ).material;
  assert.ok(instance.emitters.get("MainEmitter")!.beamColor!.intensity > 0.01);
  assert.ok(
    lensMaterial.color.r > 0.9 &&
      lensMaterial.color.g < 0.01 &&
      lensMaterial.color.b < 0.01,
    `expected color-wheel red spot beam, got ${lensMaterial.color.r},${lensMaterial.color.g},${lensMaterial.color.b}`,
  );
});

/** Verifies an open color wheel leaves a head's RGB mix as its beam color and a color slot filters it. */
test("moving head color wheel filters its RGB mix", () => {
  const headElement: FixtureElement = {
    label: "Head",
    parameters: [
      parameter("Intensity"),
      parameter("Red"),
      parameter("Green"),
      parameter("Blue"),
      customParameter("Color Wheel"),
    ],
  };
  const instance = buildMovingHeadFixture("fixture-rgb-open-wheel", [
    headElement,
  ]);
  const dmx = extractElementDmxData(
    { Intensity: 255, Red: 255, Green: 0, Blue: 0, "Color Wheel": 0 },
    headElement,
  ) as MovingHeadTestDmx;

  updateMovingHeadColors(instance, new Map([["Head", dmx]]));

  const beam = instance.emitters.get("MainEmitter")!.beamColor!;
  assert.ok(
    beam.red > 0.9 && beam.green < 0.01 && beam.blue < 0.01,
    `expected the RGB red mix behind an open wheel, got ${beam.red},${beam.green},${beam.blue}`,
  );

  const filtered = extractElementDmxData(
    { Intensity: 255, Red: 255, Green: 255, Blue: 0, "Color Wheel": 8 },
    headElement,
  ) as MovingHeadTestDmx;
  updateMovingHeadColors(instance, new Map([["Head", filtered]]));
  const redFiltered = instance.emitters.get("MainEmitter")!.beamColor!;
  assert.ok(
    redFiltered.red > 0.9 &&
      redFiltered.green < 0.01 &&
      redFiltered.blue < 0.01,
    `expected the red slot to filter the yellow mix to red, got ${redFiltered.red},${redFiltered.green},${redFiltered.blue}`,
  );
});

/** Verifies Generic half-color wheel slots split the beam instead of mixing RGB. */
test("moving head spot decodes Generic color wheel split colors", () => {
  const spotElement: FixtureElement = {
    label: "Head",
    parameters: [parameter("Intensity"), customParameter("Color Wheel")],
  };
  const instance = buildMovingHeadFixture("fixture-generic-spot-split", [
    spotElement,
  ]);
  const dmx = extractElementDmxData(
    { Intensity: 255, "Color Wheel": 100 },
    spotElement,
  ) as MovingHeadTestDmx;

  updateMovingHeadColors(instance, new Map([["Head", dmx]]));

  const beam = instance.emitters.get("MainEmitter")!.beamColor!;
  assert.ok(beam.intensity > 0.01);
  assert.ok(
    beam.red > 0.9 && beam.green > 0.9 && beam.blue > 0.9,
    `expected primary split color to remain white, got ${beam.red},${beam.green},${beam.blue}`,
  );
  assert.ok(
    (beam.secondaryRed ?? 1) < 0.01 &&
      (beam.secondaryGreen ?? 0) > 0.9 &&
      (beam.secondaryBlue ?? 1) < 0.01,
    `expected secondary split color to remain green, got ${beam.secondaryRed},${beam.secondaryGreen},${beam.secondaryBlue}`,
  );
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
        geometryType: GeometryType.Axis,
        transform: identityTransform(),
        axes: [AxisType.Pan],
        controlledElement,
        parentIndex: -1,
      },
      {
        name: "TiltAxis",
        geometryType: GeometryType.Axis,
        transform: identityTransform(),
        axes: [AxisType.Tilt],
        controlledElement,
        parentIndex: 0,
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

/** Ensures rendering depends on explicit layout rather than editable manufacturer/model names. */
test("explicit layouts select renderers without fixture names", () => {
  assert.equal(
    detectRendererType(FixtureLayout.RotatingWashBeam),
    "rotating-wash-beam",
  );
  assert.equal(detectRendererType(FixtureLayout.RgbStrobeBar), "strobe-panel");
  assert.equal(detectRendererType(undefined), "gdtf");
  const instance = buildRotatingWashBeamFixture(
    "linear-wash",
    rotatingWashBeamElements().slice(0, 11),
    10,
  );
  assert.equal(instance.rotatingWashBeamData.beamEmitters.length, 10);
  assert.equal(instance.rotatingWashBeamData.stripPixelMeshes.length, 0);
  disposeRotatingWashBeam(instance);
});

/** Source photometry overrides fallback values and rebuilds only when the physical definition changes. */
test("moving heads publish resolved output to the shared atmospheric batch", () => {
  const scene = new Scene();
  const context = createOpticalRenderContext(scene, float(-100), {
    surfaceLighting: true,
  });
  const manager = new FixtureManager(scene);
  const beams = new BeamManager(scene);
  const updater = new BeamUpdater(beams);
  const fixture: RenderableFixture = {
    uid: "shared-head",
    fixtureId: 1,
    make: "Generic",
    model: "Head",
    position: { x: 0, y: 2, z: 0 },
    rotation: { x: 0, y: 0, z: 0 },
    elements: [{ label: "Head", parameters: [] } as unknown as FixtureElement],
    layout: FixtureLayout.MovingHead,
    physical: SPOT_PHYSICAL,
    physicalSignature: fixturePhysicalSignature(SPOT_PHYSICAL),
  };
  manager.syncFixtures([fixture]);
  const instance = manager.getFixtureInstance(fixture.uid)!;
  updater.syncWithFixtures(manager.getAllFixtureInstances());
  const colors = new Map([
    ["Head", { red: 1, green: 0, blue: 0, intensity: 1 }],
  ]);
  updateMovingHeadColors(
    instance as ReturnType<typeof buildMovingHeadFixture>,
    colors,
  );
  updater.updateFixtureBeam(fixture.uid, instance, colors);
  const draw = context.scene
    .children[0] as import("three/webgpu").InstancedMesh;
  assert.equal(draw.count, 1);
  const direction = new Vector3().fromBufferAttribute(
    draw.geometry.getAttribute("volumeForward"),
    0,
  );
  assert.ok(Math.abs(direction.length() - 1) < 1e-6);
  assert.ok(direction.y < -0.99);
  colors.get("Head")!.intensity = 0;
  updateMovingHeadColors(
    instance as ReturnType<typeof buildMovingHeadFixture>,
    colors,
  );
  updater.updateFixtureBeam(fixture.uid, instance, colors);
  assert.equal(draw.count, 0);
  manager.syncFixtures([]);
  beams.dispose();
});

/**
 * A built-in 15°/30° head's published field edge follows normalized zoom across its native
 * range (30° zoomed out, 22.5° mid, 15° focused) and keeps its native 30° field without a zoom
 * channel, rather than widening the field a second time. Its display color reaches the batch
 * linearized once, like every other aperture's.
 */
test("built-in moving-head zoom maps across native optics in the shared batch", () => {
  const scene = new Scene();
  const context = createOpticalRenderContext(scene, float(-100), {});
  const manager = new FixtureManager(scene);
  const beams = new BeamManager(scene);
  const updater = new BeamUpdater(beams);
  const fixture: RenderableFixture = {
    uid: "zoom-head",
    fixtureId: 1,
    make: "Generic",
    model: "Head",
    position: { x: 0, y: 2, z: 0 },
    rotation: { x: 0, y: 0, z: 0 },
    elements: [{ label: "Head", parameters: [] } as unknown as FixtureElement],
    layout: FixtureLayout.MovingHead,
    physical: SPOT_PHYSICAL,
    physicalSignature: fixturePhysicalSignature(SPOT_PHYSICAL),
  };
  manager.syncFixtures([fixture]);
  const instance = manager.getFixtureInstance(fixture.uid)!;
  updater.syncWithFixtures(manager.getAllFixtureInstances());
  const draw = context.scene
    .children[0] as import("three/webgpu").InstancedMesh;
  /** Publishes one frame at a normalized zoom and returns the field edge's full angle. */
  const edgeAt = (zoom: number | undefined) => {
    const colors = new Map([
      ["Head", { red: 0.5, green: 1, blue: 0, intensity: 1, zoom }],
    ]);
    updateMovingHeadColors(
      instance as ReturnType<typeof buildMovingHeadFixture>,
      colors,
    );
    updater.updateFixtureBeam(fixture.uid, instance, colors);
    const slope = draw.geometry.getAttribute("volumeOptics").getX(0);
    return (360 / Math.PI) * Math.atan(slope);
  };
  approx(edgeAt(undefined), 30);
  approx(edgeAt(0), 30);
  approx(edgeAt(0.5), 22.5);
  approx(edgeAt(1), 15);
  // Full green carries the shared photometric scale, so the ratio isolates linearized red.
  const radiance = draw.geometry.getAttribute("volumeRadiance");
  approx(
    radiance.getX(0) / radiance.getY(0),
    new Color().setRGB(0.5, 0, 0, SRGBColorSpace).r,
  );
  manager.syncFixtures([]);
  beams.dispose();
});

/** Imported parent controls and wheel media survive the moving-head adapter and reach beam rendering. */
test("moving-head layout preserves inherited optical controls", () => {
  const scene = new Scene();
  const context = createOpticalRenderContext(scene, float(-100), {
    surfaceLighting: true,
  });
  const manager = new FixtureManager(scene);
  const beams = new BeamManager(scene);
  const updater = new BeamUpdater(beams);
  const geometry: FixtureGeometry = {
    gdtfPath: "imported.gdtf",
    roots: [0],
    nodes: [
      {
        name: "Head",
        geometryType: GeometryType.Generic,
        parentIndex: -1,
        transform: identityTransform(),
      },
      {
        name: "Lens",
        geometryType: GeometryType.Beam,
        parentIndex: 0,
        transform: identityTransform(),
        beam: {
          physical: {
            beamType: BeamType.Spot,
            beamAngle: 8,
            fieldAngle: 12,
            lumens: 4200,
            colorTemperature: 6500,
          },
          radius: 0.06,
          throwRatio: 1,
          rectangleRatio: 1,
        },
        opticalParameters: [
          { element: 0, attribute: { type: "Zoom" } },
          { element: 0, attribute: { type: "Gobo" } },
        ],
      },
    ],
  };
  const head: FixtureElement = {
    label: "Head",
    parameters: [
      {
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
      },
      {
        ...parameter("Gobo"),
        functions: [
          {
            name: "Gobo",
            attribute: "Gobo1",
            optical: { kind: OpticalFunctionKind.GoboSelect, wheel: 1 },
            dmx_from: 0,
            dmx_to: 255,
            physical_from: 0,
            physical_to: 1,
            sets: [
              { name: "Breakup", dmx_from: 0, dmx_to: 255, media: "breakup" },
            ],
          },
        ],
      },
    ],
  };
  const fixture: RenderableFixture = {
    uid: "imported-head",
    fixtureId: 1,
    make: "Imported",
    model: "Head",
    position: { x: 0, y: 2, z: 0 },
    rotation: { x: 0, y: 0, z: 0 },
    elements: [head],
    layout: FixtureLayout.MovingHead,
    geometry,
    physicalSignature: fixturePhysicalSignature(undefined),
  };
  manager.syncFixtures([fixture]);
  const instance = manager.getFixtureInstance(fixture.uid)!;
  const emitter = instance.emitters.get("MainEmitter")!;
  assert.deepEqual(
    emitter.opticalParameters?.map(({ parameterIndex }) => parameterIndex),
    [0, 1],
  );
  assert.equal(emitter.gdtfPath, geometry.gdtfPath);
  const media: string[][] = [];
  const state = new EmitterOpticalState(emitter, (path, name) => {
    media.push([path, name]);
    return { index: 7, status: "ready" };
  });
  assert.deepEqual(media, [["imported.gdtf", "breakup"]]);
  /** Evaluates the head's zoom at a DMX value into the records renderers receive. */
  const colors = (zoom: number) =>
    new Map(
      extractFixtureDmxData([head], [{ Zoom: zoom, Gobo: 1 }]).map(
        ([label, dmx]) => [
          label,
          { ...dmx, red: 1, green: 1, blue: 1, intensity: 1 },
        ],
      ),
    );
  state.update(colors(0));
  assert.equal(state.gobos[0].slot, 7);
  // Avoid starting a network fetch in this node-only rendering regression.
  emitter.gdtfPath = undefined;
  updater.syncWithFixtures(manager.getAllFixtureInstances());
  const narrowColors = colors(0);
  updateMovingHeadColors(
    instance as ReturnType<typeof buildMovingHeadFixture>,
    narrowColors,
  );
  updater.updateFixtureBeam(fixture.uid, instance, narrowColors);
  const draw = context.scene
    .children[0] as import("three/webgpu").InstancedMesh;
  const optics = draw.geometry.getAttribute("volumeOptics");
  const narrow = optics.getX(0);
  updater.updateFixtureBeam(fixture.uid, instance, colors(255));
  assert.ok(optics.getX(0) > narrow * 2);
  manager.syncFixtures([]);
  beams.dispose();
});

/** Independent wash apertures share a draw while decorative strip pixels remain surface emitters. */
test("rotating wash routes each lens independently to shared atmosphere", () => {
  const scene = new Scene();
  const context = createOpticalRenderContext(scene, float(-100), {
    surfaceLighting: true,
  });
  const manager = new FixtureManager(scene);
  const beams = new BeamManager(scene);
  const updater = new BeamUpdater(beams);
  const elements = rotatingWashBeamElements();
  const fixture: RenderableFixture = {
    uid: "shared-wash",
    fixtureId: 1,
    make: "Generic",
    model: "Wash",
    position: { x: 0, y: 2, z: 0 },
    rotation: { x: 0, y: 0, z: 0 },
    elements,
    layout: FixtureLayout.RotatingWashBeam,
    physical: WASH_PHYSICAL,
    physicalSignature: fixturePhysicalSignature(WASH_PHYSICAL),
  };
  manager.syncFixtures([fixture]);
  const instance = manager.getFixtureInstance(fixture.uid)! as ReturnType<
    typeof buildRotatingWashBeamFixture
  > & { rendererType: "rotating-wash-beam" };
  updater.syncWithFixtures(manager.getAllFixtureInstances());
  const colors = new Map(
    elements.map((element) => [
      element.label,
      { red: 1, green: 0, blue: 0, intensity: 1 },
    ]),
  );
  updateRotatingWashBeamColors(instance, colors);
  updater.updateFixtureBeam(fixture.uid, instance, colors);
  const draw = context.scene
    .children[0] as import("three/webgpu").InstancedMesh;
  assert.equal(draw.count, 12);
  assert.equal(context.scene.children.length, 1);
  const positions = draw.geometry.getAttribute("volumeOrigin");
  assert.equal(
    new Set(Array.from({ length: 12 }, (_, i) => positions.getX(i))).size,
    12,
  );
  colors.get(
    instance.rotatingWashBeamData.beamEmitters[0].elementLabel,
  )!.intensity = 0;
  updateRotatingWashBeamColors(instance, colors);
  updater.updateFixtureBeam(fixture.uid, instance, colors);
  assert.equal(draw.count, 11);
  manager.syncFixtures([]);
  updater.syncWithFixtures(manager.getAllFixtureInstances());
  assert.equal(draw.count, 0);
  beams.dispose();
});

/** Source photometry overrides fallback values and rebuilds only when the physical definition changes. */
test("fixture photometry reaches built-in moving heads and updates without changing placement", () => {
  const manager = new FixtureManager(new Scene());
  const physical = {
    beamType: BeamType.Spot,
    beamAngle: 8,
    fieldAngle: 12,
    lumens: 4200,
    colorTemperature: 6500,
  };
  const fixture: RenderableFixture = {
    uid: "physical-head",
    fixtureId: 1,
    make: "Generic",
    model: "Head",
    position: { x: 1, y: 2, z: 3 },
    rotation: { x: 0, y: 0, z: 0 },
    elements: [{ label: "Main", parameters: [] } as unknown as FixtureElement],
    layout: FixtureLayout.MovingHead,
    physical,
    physicalSignature: fixturePhysicalSignature(physical),
  };
  manager.syncFixtures([fixture]);
  const initial = manager.getFixtureInstance(fixture.uid)!;
  assert.equal(initial.movingHeadData?.beamAngleDeg, 8);
  assert.equal(initial.movingHeadData?.fieldAngleDeg, 12);
  assert.equal(
    initial.emitters.get("MainEmitter")?.optics?.physical.lumens,
    4200,
  );
  const updatedPhysical = { ...physical, beamAngle: 4 };
  const updated = {
    ...fixture,
    physical: updatedPhysical,
    physicalSignature: fixturePhysicalSignature(updatedPhysical),
  };
  manager.syncFixtures([updated]);
  const rebuilt = manager.getFixtureInstance(fixture.uid)!;
  assert.notEqual(rebuilt, initial);
  assert.equal(rebuilt.movingHeadData?.beamAngleDeg, 4);
  assert.deepEqual(rebuilt.group.position.toArray(), [1, 2, 3]);
  manager.syncFixtures([updated]);
  assert.equal(manager.getFixtureInstance(fixture.uid), rebuilt);
  manager.syncFixtures([]);
});

/** Ensures editing layout rebuilds a fixture once, while renaming preserves its renderer. */
test("fixture manager rebuilds changed layouts and preserves renamed layouts", () => {
  const manager = new FixtureManager(new Scene());
  const fixture: RenderableFixture = {
    uid: "editable-layout",
    fixtureId: 1,
    make: "Generic",
    model: "Wash",
    position: { x: 0, y: 0, z: 0 },
    rotation: { x: 0, y: 0, z: 0 },
    elements: rotatingWashBeamElements(),
    layout: FixtureLayout.RotatingWashBeam,
    physicalSignature: fixturePhysicalSignature(undefined),
  };
  manager.syncFixtures([fixture]);
  const original = manager.getFixtureInstance(fixture.uid);
  manager.syncFixtures([
    { ...fixture, make: "Renamed", model: "Custom label" },
  ]);
  assert.equal(manager.getFixtureInstance(fixture.uid), original);
  const updated = {
    ...fixture,
    elements: fixture.elements.slice(0, 11),
    layout: FixtureLayout.LinearWashBar,
  };
  manager.syncFixtures([updated]);
  const rebuilt = manager.getFixtureInstance(fixture.uid);
  assert.notEqual(rebuilt, original);
  assert.equal(rebuilt?.rotatingWashBeamData?.beamEmitters.length, 10);
  manager.syncFixtures([updated]);
  assert.equal(manager.getFixtureInstance(fixture.uid), rebuilt);
  manager.syncFixtures([]);
});
