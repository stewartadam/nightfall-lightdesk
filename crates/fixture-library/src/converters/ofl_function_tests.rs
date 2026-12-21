// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Tests for converting OFL capabilities to profile functions.

use nightfall_dmx::prelude::*;
use nightfall_fixture_model::prelude::*;
use open_fixture_library::OflFixture;

use super::ofl::convert_ofl_to_fixture;

/// Builds a moving spot with a dimmer, shutter, zoom, focus, color wheel, gobo
/// rotation, keyword-valued speed and percentage pan, in one 16-bit-focus mode.
fn spot() -> OflFixture {
    let json = serde_json::json!({
        "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
        "name": "Test Spot",
        "categories": ["Moving Head"],
        "meta": { "authors": ["Test"], "createDate": "2024-01-01", "lastModifyDate": "2024-01-01" },
        "wheels": {
            "Color Wheel": {
                "slots": [
                    { "type": "Open" },
                    { "type": "Color", "name": "Red", "colors": ["#ff0000"] },
                    { "type": "Color", "name": "Blue", "colors": ["#0000ff"] }
                ]
            },
            "Gobo Wheel": {
                "slots": [{ "type": "Open" }, { "type": "Gobo", "name": "Dots" }]
            }
        },
        "availableChannels": {
            "Dimmer": {
                "capabilities": [
                    { "dmxRange": [0, 7], "type": "NoFunction" },
                    { "dmxRange": [8, 255], "type": "Intensity", "brightnessStart": "0%", "brightnessEnd": "100%" }
                ]
            },
            "Shutter": {
                "capabilities": [
                    { "dmxRange": [0, 7], "type": "ShutterStrobe", "shutterEffect": "Closed" },
                    { "dmxRange": [8, 15], "type": "ShutterStrobe", "shutterEffect": "Open" },
                    { "dmxRange": [16, 131], "type": "ShutterStrobe", "shutterEffect": "Strobe", "speedStart": "1Hz", "speedEnd": "20Hz" },
                    { "dmxRange": [132, 255], "type": "ShutterStrobe", "shutterEffect": "Pulse", "randomTiming": true, "speedStart": "slow", "speedEnd": "fast" }
                ]
            },
            "Zoom": { "capability": { "type": "Zoom", "angleStart": "10deg", "angleEnd": "40deg" } },
            "Focus": {
                "fineChannelAliases": ["Focus fine"],
                "dmxValueResolution": "8bit",
                "capabilities": [
                    { "dmxRange": [0, 127], "type": "Focus", "distanceStart": "near", "distanceEnd": "far" },
                    { "dmxRange": [128, 255], "type": "Focus", "comment": "Auto focus", "distanceStart": "2m", "distanceEnd": "20m" }
                ]
            },
            "Color Wheel": {
                "capabilities": [
                    { "dmxRange": [0, 9], "type": "WheelSlot", "slotNumber": 1 },
                    { "dmxRange": [10, 19], "type": "WheelSlot", "slotNumber": 2 },
                    { "dmxRange": [20, 255], "type": "WheelSlot", "slotNumber": 3 }
                ]
            },
            "Gobo Rotation": {
                "capabilities": [
                    { "dmxRange": [0, 127], "type": "WheelSlotRotation", "wheel": "Gobo Wheel", "angleStart": "0deg", "angleEnd": "360deg" },
                    { "dmxRange": [128, 255], "type": "WheelSlotRotation", "wheel": "Gobo Wheel", "speedStart": "-60rpm", "speedEnd": "60rpm" }
                ]
            },
            "Effect Speed": { "capability": { "type": "EffectSpeed", "speedStart": "slow", "speedEnd": "120bpm" } },
            "Pan": { "capability": { "type": "Pan", "angleStart": "0%", "angleEnd": "100%" } }
        },
        "modes": [{
            "name": "Full",
            "channels": ["Dimmer", "Shutter", "Zoom", "Focus", "Focus fine", "Color Wheel", "Gobo Rotation", "Effect Speed", "Pan"]
        }]
    });
    OflFixture::from_json(&json.to_string()).expect("spot should parse")
}

