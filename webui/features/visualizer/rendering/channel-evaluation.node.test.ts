// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/** Tests for evaluating GDTF mode masters, relations, profiles and channel sets. */

import assert from "node:assert/strict";
import test, { before } from "node:test";
import {
  type Attribute,
  type DmxSlots,
  DmxValueResolution,
  type FixtureElement,
  MergeStrategy,
  type ParameterFunction,
  type ParameterMetadata,
  ParameterValuePolarity,
  RelationKind,
} from "../../../types";
import {
  evaluateElementChannels,
  evaluateFixtureChannels,
  loadFixtureEvaluation,
} from "./channel-evaluation";
import { fixedUp } from "./fixed-up-profiles.test-support";
import {
  extractFixtureDmxData as extractRawFixtureDmxData,
  resetDmxPool,
} from "./visualizer-dmx";

/** Extracts visualizer values after fixing up color functions as the engine does on patch. */
const extractFixtureDmxData: typeof extractRawFixtureDmxData = (
  elements,
  outputs,
) => extractRawFixtureDmxData(fixedUp(elements), outputs);

before(() => loadFixtureEvaluation());

/** Builds 8-bit parameter metadata with optional profile functions and slots. */
function parameter(
  attribute: Attribute,
  functions?: ParameterFunction[],
  dmx_slots?: DmxSlots,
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
    dmx_slots,
  };
}

/** Builds a function over a DMX range with a 0-1 physical scale. */
function fn(
  name: string,
  dmx_from: number,
  dmx_to: number,
  extra: Partial<ParameterFunction> = {},
): ParameterFunction {
  return {
    name,
    attribute: name,
    dmx_from,
    dmx_to,
    physical_from: 0,
    physical_to: 1,
    ...extra,
  };
}

/** Asserts a value lies within a tolerance of the expected value. */
function near(
  actual: number | undefined,
  expected: number,
  message: string,
  tolerance = 0.01,
) {
  assert.ok(
    actual !== undefined && Math.abs(actual - expected) < tolerance,
    `${message}: expected ${expected}, got ${actual}`,
  );
}

const control: Attribute = { type: "Custom", data: { label: "Control" } };

/** Builds a pixel bar: a body dimmer with `slots` and one red pixel following it. */
function pixelBar(slots: DmxSlots, kind: RelationKind): FixtureElement[] {
  return [
    {
      label: "Body",
      parameters: [
        parameter({ type: "Intensity" }, [fn("Dimmer", 0, 255)], slots),
      ],
    },
    {
      label: "Pixel",
      parameters: [
        parameter({ type: "Red" }, [
          fn("ColorAdd_R", 0, 255, {
            relations: [
              {
                master: { element: 0, attribute: { type: "Intensity" } },
                kind,
              },
            ],
          }),
        ]),
      ],
    },
  ];
}

/** Verifies a mode master in another element selects between overlapping functions. */
test("mode masters select overlapping functions across elements", () => {
  const elements: FixtureElement[] = [
    { label: "Base", parameters: [parameter(control)] },
    {
      label: "Head",
      parameters: [
        parameter({ type: "StrobeShutter" }, [
          fn("Shutter1", 0, 255, {
            mode_master: {
              master: { element: 0, attribute: control },
              dmx_from: 0,
              dmx_to: 127,
            },
          }),
          fn("Shutter1Strobe", 0, 255, {
            mode_master: {
              master: { element: 0, attribute: control },
              dmx_from: 128,
              dmx_to: 255,
            },
          }),
        ]),
      ],
    },
  ];
  const shutter = (controlValue: number) =>
    evaluateFixtureChannels(elements, [
      { Control: controlValue },
      { StrobeShutter: 200 },
    ]).channels[1][0]?.function?.name;
  assert.equal(shutter(10), "Shutter1");
  assert.equal(shutter(200), "Shutter1Strobe");
});

/** Verifies relations with real masters scale or replace the follower level. */
test("physical relation masters scale or replace follower levels", () => {
  const slots: DmxSlots = {
    type: "Explicit",
    data: { dmx_break: 1, offsets: [1] },
  };
  const red = (kind: RelationKind) =>
    evaluateFixtureChannels(pixelBar(slots, kind), [
      { Intensity: 127.5 },
      { Red: 255 },
    ]).channels[1][0]?.level;
  near(red(RelationKind.Multiply), 0.5, "multiply");
  near(red(RelationKind.Override), 0.5, "override");
  const dim = evaluateFixtureChannels(pixelBar(slots, RelationKind.Override), [
    { Intensity: 51 },
    { Red: 0 },
  ]).channels[1][0]?.level;
  near(dim, 0.2, "override ignores follower level");
});

