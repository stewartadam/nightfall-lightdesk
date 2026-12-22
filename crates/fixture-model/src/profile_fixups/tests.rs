// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use nightfall_dmx::prelude::Attribute;

use super::{fix_up_element, fix_up_saved_element, unauthored_physical_range};
use crate::parameter::{ParameterFunction, ParameterFunctionSet, ParameterMetadata, PhysicalUnit};

/// Returns a function over DMX 0-255 for `attribute` with the given physical range.
fn function(attribute: &str, physical_from: f32, physical_to: f32) -> ParameterFunction {
    ParameterFunction {
        name: attribute.to_string(),
        attribute: attribute.to_string(),
        dmx_from: 0,
        dmx_to: 255,
        physical_from,
        physical_to,
        ..Default::default()
    }
}

/// Returns a set over `dmx_from..=dmx_to` named `name`, with an optional physical range.
fn set(
    name: &str,
    dmx_from: u32,
    dmx_to: u32,
    physical: Option<(f32, f32)>,
) -> ParameterFunctionSet {
    ParameterFunctionSet {
        name: name.to_string(),
        dmx_from,
        dmx_to,
        physical_from: physical.map(|(from, _)| from),
        physical_to: physical.map(|(_, to)| to),
        ..Default::default()
    }
}

/// Returns a parameter for `attribute` holding `functions`.
fn parameter(attribute: Attribute, functions: Vec<ParameterFunction>) -> ParameterMetadata {
    ParameterMetadata {
        attribute,
        functions,
        ..Default::default()
    }
}

/// Fixes up a one-parameter element and returns its first function after a second pass, which
/// must change nothing.
fn fixed(parameter: ParameterMetadata) -> ParameterFunction {
    fixed_by(fix_up_element, parameter)
}

/// Fixes up a one-parameter element as the showfile migration does for saved shows, and
/// returns its first function after a second pass, which must change nothing.
fn saved(parameter: ParameterMetadata) -> ParameterFunction {
    fixed_by(fix_up_saved_element, parameter)
}

/// Runs `fix_up` twice on a one-parameter element, checks the second pass changes nothing,
/// and returns its first function.
fn fixed_by(
    fix_up: fn(&mut [ParameterMetadata]),
    parameter: ParameterMetadata,
) -> ParameterFunction {
    let mut parameters = vec![parameter];
    fix_up(&mut parameters);
    let once = parameters.clone();
    fix_up(&mut parameters);
    assert_eq!(parameters, once, "a second pass changes nothing");
    parameters[0].functions[0].clone()
}

/// Verifies patching keeps small authored ranges as written: a 0-1 pan, hue, color
/// temperature or iris is never taken for an unauthored default.
#[test]
fn patching_keeps_small_authored_ranges() {
    let custom = |label: &str| Attribute::Custom {
        label: label.to_string(),
    };
    let pan = fixed(parameter(Attribute::Pan, vec![function("Pan", -1.0, 1.0)]));
    assert_eq!(range(&pan), (-1.0, 1.0));
    let hue = fixed(parameter(
        custom("Hue"),
        vec![function("HSB_Hue", 0.0, 1.0)],
    ));
    assert_eq!(range(&hue), (0.0, 1.0));
    let cto = fixed(parameter(custom("CTO"), vec![function("CTO", 0.0, 1.0)]));
    assert_eq!(range(&cto), (0.0, 1.0));
    let iris = fixed(parameter(custom("Iris"), vec![function("Iris", 0.0, 1.0)]));
    assert_eq!(range(&iris), (0.0, 1.0));
}

/// Verifies the range importers give an unauthored function: the attribute's usual range,
/// numbered instances included, else GDTF's 0 to 1. Zoom keeps 0 to 1 so the visualizer
/// sweeps the fixture's own beam and field angles instead of a generic 10 to 40 degrees.
#[test]
fn unauthored_ranges_come_from_the_attribute_table() {
    assert_eq!(unauthored_physical_range("Zoom"), (0.0, 1.0));
    assert_eq!(unauthored_physical_range("Pan"), (-270.0, 270.0));
    assert_eq!(unauthored_physical_range("CTO"), (6500.0, 3200.0));
    assert_eq!(unauthored_physical_range("Shutter2Strobe"), (1.0, 20.0));
    assert_eq!(unauthored_physical_range("Iris"), (1.0, 0.0));
    assert_eq!(unauthored_physical_range("HSB_Hue"), (0.0, 360.0));
    assert_eq!(unauthored_physical_range("Shutter1"), (0.0, 1.0));
    assert_eq!(unauthored_physical_range("Gobo1"), (0.0, 1.0));
    assert_eq!(unauthored_physical_range("Unknown"), (0.0, 1.0));
}

/// Returns a function's physical range.
fn range(function: &ParameterFunction) -> (f32, f32) {
    (function.physical_from, function.physical_to)
}