/// Returns the converted parameters of the spot's only mode, in DMX order.
fn parameters() -> Vec<ParameterMetadata> {
    let (fixture, _) = convert_ofl_to_fixture(&spot(), "Full", 1).expect("spot should convert");
    fixture.elements[0].parameters.clone()
}

/// Returns each function's attribute, DMX range, physical range and unit.
fn summary(parameter: &ParameterMetadata) -> Vec<(&str, u32, u32, f32, f32, PhysicalUnit)> {
    parameter
        .functions
        .iter()
        .map(|function| {
            (
                function.attribute.as_str(),
                function.dmx_from,
                function.dmx_to,
                function.physical_from,
                function.physical_to,
                function.physical_unit,
            )
        })
        .collect()
}

/// Verifies every capability becomes a function over its DMX range, and that the
/// capability covering the most values, not a leading "no function" range, picks
/// the parameter's attribute.
#[test]
fn capabilities_become_functions_and_the_widest_picks_the_attribute() {
    let dimmer = &parameters()[0];
    assert_eq!(dimmer.attribute, Attribute::Intensity);
    assert_eq!(
        summary(dimmer),
        [
            ("NoFeature", 0, 7, 0.0, 1.0, PhysicalUnit::None),
            ("Dimmer", 8, 255, 0.0, 100.0, PhysicalUnit::Percent),
        ]
    );
}

/// Verifies shutter effects map to GDTF shutter attributes, open and closed ranges
/// to the plain shutter, and that strobe speeds keep Hz while keywords turn into
/// OFL's percentages.
#[test]
fn shutter_effects_map_to_gdtf_shutter_functions() {
    let shutter = &parameters()[1];
    assert_eq!(shutter.attribute, Attribute::StrobeShutter);
    assert_eq!(
        summary(shutter),
        [
            ("Shutter1", 0, 7, 0.0, 1.0, PhysicalUnit::None),
            ("Shutter1", 8, 15, 0.0, 1.0, PhysicalUnit::None),
            (
                "Shutter1Strobe",
                16,
                131,
                1.0,
                20.0,
                PhysicalUnit::Frequency
            ),
            (
                "Shutter1StrobeRandomPulse",
                132,
                255,
                1.0,
                100.0,
                PhysicalUnit::Percent
            ),
        ]
    );
    assert_eq!(shutter.functions[0].name, "Closed");
    assert_eq!(shutter.functions[2].name, "Strobe 1Hz to 20Hz");
}

/// Verifies a zoom in degrees is classified as an optical zoom for the visualizer.
#[test]
fn zoom_in_degrees_is_an_optical_function() {
    let zoom = &parameters()[2];
    assert_eq!(zoom.attribute, Attribute::Zoom);
    assert_eq!(
        summary(zoom),
        [("Zoom", 0, 255, 10.0, 40.0, PhysicalUnit::Angle)]
    );
    assert!(zoom.functions[0].optical.is_some());
}

/// Verifies 8-bit capability ranges widen to a 16-bit parameter without gaps, and
/// that a capability's comment names its function.
#[test]
fn ranges_widen_contiguously_to_fine_parameters() {
    let focus = &parameters()[3];
    assert_eq!(focus.attribute, Attribute::Focus);
    assert_eq!(
        summary(focus),
        [
            ("Focus1", 0, 0x7FFF, 1.0, 100.0, PhysicalUnit::Percent),
            ("Focus1", 0x8000, 0xFFFF, 2.0, 20.0, PhysicalUnit::Length),
        ]
    );
    assert_eq!(focus.functions[1].name, "Auto focus");
}