/** Verifies virtual masters are left to the console, which already applied them. */
test("virtual relation masters are not applied again", () => {
  const level = evaluateFixtureChannels(
    pixelBar({ type: "Virtual" }, RelationKind.Multiply),
    [{ Intensity: 0 }, { Red: 255 }],
  ).channels[1][0]?.level;
  near(level, 1, "console-scaled follower");
});

/** Verifies a pixel following a body dimmer is lit by its own color, not dimmed twice. */
test("relation followers do not inherit the fixture-level dimmer", () => {
  resetDmxPool();
  const slots: DmxSlots = {
    type: "Explicit",
    data: { dmx_break: 1, offsets: [1] },
  };
  const [, [, pixel]] = extractFixtureDmxData(
    pixelBar(slots, RelationKind.Multiply),
    [{ Intensity: 127.5 }, { Red: 255 }],
  );
  near(pixel.intensity, 0.5, "pixel intensity from relation");
  near(pixel.red, 1, "pixel color normalized");
});

/**
 * Verifies the Pixel Line layout: pixels follow their own virtual dimmer
 * (already applied by the console), while a body dimmer no relation names
 * still masters the whole fixture.
 */
test("unlinked body dimmers master pixels whose own dimmers are virtual", () => {
  resetDmxPool();
  const elements: FixtureElement[] = [
    {
      label: "Body",
      parameters: [parameter({ type: "Intensity" }, [fn("Dimmer", 0, 255)])],
    },
    {
      label: "Pixel",
      parameters: [
        parameter({ type: "Red" }, [
          fn("ColorRGB_Red", 0, 255, {
            relations: [
              {
                master: { element: 1, attribute: { type: "Intensity" } },
                kind: RelationKind.Multiply,
              },
            ],
          }),
        ]),
        parameter({ type: "Intensity" }, [fn("Dimmer", 0, 255)], {
          type: "Virtual",
        }),
      ],
    },
  ];
  // The console already scaled red by the pixel dimmer (255 × 0.4 = 102).
  const [, [, pixel]] = extractFixtureDmxData(elements, [
    { Intensity: 127.5 },
    { Red: 102, Intensity: 102 },
  ]);
  near(pixel.red, 1, "pixel hue");
  near(pixel.intensity, 0.4 * 0.5, "pixel dimmer and body dimmer");
});

/** Verifies relation levels resolve through a chain of physical masters. */
test("physical relation chains compose", () => {
  const slots: DmxSlots = {
    type: "Explicit",
    data: { dmx_break: 1, offsets: [1] },
  };
  const follow = (element: number) => ({
    relations: [
      {
        master: { element, attribute: { type: "Intensity" } as Attribute },
        kind: RelationKind.Multiply,
      },
    ],
  });
  const elements: FixtureElement[] = [
    {
      label: "Group",
      parameters: [parameter({ type: "Intensity" }, [fn("D", 0, 255)], slots)],
    },
    {
      label: "Cell",
      parameters: [
        parameter({ type: "Intensity" }, [fn("D", 0, 255, follow(0))], slots),
      ],
    },
    {
      label: "Pixel",
      parameters: [parameter({ type: "Red" }, [fn("R", 0, 255, follow(1))])],
    },
  ];
  const { channels } = evaluateFixtureChannels(elements, [
    { Intensity: 127.5 },
    { Intensity: 127.5 },
    { Red: 255 },
  ]);
  near(channels[2][0]?.level, 0.25, "red × cell × group");
});

/**
 * Verifies a real dimmer feeding a virtual pixel dimmer is not applied
 * again: the console already folded the whole chain into the pixel's output.
 */