/// Verifies hue and percentages authored as 0-1 move to degrees and percent, and authored
/// scales stay.
#[test]
fn saved_hue_and_percentages_move_to_canonical_scales() {
    let custom = |label: &str| Attribute::Custom {
        label: label.to_string(),
    };
    let hue = saved(parameter(
        custom("Hue"),
        vec![function("HSB_Hue", 0.0, 1.0)],
    ));
    assert_eq!(range(&hue), (0.0, 360.0));
    assert_eq!(hue.physical_unit, PhysicalUnit::Angle);
    let saturation = saved(parameter(
        custom("Saturation"),
        vec![function("HSB_Saturation", 0.0, 1.0)],
    ));
    assert_eq!(range(&saturation), (0.0, 100.0));
    let authored = saved(parameter(
        custom("Hue"),
        vec![function("HSB_Hue", 0.0, 360.0)],
    ));
    assert_eq!(range(&authored), (0.0, 360.0));
}

/// Verifies color components authored in percent or 0-255 move to 0-1, and CIE chromaticity
/// authored on a 0-10000 scale moves to 0-1.
#[test]
fn color_components_and_chromaticity_move_to_fractions() {
    let cyan = fixed(parameter(
        Attribute::Cyan,
        vec![function("ColorSub_C", 0.0, 100.0)],
    ));
    assert_eq!(range(&cyan), (0.0, 1.0));
    let mut percent = function("ColorSub_C", 0.0, 100.0);
    percent.physical_unit = PhysicalUnit::Percent;
    let percent = fixed(parameter(Attribute::Cyan, vec![percent]));
    assert_eq!(range(&percent), (0.0, 1.0));
    assert_eq!(percent.physical_unit, PhysicalUnit::ColorComponent);
    let bytes = fixed(parameter(
        Attribute::Cyan,
        vec![function("ColorSub_C", 0.0, 255.0)],
    ));
    assert_eq!(range(&bytes), (0.0, 1.0));
    let x = fixed(parameter(
        Attribute::Custom {
            label: "CIE X".to_string(),
        },
        vec![function("CIE_X", 0.0, 8000.0)],
    ));
    assert_eq!(range(&x), (0.0, 0.8));
}

/// Verifies unauthored color temperature, strobe and position ranges take the attribute's
/// default range in the authored direction, and authored ranges stay.
#[test]
fn saved_unauthored_ranges_take_attribute_defaults() {
    let custom = |label: &str| Attribute::Custom {
        label: label.to_string(),
    };
    let cto = saved(parameter(custom("CTO"), vec![function("CTO", 0.0, 1.0)]));
    assert_eq!(range(&cto), (6500.0, 3200.0));
    let reversed = saved(parameter(custom("CTO"), vec![function("CTO", 1.0, 0.0)]));
    assert_eq!(range(&reversed), (3200.0, 6500.0));
    let kelvin = saved(parameter(
        custom("CTO"),
        vec![function("CTO", 5600.0, 3200.0)],
    ));
    assert_eq!(range(&kelvin), (5600.0, 3200.0));
    let strobe = saved(parameter(
        Attribute::StrobeShutter,
        vec![function("Shutter2Strobe", 0.0, 1.0)],
    ));
    assert_eq!(range(&strobe), (1.0, 20.0));
    assert_eq!(strobe.physical_unit, PhysicalUnit::Frequency);
    let random = saved(parameter(
        Attribute::StrobeShutter,
        vec![function("Shutter1StrobeRandomPulseOpen", 0.0, 1.0)],
    ));
    assert_eq!(range(&random), (1.0, 20.0));
    let pan = saved(parameter(Attribute::Pan, vec![function("Pan", 0.0, 1.0)]));
    assert_eq!(range(&pan), (-270.0, 270.0));
    let tilt = saved(parameter(
        Attribute::Tilt,
        vec![function("Tilt", -120.0, 120.0)],
    ));
    assert_eq!(range(&tilt), (-120.0, 120.0));
}

/// Verifies a plain shutter states transmission: sets named closed pass nothing, other sets
/// pass everything, an authored constant wins, and a function's own name covers DMX outside
/// its sets.
#[test]
fn shutter_sets_state_transmission() {
    let mut open_closed = function("Shutter1", 0.0, 1.0);
    open_closed.name = "Open/Closed".to_string();
    open_closed.sets = vec![
        set("Closed", 0, 31, None),
        set("Open", 32, 63, None),
        set("", 64, 127, None),
        set("Half", 128, 255, Some((0.5, 0.5))),
    ];
    let shutter = fixed(parameter(Attribute::StrobeShutter, vec![open_closed]));
    let transmissions: Vec<_> = shutter
        .sets
        .iter()
        .map(|set| (set.physical_from, set.physical_to))
        .collect();
    assert_eq!(
        transmissions,
        [
            (Some(0.0), Some(0.0)),
            (Some(1.0), Some(1.0)),
            (Some(0.0), Some(0.0)),
            (Some(0.5), Some(0.5)),
        ],
        "an unnamed set takes the function's name"
    );
    assert_eq!(range(&shutter), (0.0, 0.0));

    let mut closed = function("Shutter1", 0.0, 0.0);
    closed.name = "Blackout".to_string();
    assert_eq!(
        range(&fixed(parameter(Attribute::StrobeShutter, vec![closed]))),
        (0.0, 0.0)
    );
    let open = fixed(parameter(
        Attribute::StrobeShutter,
        vec![function("Shutter1", 0.0, 1.0)],
    ));
    assert_eq!(range(&open), (1.0, 1.0));
}

