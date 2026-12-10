// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Virtual dimmers for built-in profiles of fixtures without a dimmer channel.
//!
//! A virtual dimmer is modeled the way GDTF models one: an `Intensity` parameter with no DMX
//! slot, and a `Multiply` relation from each color function on its element to it. The console
//! applies those relations, so the colors that reach the wire are already dimmed. The dimmer's
//! function carries a DMX profile approximating a power curve, which makes dimming look
//! perceptually even on LEDs, and it starts at full so setting a color alone lights the fixture.

use nightfall_dmx::DmxValueResolution;
use nightfall_dmx::prelude::{Attribute, ParameterValue};
use nightfall_fixture_model::prelude::*;

use crate::prelude::*;

/// Exponent of the power curve a virtual dimmer follows.
///
/// 2.2 is the sRGB standard, but until output is dithered to smooth out low-brightness steps,
/// a lower exponent keeps the bottom of the fader usable.
pub const VIRTUAL_DIMMER_GAMMA: f32 = 1.6;

/// Number of cubic segments approximating the power curve; enough to stay within one DMX step
/// of the exact curve at 8 bits.
const CURVE_SEGMENTS: usize = 8;

/// Color attributes a virtual dimmer dims on its element.
pub const VIRTUAL_DIMMER_TARGETS: &[Attribute] = &[
    Attribute::Red,
    Attribute::Green,
    Attribute::Blue,
    Attribute::Amber,
    Attribute::White,
    Attribute::WarmWhite,
    Attribute::CoolWhite,
    Attribute::Cyan,
    Attribute::Magenta,
    Attribute::Yellow,
    Attribute::UV,
];

/// Returns the virtual dimmer parameter of a built-in profile.
///
/// The parameter has no DMX slot, starts and highlights at full, takes part in intensity
/// masters, and has one function spanning its range whose DMX profile follows
/// [`VIRTUAL_DIMMER_GAMMA`]. Link it to its element's colors with [`link_virtual_dimmers`].
pub fn virtual_dimmer_parameter() -> ParameterMetadata {
    let resolution = DmxValueResolution::Coarse;
    let full = resolution.dmx_max();
    ParameterMetadata {
        dmx_slots: DmxSlots::Virtual,
        functions: vec![virtual_dimmer_function(full)],
        default_dmx: Some(full),
        highlight_dmx: Some(full),
        attribute: Attribute::Intensity,
        native_unit: Attribute::Intensity.native_unit(),
        value_polarity: Attribute::Intensity.value_polarity(),
        is_inverted: false,
        is_snap: false,
        max: full as f32,
        offset: ParameterValue::Absolute { value: 0.0 },
        merge_type: MergeStrategy::HTP,
        min: 0.0,
        resolution,
        scaled_by_intensity_masters: true,
    }
}

/// Returns the function of a virtual dimmer spanning DMX 0 to `dmx_max`, with the power curve
/// as its DMX profile.
pub fn virtual_dimmer_function(dmx_max: u32) -> ParameterFunction {
    ParameterFunction {
        name: "Dimmer".to_string(),
        attribute: "Dimmer".to_string(),
        dmx_from: 0,
        dmx_to: dmx_max,
        physical_from: 0.0,
        physical_to: 1.0,
        profile: power_curve(VIRTUAL_DIMMER_GAMMA, CURVE_SEGMENTS),
        ..Default::default()
    }
}

/// Returns a function spanning the whole DMX range of a color parameter with `attribute` at
/// `resolution`, so the parameter has a place to hold the relation to its virtual dimmer.
pub fn full_range_color_function(
    attribute: &Attribute,
    resolution: DmxValueResolution,
) -> ParameterFunction {
    ParameterFunction {
        name: attribute.key(),
        attribute: attribute.key(),
        dmx_from: 0,
        dmx_to: resolution.dmx_max(),
        physical_from: 0.0,
        physical_to: 1.0,
        ..Default::default()
    }
}

/// Returns the relation by which a color follows the virtual dimmer of element `element`.
pub fn virtual_dimmer_relation(element: u32) -> FunctionRelation {
    FunctionRelation {
        master: ElementParameterRef {
            element,
            attribute: Attribute::Intensity,
        },
        kind: RelationKind::Multiply,
    }
}