test("chains through a virtual dimmer are left to the console", () => {
  const slots: DmxSlots = {
    type: "Explicit",
    data: { dmx_break: 1, offsets: [1] },
  };
  const follow = (element: number) => ({
    relations: [
      {
        master: { element, attribute: { type: "Intensity" } as Attribute },
        kind: RelationKind.Multiply,
      },
    ],
  });
  const elements: FixtureElement[] = [
    {
      label: "Body",
      parameters: [parameter({ type: "Intensity" }, [fn("D", 0, 255)], slots)],
    },
    {
      label: "Pixel",
      parameters: [
        parameter({ type: "Intensity" }, [fn("D", 0, 255, follow(0))], {
          type: "Virtual",
        }),
        parameter({ type: "Red" }, [fn("R", 0, 255, follow(1))]),
      ],
    },
  ];
  // The console output red = 255 × body 0.5.
  const { channels } = evaluateFixtureChannels(elements, [
    { Intensity: 127.5 },
    { Intensity: 255, Red: 127.5 },
  ]);
  near(channels[1][1]?.level, 0.5, "red as output by the console");
});

/**
 * Verifies a dimmer that masters a non-emitter channel of its own element
 * (here the shutter) still dims the element.
 */
test("dimmers mastering non-emitter channels still dim their element", () => {
  resetDmxPool();
  const elements: FixtureElement[] = [
    {
      label: "Head",
      parameters: [
        parameter({ type: "Intensity" }, [fn("Dimmer", 0, 255)]),
        parameter({ type: "StrobeShutter" }, [
          fn("Shutter1", 0, 255, {
            relations: [
              {
                master: { element: 0, attribute: { type: "Intensity" } },
                kind: RelationKind.Multiply,
              },
            ],
          }),
        ]),
        // An open wheel slot lights the lamp white without additive color.
        parameter({ type: "Custom", data: { label: "Color1" } }, [
          fn("Color1", 0, 255, {
            sets: [
              {
                name: "Open",
                dmx_from: 0,
                dmx_to: 255,
                color: { x: 0.3127, y: 0.329, Y: 100 },
              },
            ],
          }),
        ]),
      ],
    },
  ];
  const [[, head]] = extractFixtureDmxData(elements, [
    { Intensity: 0, StrobeShutter: 255, Color1: 0 },
  ]);
  near(head.intensity, 0, "dark with the dimmer at 0");
});

/** Verifies a virtual dimmer no relation mentions does not master the fixture. */
test("unlinked virtual dimmers do not dim other elements", () => {
  resetDmxPool();
  const elements: FixtureElement[] = [
    {
      label: "Body",
      parameters: [
        parameter({ type: "Intensity" }, [fn("Dimmer", 0, 255)], {
          type: "Virtual",
        }),
      ],
    },
    { label: "Pixel", parameters: [parameter({ type: "Red" })] },
  ];
  const [, [, pixel]] = extractFixtureDmxData(elements, [
    { Intensity: 0 },
    { Red: 255 },
  ]);
  near(pixel.intensity, 1, "pixel lit by its own output");
});

/**
 * Verifies a dimmer an emitter follows in only one of its mode-dependent
 * functions dims the element while the emitter's function without the
 * relation is active, and reaches it through the relation otherwise.
 */
test("dimmers dim their element when the emitter's active function has no relation", () => {
  const elements: FixtureElement[] = [
    { label: "Base", parameters: [parameter(control)] },
    {
      label: "Head",
      parameters: [
        parameter({ type: "Intensity" }, [fn("Dimmer", 0, 255)]),
        parameter({ type: "Red" }, [
          fn("ColorAdd_R", 0, 255, {
            mode_master: {
              master: { element: 0, attribute: control },
              dmx_from: 0,
              dmx_to: 127,
            },
            relations: [
              {
                master: { element: 1, attribute: { type: "Intensity" } },
                kind: RelationKind.Multiply,
              },
            ],
          }),
          fn("ColorAdd_R", 0, 255, {
            mode_master: {
              master: { element: 0, attribute: control },
              dmx_from: 128,
              dmx_to: 255,
            },
          }),
        ]),
      ],
    },
  ];
  const head = (controlValue: number) => {
    resetDmxPool();
    const [, [, dmx]] = extractFixtureDmxData(elements, [
      { Control: controlValue },
      { Intensity: 51, Red: 255 },
    ]);
    return dmx;
  };
  near(head(10).intensity, 0.2, "dimmed through the relation");
  near(head(200).intensity, 0.2, "dimmed as the element's own dimmer");
  near(head(200).red, 1, "red at full while not following the dimmer");
});

/**
 * Verifies a physical body dimmer that only follows a virtual master still
 * dims pixels that do not follow it: following a channel says nothing about
 * what the dimmer itself controls.
 */