/// Verifies wheel capabilities name the wheel's GDTF family and number, keep the
/// wheel's name, and make slot selection snap.
#[test]
fn wheel_capabilities_name_their_wheel_family() {
    let parameters = parameters();
    let color_wheel = &parameters[4];
    assert_eq!(
        color_wheel.attribute,
        Attribute::Custom {
            label: "Color1".to_string()
        }
    );
    assert!(color_wheel.is_snap);
    assert_eq!(
        summary(color_wheel),
        [("Color1", 0, 255, 0.0, 1.0, PhysicalUnit::None)]
    );
    assert_eq!(
        color_wheel.functions[0].wheel.as_deref(),
        Some("Color Wheel")
    );

    let rotation = &parameters[5];
    assert!(!rotation.is_snap);
    assert_eq!(
        summary(rotation),
        [
            ("Gobo1Pos", 0, 127, 0.0, 360.0, PhysicalUnit::Angle),
            (
                "Gobo1PosRotate",
                128,
                255,
                -360.0,
                360.0,
                PhysicalUnit::AngularSpeed
            ),
        ]
    );
}

/// Verifies a wheel channel reads as its wheel and snaps even when a spin range covers
/// more DMX values than its slots.
#[test]
fn wheel_slots_outrank_a_wider_spin_range() {
    let json = serde_json::json!({
        "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
        "name": "Scrolling Wheel",
        "categories": ["Moving Head"],
        "meta": { "authors": ["Test"], "createDate": "2024-01-01", "lastModifyDate": "2024-01-01" },
        "wheels": { "Color Wheel": { "slots": [{ "type": "Open" }, { "type": "Color", "colors": ["#ff0000"] }] } },
        "availableChannels": {
            "Color Wheel": {
                "capabilities": [
                    { "dmxRange": [0, 9], "type": "WheelSlot", "slotNumber": 1 },
                    { "dmxRange": [10, 19], "type": "WheelSlot", "slotNumber": 2 },
                    { "dmxRange": [20, 255], "type": "WheelRotation", "speedStart": "slow CW", "speedEnd": "fast CW" }
                ]
            }
        },
        "modes": [{ "name": "Default", "channels": ["Color Wheel"] }]
    });
    let ofl = OflFixture::from_json(&json.to_string()).expect("fixture should parse");
    let (fixture, _) = convert_ofl_to_fixture(&ofl, "Default", 1).expect("fixture should convert");
    let wheel = &fixture.elements[0].parameters[0];
    assert_eq!(
        wheel.attribute,
        Attribute::Custom {
            label: "Color1".to_string()
        }
    );
    assert!(wheel.is_snap);
    assert_eq!(wheel.functions.last().unwrap().attribute, "Color1WheelSpin");
}

/// Verifies neighbouring slots of one wheel form one function with a channel set per
/// slot, named after the wheel's slots and carrying their index and filter color.
#[test]
fn wheel_slots_become_channel_sets() {
    let color_wheel = &parameters()[4];
    let sets: Vec<_> = color_wheel.functions[0]
        .sets
        .iter()
        .map(|set| (set.name.as_str(), set.dmx_from, set.dmx_to, set.wheel_slot))
        .collect();
    assert_eq!(
        sets,
        [
            ("Open", 0, 9, Some(1)),
            ("Red", 10, 19, Some(2)),
            ("Blue", 20, 255, Some(3)),
        ]
    );
    let sets = &color_wheel.functions[0].sets;
    assert_eq!(sets[0].color, None);
    let red = sets[1].color.expect("red slot should carry its color");
    assert!((red.x - 0.64).abs() < 1e-3 && (red.y - 0.33).abs() < 1e-3);
    assert!((red.luminance - 21.26).abs() < 0.1);
}