/// Links each virtual dimmer of `fixture` to the color parameters on its own element.
///
/// Every element with a virtual `Intensity` parameter gets a `Multiply` relation from each
/// function of each of its [`VIRTUAL_DIMMER_TARGETS`] parameters, pointing at that element's
/// index. A color without functions first gets one spanning its range. Relations already
/// present are kept, so linking twice changes nothing.
pub fn link_virtual_dimmers(fixture: &mut Fixture) {
    for (index, element) in fixture.elements.iter_mut().enumerate() {
        let has_virtual_dimmer = element
            .parameters
            .iter()
            .any(|parameter| parameter.attribute == Attribute::Intensity && parameter.is_virtual());
        if !has_virtual_dimmer {
            continue;
        }
        let relation = virtual_dimmer_relation(index as u32);
        for parameter in element
            .parameters
            .iter_mut()
            .filter(|parameter| VIRTUAL_DIMMER_TARGETS.contains(&parameter.attribute))
        {
            if parameter.functions.is_empty() {
                let function =
                    full_range_color_function(&parameter.attribute, parameter.resolution);
                parameter.functions.push(function);
            }
            for function in &mut parameter.functions {
                if !function.relations.contains(&relation) {
                    function.relations.push(relation.clone());
                }
            }
        }
    }
}

/// Returns a piecewise cubic DMX profile approximating `physical = dmx^gamma` over 0-100%.
///
/// Each of the `segments` equal spans is a cubic Hermite segment matching the curve's value and
/// slope at both ends, so the profile is continuous and smooth.
fn power_curve(gamma: f32, segments: usize) -> Vec<ProfilePoint> {
    let gamma = gamma as f64;
    let value = |percent: f64| 100.0 * (percent / 100.0).powf(gamma);
    let slope = |percent: f64| gamma * (percent / 100.0).powf(gamma - 1.0);
    let width = 100.0 / segments as f64;
    (0..segments)
        .map(|segment| {
            let start = segment as f64 * width;
            let end = start + width;
            let (p0, p1) = (value(start), value(end));
            let (m0, m1) = (slope(start), slope(end));
            let secant = (p1 - p0) / width;
            ProfilePoint {
                dmx_percent: start as f32,
                cfc0: p0 as f32,
                cfc1: m0 as f32,
                cfc2: ((3.0 * secant - 2.0 * m0 - m1) / width) as f32,
                cfc3: ((m0 + m1 - 2.0 * secant) / (width * width)) as f32,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies the cubic profile stays within one 8-bit DMX step of the exact power curve at
    /// every master and color level, so built-in fixtures output what the power law gives.
    #[test]
    fn power_curve_tracks_the_exact_curve_within_one_dmx_step() {
        let profile = power_curve(VIRTUAL_DIMMER_GAMMA, CURVE_SEGMENTS);
        for master in 0..=255u32 {
            let level = master as f32 / 255.0;
            let exact = level.powf(VIRTUAL_DIMMER_GAMMA);
            let fitted = evaluate_profile(&profile, level * 100.0) / 100.0;
            for color in [64.0f32, 128.0, 255.0] {
                let exact_dmx = (color * exact).round();
                let fitted_dmx = (color * fitted).round();
                assert!(
                    (exact_dmx - fitted_dmx).abs() <= 1.0,
                    "master {master}, color {color}: exact {exact_dmx}, fitted {fitted_dmx}"
                );
            }
        }
    }

    /// Verifies linking adds one Multiply relation per color function, pointing at the color's
    /// own element, gives function-less colors a full-range function, and is idempotent.
    #[test]
    fn linking_relates_each_color_to_its_own_element() {
        let color = |attribute: Attribute| ParameterMetadata {
            attribute,
            ..Default::default()
        };
        let element = |label: &str| FixtureElement {
            label: label.to_string(),
            parameters: vec![
                virtual_dimmer_parameter(),
                color(Attribute::Red),
                color(Attribute::Pan),
            ],
        };
        let mut fixture = Fixture {
            elements: vec![element("1"), element("2")],
            ..Default::default()
        };
        link_virtual_dimmers(&mut fixture);
        link_virtual_dimmers(&mut fixture);
        for (index, element) in fixture.elements.iter().enumerate() {
            let red = &element.parameters[1];
            assert_eq!(red.functions.len(), 1);
            assert_eq!(
                red.functions[0].relations,
                vec![virtual_dimmer_relation(index as u32)]
            );
            assert!(element.parameters[2].functions.is_empty());
        }
    }
}