test("body dimmers following a virtual master still master the fixture", () => {
  resetDmxPool();
  const elements: FixtureElement[] = [
    {
      label: "Body",
      parameters: [
        parameter(
          { type: "Custom", data: { label: "Master" } },
          [fn("Master", 0, 255)],
          {
            type: "Virtual",
          },
        ),
        parameter({ type: "Intensity" }, [
          fn("Dimmer", 0, 255, {
            relations: [
              {
                master: {
                  element: 0,
                  attribute: { type: "Custom", data: { label: "Master" } },
                },
                kind: RelationKind.Multiply,
              },
            ],
          }),
        ]),
      ],
    },
    { label: "Pixel", parameters: [parameter({ type: "Red" })] },
  ];
  const [, [, pixel]] = extractFixtureDmxData(elements, [
    { Master: 255, Intensity: 51 },
    { Red: 255 },
  ]);
  near(pixel.intensity, 0.2, "pixel dimmed by the body dimmer");
});

/** Verifies elements without a dimmer take brightness from their color once. */
test("derived intensity rescales colors instead of squaring brightness", () => {
  resetDmxPool();
  const elements: FixtureElement[] = [
    { label: "Pixel", parameters: [parameter({ type: "Red" })] },
  ];
  const [[, pixel]] = extractFixtureDmxData(elements, [{ Red: 127.5 }]);
  near(pixel.intensity, 0.5, "intensity");
  near(pixel.red, 1, "red");
});

/** Verifies DMX profiles shape a function's physical value and sets override its range. */
test("profiles and channel sets map DMX to physical values", () => {
  const element: FixtureElement = {
    label: "Head",
    parameters: [
      parameter({ type: "Zoom" }, [
        fn("Zoom", 0, 255, {
          physical_from: 10,
          physical_to: 50,
          profile: [{ dmx_percent: 0, cfc0: 0, cfc1: 0, cfc2: 0.01, cfc3: 0 }],
          sets: [
            {
              name: "Narrow",
              dmx_from: 250,
              dmx_to: 255,
              physical_from: 4,
              physical_to: 5,
            },
          ],
        }),
      ]),
    ],
  };
  const half = evaluateElementChannels(element, { Zoom: 127.5 })[0];
  near(half?.fraction, 0.25, "squared profile at half DMX");
  // DMX 128 of 255 sits just past half-way.
  near(half?.physical, 20, "physical from profiled fraction", 0.1);
  const narrow = evaluateElementChannels(element, { Zoom: 255 })[0];
  near(narrow?.physical, 5, "set physical range");
  assert.equal(narrow?.set?.name, "Narrow");
});

/**
 * Verifies evaluated channels carry the evaluator's function and set indices, so per-frame
 * consumers can address profile tables without searching the metadata.
 */
test("evaluated channels report active function and set indices", () => {
  const element: FixtureElement = {
    label: "Head",
    parameters: [
      parameter({ type: "Zoom" }, [
        fn("Open", 0, 99),
        fn("Zoom", 100, 255, {
          sets: [
            { name: "Wide", dmx_from: 100, dmx_to: 199 },
            { name: "Narrow", dmx_from: 200, dmx_to: 255 },
          ],
        }),
      ]),
    ],
  };
  const open = evaluateElementChannels(element, { Zoom: 10 })[0];
  assert.equal(open?.function?.name, "Open");
  assert.equal(open?.functionIndex, 0);
  assert.equal(open?.setIndex, -1);
  const narrow = evaluateElementChannels(element, { Zoom: 230 })[0];
  assert.equal(narrow?.functionIndex, 1);
  assert.equal(narrow?.set?.name, "Narrow");
  assert.equal(narrow?.setIndex, 1);
});

/**
 * Verifies movement follows the profile's physical angles and rotation
 * speeds, using the MagicPanel FX layout: a 16-bit pan authored from 180° to
 * -360° and a separate rotate channel that stops below DMX 128.
 */