/// Verifies a split color slot mixes its colors' light, half slots and scrolling
/// ranges get sets without a slot index, and slot runs on different wheels stay
/// separate functions.
#[test]
fn split_half_and_scrolling_slots_convert() {
    let json = serde_json::json!({
        "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
        "name": "Split Wheel",
        "categories": ["Effect"],
        "meta": { "authors": ["Test"], "createDate": "2024-01-01", "lastModifyDate": "2024-01-01" },
        "wheels": {
            "Colors": { "slots": [{ "type": "Color", "name": "Magenta", "colors": ["#ff0000", "#0000ff"] }, { "type": "Open" }] },
            "Gobos": { "slots": [{ "type": "Open" }] }
        },
        "availableChannels": {
            "Wheels": {
                "capabilities": [
                    { "dmxRange": [0, 9], "type": "WheelSlot", "wheel": "Colors", "slotNumber": 1 },
                    { "dmxRange": [10, 19], "type": "WheelSlot", "wheel": "Colors", "slotNumber": 1.5 },
                    { "dmxRange": [20, 99], "type": "WheelSlot", "wheel": "Colors", "slotNumberStart": 1, "slotNumberEnd": 2 },
                    { "dmxRange": [100, 255], "type": "WheelSlot", "wheel": "Gobos", "slotNumber": 1 }
                ]
            }
        },
        "modes": [{ "name": "Default", "channels": ["Wheels"] }]
    });
    let ofl = OflFixture::from_json(&json.to_string()).expect("fixture should parse");
    let (fixture, _) = convert_ofl_to_fixture(&ofl, "Default", 1).expect("fixture should convert");
    let functions = &fixture.elements[0].parameters[0].functions;
    let layout: Vec<_> = functions
        .iter()
        .map(|function| {
            let sets: Vec<_> = function
                .sets
                .iter()
                .map(|set| (set.name.as_str(), set.wheel_slot))
                .collect();
            (function.attribute.as_str(), function.name.as_str(), sets)
        })
        .collect();
    assert_eq!(
        layout,
        [
            (
                "Color1",
                "Colors",
                vec![
                    ("Magenta", Some(1)),
                    ("Slot 1.5", None),
                    ("Slot 1 to 2", None)
                ]
            ),
            ("Gobo1", "Gobos", vec![("Open", Some(1))]),
        ]
    );
    let magenta = functions[0].sets[0]
        .color
        .expect("split slot should mix its colors");
    assert!((magenta.luminance - (21.26 + 7.22) / 2.0).abs() < 0.1);
    assert!(magenta.x > 0.3 && magenta.y < 0.2, "{magenta:?}");
}

/// Verifies ends written in different units leave the range out, so it takes the
/// attribute's usual range or GDTF's 0 to 1, and that Pan
/// and Tilt only state physical values in degrees.
#[test]
fn mixed_units_and_percentage_positions_take_default_ranges() {
    let parameters = parameters();
    assert_eq!(
        summary(&parameters[6]),
        [("Effects1Rate", 0, 255, 0.0, 1.0, PhysicalUnit::None)]
    );
    assert_eq!(parameters[7].attribute, Attribute::Pan);
    assert_eq!(
        summary(&parameters[7]),
        [("Pan", 0, 255, -270.0, 270.0, PhysicalUnit::None)]
    );
}

/// Builds a fixture whose "Mode" trigger, resting at `mode_default`, switches two
/// aliases, with a second Generic channel listed beside it.
fn switching_fixture(mode_default: u32) -> OflFixture {
    let json = serde_json::json!({
        "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
        "name": "Switching Mover",
        "categories": ["Moving Head"],
        "meta": { "authors": ["Test"], "createDate": "2024-01-01", "lastModifyDate": "2024-01-01" },
        "availableChannels": {
            "Mode": {
                "defaultValue": mode_default,
                "capabilities": [
                    { "dmxRange": [0, 127], "type": "Generic", "switchChannels": { "Red / Speed": "Red", "Macro": null } },
                    { "dmxRange": [128, 255], "type": "Generic", "switchChannels": { "Red / Speed": "Speed", "Macro": "Shutter" } }
                ]
            },
            "Aux": { "capability": { "type": "Generic" } },
            "Red": { "capability": { "type": "ColorIntensity", "color": "Red" } },
            "Speed": { "capability": { "type": "Speed", "speedStart": "slow", "speedEnd": "fast" } },
            "Shutter": { "capability": { "type": "ShutterStrobe", "shutterEffect": "Strobe" } }
        },
        "modes": [
            { "name": "Switched", "channels": ["Aux", "Mode", "Red / Speed", "Macro"] },
            { "name": "No trigger", "channels": ["Red / Speed"] }
        ]
    });
    OflFixture::from_json(&json.to_string()).expect("fixture should parse")
}