/// Verifies an iris states its aperture: rising ranges are read as closing amounts, falling
/// ranges are kept, and ranges beyond 0-1 are scaled into it.
#[test]
fn saved_iris_ranges_state_aperture() {
    let custom = Attribute::Custom {
        label: "Iris".to_string(),
    };
    let rising = saved(parameter(custom.clone(), vec![function("Iris", 0.0, 1.0)]));
    assert_eq!(range(&rising), (1.0, 0.0));
    let falling = saved(parameter(custom.clone(), vec![function("Iris", 1.0, 0.16)]));
    assert_eq!(range(&falling), (1.0, 0.16));
    let percent = saved(parameter(custom, vec![function("Iris", 100.0, 20.0)]));
    assert_eq!(range(&percent), (1.0, 0.2));
}

/// Verifies patching scales an authored percent iris into the 0-1 aperture, in its authored
/// direction, and leaves an authored 0-1 range as written.
#[test]
fn patching_scales_percent_irises_into_the_aperture() {
    let custom = Attribute::Custom {
        label: "Iris".to_string(),
    };
    let percent = fixed(parameter(
        custom.clone(),
        vec![function("Iris", 100.0, 0.0)],
    ));
    assert_eq!(range(&percent), (1.0, 0.0));
    let unit = fixed(parameter(custom, vec![function("Iris", 0.0, 1.0)]));
    assert_eq!(range(&unit), (0.0, 1.0));
}

/// Verifies color parameters without functions get one over their whole range with the GDTF
/// attribute and color, and cyan is subtractive unless the element mixes red, green or blue.
#[test]
fn bare_colors_get_gdtf_functions() {
    let mut cmy = vec![
        parameter(Attribute::Cyan, Vec::new()),
        parameter(Attribute::Intensity, Vec::new()),
    ];
    fix_up_element(&mut cmy);
    let cyan = &cmy[0].functions[0];
    assert_eq!(cyan.attribute, "ColorSub_C");
    assert_eq!((cyan.dmx_from, cyan.dmx_to), (0, 255));
    assert_eq!(cyan.emitter_color, None);
    assert!(cmy[1].functions.is_empty(), "only colors are completed");

    let mut rgbc = vec![
        parameter(Attribute::Red, Vec::new()),
        parameter(Attribute::Cyan, Vec::new()),
    ];
    fix_up_element(&mut rgbc);
    let red = &rgbc[0].functions[0];
    assert_eq!(red.attribute, "ColorAdd_R");
    assert_eq!(red.physical_unit, PhysicalUnit::ColorComponent);
    assert_eq!(
        red.emitter_color.map(|color| (color.x, color.y)),
        Some((0.64, 0.33))
    );
    assert_eq!(rgbc[1].functions[0].attribute, "ColorAdd_C");
}

/// Verifies functions named after their Nightfall attribute take the GDTF name, and a linked
/// emitter's measured color is kept over the attribute's color.
#[test]
fn nightfall_names_and_emitter_colors() {
    let amber = fixed(parameter(
        Attribute::Amber,
        vec![function("Amber", 0.0, 1.0)],
    ));
    assert_eq!(
        (amber.name.as_str(), amber.attribute.as_str()),
        ("ColorAdd_RY", "ColorAdd_RY")
    );
    assert!(amber.emitter_color.is_some());

    let mut measured = function("ColorAdd_R", 0.0, 1.0);
    measured.emitter_color = Some(crate::parameter::CieColor {
        x: 0.7,
        y: 0.29,
        luminance: 18.0,
    });
    let red = fixed(parameter(Attribute::Red, vec![measured]));
    assert_eq!(red.emitter_color.map(|color| color.x), Some(0.7));

    let indirect = fixed(parameter(
        Attribute::Green,
        vec![function("ColorRGB_Green", 0.0, 1.0)],
    ));
    assert_eq!(
        indirect.emitter_color.map(|color| (color.x, color.y)),
        Some((0.3, 0.6)),
        "indirect RGB emits its primary"
    );
    let subtractive = fixed(parameter(
        Attribute::Cyan,
        vec![function("ColorSub_C", 0.0, 1.0)],
    ));
    assert_eq!(subtractive.emitter_color, None);
}