test("movement uses physical pan angles and rotation speeds", () => {
  resetDmxPool();
  const pan: ParameterMetadata = {
    ...parameter({ type: "Pan" }, [
      fn("Pan", 0, 65535, { physical_from: 180, physical_to: -360 }),
    ]),
    resolution: DmxValueResolution.Fine,
    value_polarity: ParameterValuePolarity.Signed,
    min: -360,
    max: 180,
    is_inverted: true,
  };
  const rotate = parameter({ type: "Custom", data: { label: "PanRotate" } }, [
    fn("PanMode", 0, 127, { physical_from: 0, physical_to: 0 }),
    fn("PanRotate", 128, 255, { physical_from: -240, physical_to: 240 }),
  ]);
  const elements: FixtureElement[] = [
    { label: "Yoke", parameters: [pan, rotate] },
  ];
  // Output values are after inversion: -180 sits a third of the way up.
  const [[, still]] = extractFixtureDmxData(elements, [
    { Pan: -180, PanRotate: 64 },
  ]);
  near(still.panDegrees, 0, "pan at 0°", 0.05);
  assert.equal(still.panRotation, undefined, "stopped");
  const [[, spinning]] = extractFixtureDmxData(elements, [
    { Pan: -360, PanRotate: 255 },
  ]);
  near(spinning.panDegrees, 180, "pan at 180°");
  near(spinning.panRotation, 240, "full speed");
});

/**
 * Verifies a pan function left at GDTF's default 0-1 physical range does not
 * pin the head within one degree; the normalized position is used instead.
 */
test("pan functions without an angular range use the normalized position", () => {
  resetDmxPool();
  const pan: ParameterMetadata = {
    ...parameter({ type: "Pan" }, [fn("Pan", 0, 255)]),
    value_polarity: ParameterValuePolarity.Signed,
  };
  const [[, head]] = extractFixtureDmxData(
    [{ label: "Head", parameters: [pan] }],
    [{ Pan: 127.5 }],
  );
  assert.equal(head.panDegrees, undefined, "no physical angle");
  assert.ok((head.pan ?? 0) > 0, "normalized pan still drives the joint");
});

/**
 * Verifies a pan function left at GDTF's default range still moves through
 * the angles its active channel set authors.
 */
test("pan channel sets with angles drive the joint in degrees", () => {
  resetDmxPool();
  const pan = parameter({ type: "Pan" }, [
    fn("Pan", 0, 255, {
      sets: [
        {
          name: "Sweep",
          dmx_from: 0,
          dmx_to: 255,
          physical_from: -270,
          physical_to: 270,
        },
      ],
    }),
  ]);
  const [[, head]] = extractFixtureDmxData(
    [{ label: "Head", parameters: [pan] }],
    [{ Pan: 255 }],
  );
  near(head.panDegrees, 270, "angle from the channel set");
});

/** Verifies signed parameters convert to DMX around their centre like the engine. */
test("signed outputs convert to DMX around the logical centre", () => {
  const pan: ParameterMetadata = {
    ...parameter({ type: "Pan" }),
    value_polarity: ParameterValuePolarity.Signed,
  };
  const element: FixtureElement = { label: "Head", parameters: [pan] };
  assert.equal(evaluateElementChannels(element, { Pan: 0 })[0]?.dmx, 128);
  assert.equal(evaluateElementChannels(element, { Pan: -127.5 })[0]?.dmx, 0);
});

/**
 * Verifies an inverted parameter's reported output, which already carries
 * the inversion, maps to the DMX value the console sends.
 */
test("inverted outputs map to the DMX value the console sends", () => {
  const dimmer: ParameterMetadata = {
    ...parameter({ type: "Intensity" }),
    is_inverted: true,
  };
  const element: FixtureElement = { label: "Head", parameters: [dimmer] };
  const channel = evaluateElementChannels(element, { Intensity: 51 })[0];
  assert.equal(channel?.dmx, 51);
  assert.equal(channel?.value, 51);
});

/**
 * Verifies a parameter the console reports no output for reads as its profile default, the
 * value the fixture receives on the wire, while a parameter without a default stays unread.
 */
test("parameters without output read as their profile default", () => {
  const tilt: ParameterMetadata = {
    ...parameter({ type: "Tilt" }, [
      fn("Tilt", 0, 255, { physical_from: 0, physical_to: 270 }),
    ]),
    default_dmx: 128,
  };
  const [tiltChannel, dimmerChannel] = evaluateElementChannels(
    {
      label: "Head",
      parameters: [
        tilt,
        parameter({ type: "Intensity" }, [fn("Dimmer", 0, 255)]),
      ],
    },
    {},
  );
  assert.equal(tiltChannel?.dmx, 128);
  near(tiltChannel?.physical, 135.5, "default tilt", 0.6);
  assert.equal(dimmerChannel, undefined);
});