/// A mode master condition as its master's attribute and DMX range.
type Condition = (Attribute, u32, u32);

/// Returns each function's attribute with its mode master's attribute and DMX range.
fn conditions(parameter: &ParameterMetadata) -> Vec<(&str, Option<Condition>)> {
    parameter
        .functions
        .iter()
        .map(|function| {
            let condition = function.mode_master.as_ref().map(|condition| {
                (
                    condition.master.attribute.clone(),
                    condition.dmx_from,
                    condition.dmx_to,
                )
            });
            (function.attribute.as_str(), condition)
        })
        .collect()
}

/// Verifies a switching alias drives every channel its trigger can select, each under
/// a condition on the trigger's range, skips ranges that leave the slot unused, and
/// names a generic trigger by its key so the condition finds it among other generic
/// channels.
#[test]
fn switching_aliases_become_mode_master_functions() {
    let (fixture, _) =
        convert_ofl_to_fixture(&switching_fixture(0), "Switched", 1).expect("mode should convert");
    let parameters = &fixture.elements[0].parameters;
    let generic = Attribute::Custom {
        label: "Generic".to_string(),
    };
    let mode = Attribute::Custom {
        label: "Mode".to_string(),
    };
    assert_eq!(parameters[0].attribute, generic);
    assert_eq!(parameters[1].attribute, mode);

    assert_eq!(parameters[2].attribute, Attribute::Red);
    assert_eq!(
        conditions(&parameters[2]),
        [
            ("ColorAdd_R", Some((mode.clone(), 0, 127))),
            ("Speed", Some((mode.clone(), 128, 255))),
        ]
    );
    assert_eq!(
        conditions(&parameters[3]),
        [("Shutter1Strobe", Some((mode.clone(), 128, 255)))]
    );
    let master = &parameters[2].functions[0]
        .mode_master
        .as_ref()
        .expect("switched functions should be conditional")
        .master;
    assert_eq!(master.element, 0);

    // The trigger's value picks which channel the switched slot drives.
    let elements = fixture
        .elements
        .iter()
        .map(|element| element.parameters.clone());
    let mut evaluator = FixtureEvaluator::new(FixtureModel::new(elements, true));
    let active = |evaluator: &mut FixtureEvaluator, mode: f32| {
        let readings = evaluator.read(&[Some(0.0), Some(mode), Some(100.0), Some(100.0)]);
        (
            readings[2].and_then(|reading| reading.function),
            readings[3].and_then(|reading| reading.function),
        )
    };
    assert_eq!(active(&mut evaluator, 10.0), (Some(0), None));
    assert_eq!(active(&mut evaluator, 200.0), (Some(1), Some(0)));
}

/// Verifies a switching alias whose trigger the mode does not list keeps only the
/// functions of the channel the trigger selects by default, without conditions.
#[test]
fn switching_alias_without_its_trigger_keeps_the_default_channel() {
    let (fixture, _) = convert_ofl_to_fixture(&switching_fixture(0), "No trigger", 1)
        .expect("mode should convert");
    assert_eq!(
        conditions(&fixture.elements[0].parameters[0]),
        [("ColorAdd_R", None)]
    );
}

/// Verifies the channel a trigger selects at rest comes first among a switched slot's
/// functions, so the slot reads as that channel while the trigger has no value.
#[test]
fn resting_trigger_range_comes_first() {
    let (fixture, _) = convert_ofl_to_fixture(&switching_fixture(200), "Switched", 1)
        .expect("mode should convert");
    let switched = &fixture.elements[0].parameters[2];
    assert_eq!(
        switched.attribute,
        Attribute::Custom {
            label: "Speed".to_string()
        }
    );
    let order: Vec<_> = conditions(switched)
        .into_iter()
        .map(|(attribute, _)| attribute)
        .collect();
    assert_eq!(order, ["Speed", "ColorAdd_R"]);
}
