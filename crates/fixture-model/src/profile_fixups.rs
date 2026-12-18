// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Fix-ups that bring an imported profile's functions onto one physical scale per attribute.
//!
//! Profiles author the same attribute on different scales (hue as 0-1 or 0-360, CIE x as 0-1
//! or 0-8000), leave ranges at GDTF's unauthored default of 0 to 1 where the unit makes that
//! meaningless (a color temperature of 1 Kelvin), and describe what a shutter does only in a
//! channel set's name. Built-in and OFL profiles may give a color parameter no function at
//! all. The fix-ups run once on every patched fixture, whatever its source, so the console and
//! the visualizer read physical values as they stand instead of each guessing.
//!
//! Every fix-up is idempotent: a fixed-up element is left unchanged by a second pass. The
//! Developer Guide lists each one in "Profile fix-ups" on the fixtures and output page. Update
//! that table when you add or remove one.

use nightfall_dmx::prelude::Attribute;

use crate::gdtf_attributes::{gdtf_attribute, gdtf_attribute_name};
use crate::parameter::{ParameterFunction, ParameterFunctionSet, ParameterMetadata, PhysicalUnit};

/// Smallest range, in the attribute's unit, taken as authored rather than GDTF's 0-1 default.
const UNAUTHORED_SPAN: f32 = 1.0;
/// Factor from the 0-10000 scale some profiles give CIE chromaticity to 0-1.
const CIE_PROFILE_SCALE: f32 = 10000.0;

/// What a function's physical values mean, from its GDTF attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    /// HSB hue in degrees.
    Hue,
    /// A percentage, 0-100.
    Percent,
    /// An additive or subtractive color component, 0-1.
    ColorComponent,
    /// CIE chromaticity x or y, 0-1.
    Chromaticity,
    /// A color temperature in Kelvin.
    Temperature,
    /// A strobe frequency in hertz.
    Strobe,
    /// The share of light a plain shutter passes, 1 open, 0 closed.
    Shutter,
    /// Iris aperture as a fraction of the open beam.
    Iris,
    /// Pan or tilt angle in degrees.
    Position,
    /// Anything the fix-ups leave as authored.
    Other,
}

impl Family {
    /// Returns true for families whose values the fix-ups rescale into the
    /// GDTF attribute's own unit, so that unit replaces whatever unit the
    /// profile named.
    fn is_canonical(self) -> bool {
        matches!(
            self,
            Family::Hue | Family::Percent | Family::ColorComponent | Family::Chromaticity
        )
    }
}

/// Returns the family of a GDTF attribute name.
fn family(attribute: &str) -> Family {
    let base = attribute.trim_end_matches(|c: char| c.is_ascii_digit());
    match attribute {
        "HSB_Hue" => return Family::Hue,
        "HSB_Saturation" | "HSB_Brightness" | "CIE_Brightness" => return Family::Percent,
        "CIE_X" | "CIE_Y" => return Family::Chromaticity,
        "CTO" | "CTC" | "CTB" => return Family::Temperature,
        "Iris" => return Family::Iris,
        "Pan" | "Tilt" => return Family::Position,
        _ => {}
    }
    if attribute.starts_with("ColorAdd_") || attribute.starts_with("ColorSub_") {
        Family::ColorComponent
    } else if base == "Shutter" && base.len() < attribute.len() {
        Family::Shutter
    } else if let Some(rest) = attribute.strip_prefix("Shutter")
        && rest
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .starts_with("Strobe")
    {
        Family::Strobe
    } else {
        Family::Other
    }
}

/// Returns the larger magnitude of a range's ends.
fn span(from: f32, to: f32) -> f32 {
    from.abs().max(to.abs())
}

/// Maps a function's physical range through `map`, with its sets' explicit ranges.
fn rescale(function: &mut ParameterFunction, map: impl Fn(f32) -> f32) {
    function.physical_from = map(function.physical_from);
    function.physical_to = map(function.physical_to);
    for set in &mut function.sets {
        set.physical_from = set.physical_from.map(&map);
        set.physical_to = set.physical_to.map(&map);
    }
}

/// Returns true when a set states one physical value across its range.
fn is_constant(set: &ParameterFunctionSet) -> bool {
    matches!((set.physical_from, set.physical_to), (Some(from), Some(to)) if from == to)
}

/// Returns the transmission a shutter range named `name` implies: 0 for "closed", else 1.
fn transmission_named(name: &str) -> f32 {
    if name.to_ascii_lowercase().contains("closed") {
        0.0
    } else {
        1.0
    }
}

/// States a plain shutter function's transmission as constant physical values.
///
/// A constant authored on the function is kept (clamped to 0-1), and its sets without a
/// constant of their own inherit it. Otherwise each such set takes the transmission its name
/// implies, or the function's name when the set has none, and the function takes the one its
/// own name implies, for DMX values outside every set.
fn fix_up_shutter(function: &mut ParameterFunction) {
    if function.physical_from == function.physical_to {
        let constant = function.physical_from.clamp(0.0, 1.0);
        function.physical_from = constant;
        function.physical_to = constant;
        return;
    }
    for set in function.sets.iter_mut().filter(|set| !is_constant(set)) {
        let name = if set.name.is_empty() {
            &function.name
        } else {
            &set.name
        };
        let transmission = transmission_named(name);
        set.physical_from = Some(transmission);
        set.physical_to = Some(transmission);
    }
    let transmission = transmission_named(&function.name);
    function.physical_from = transmission;
    function.physical_to = transmission;
}

/// States an iris function's physical values as its aperture, 1 for the open beam.
///
/// A range authored beyond 0-1 is scaled into it by its larger end. A range that falls with
/// DMX already states the aperture; one that rises, including GDTF's 0-1 default, states how
/// far the iris has closed and is turned into the aperture. A constant states the aperture.
fn fix_up_iris(function: &mut ParameterFunction) {
    let scale = span(function.physical_from, function.physical_to);
    if scale > UNAUTHORED_SPAN {
        rescale(function, |value| value / scale);
    }
    if function.physical_to > function.physical_from {
        rescale(function, |value| 1.0 - value);
    }
}

/// Fills a range left at GDTF's 0-1 default with the attribute's default physical range,
/// keeping the authored direction: an authored amount `a` becomes the default range at `a`.
fn fill_default_range(function: &mut ParameterFunction, (from, to): (f32, f32)) {
    rescale(function, |amount| from + (to - from) * amount);
}

/// Returns the `ColorAdd_*` attribute whose color an additive function emits.
///
/// `ColorAdd_*` functions emit their own attribute's color. GDTF's indirect `ColorRGB_*`
/// functions ask the fixture to mix a primary for them, so they emit that primary.
fn additive_attribute(attribute: &str) -> Option<&str> {
    if attribute.starts_with("ColorAdd_") {
        return Some(attribute);
    }
    Some(match attribute.strip_prefix("ColorRGB_")? {
        "Red" => "ColorAdd_R",
        "Green" => "ColorAdd_G",
        "Blue" => "ColorAdd_B",
        "Cyan" => "ColorAdd_C",
        "Magenta" => "ColorAdd_M",
        "Yellow" => "ColorAdd_Y",
        _ => return None,
    })
}

/// Brings one function onto its attribute's canonical physical scale.
fn fix_up_function(function: &mut ParameterFunction) {
    let definition = gdtf_attribute(&function.attribute);
    let family = family(&function.attribute);
    if let Some(definition) = definition
        && (function.physical_unit == PhysicalUnit::None || family.is_canonical())
    {
        function.physical_unit = definition.unit;
    }
    if function.emitter_color.is_none() {
        function.emitter_color = additive_attribute(&function.attribute)
            .and_then(gdtf_attribute)
            .and_then(|definition| definition.color);
    }
    let range = span(function.physical_from, function.physical_to);
    let varies = function.physical_from != function.physical_to;
    match family {
        Family::Hue if varies && range <= UNAUTHORED_SPAN => {
            rescale(function, |value| value * 360.0)
        }
        Family::Percent if varies && range <= UNAUTHORED_SPAN => {
            rescale(function, |value| value * 100.0);
        }
        Family::ColorComponent if range > UNAUTHORED_SPAN => {
            let scale = if range <= 100.0 { 100.0 } else { range };
            rescale(function, |value| value / scale);
        }
        Family::Chromaticity if range > UNAUTHORED_SPAN => {
            rescale(function, |value| value / CIE_PROFILE_SCALE);
        }
        Family::Temperature | Family::Strobe | Family::Position
            if varies && range <= UNAUTHORED_SPAN =>
        {
            if let Some(definition) = definition {
                fill_default_range(function, definition.physical);
            }
        }
        Family::Shutter => fix_up_shutter(function),
        Family::Iris => fix_up_iris(function),
        _ => {}
    }
}

/// Returns a function spanning a parameter's whole DMX range for the GDTF attribute `attribute`.
fn full_range_function(parameter: &ParameterMetadata, attribute: &str) -> ParameterFunction {
    ParameterFunction {
        name: attribute.to_string(),
        attribute: attribute.to_string(),
        dmx_from: 0,
        dmx_to: parameter.resolution.dmx_max(),
        physical_from: 0.0,
        physical_to: 1.0,
        ..Default::default()
    }
}

/// Returns true for Nightfall attributes that mix color.
fn is_color(attribute: &Attribute) -> bool {
    matches!(
        attribute,
        Attribute::Red
            | Attribute::Green
            | Attribute::Blue
            | Attribute::Amber
            | Attribute::White
            | Attribute::WarmWhite
            | Attribute::CoolWhite
            | Attribute::UV
            | Attribute::Cyan
            | Attribute::Magenta
            | Attribute::Yellow
    )
}

/// Fixes up the parameters of one element.
///
/// - A color parameter without functions gets one over its whole DMX range, so it has a GDTF
///   attribute, unit and emitter color like an imported GDTF channel.
/// - A function named after its parameter's Nightfall attribute (`Red`) takes the GDTF name
///   (`ColorAdd_R`). Cyan, magenta and yellow are additive on an element that also has red,
///   green or blue, and subtractive filters otherwise.
/// - A function without a unit takes its attribute's GDTF unit, and an additive color
///   function without a linked emitter takes the color GDTF assigns its attribute.
/// - Physical ranges move to one scale per attribute: hue in degrees; HSB and CIE brightness
///   and saturation in percent; color components 0-1; CIE chromaticity 0-1; color
///   temperature in Kelvin; strobes in hertz; pan and tilt in degrees; a plain shutter's
///   transmission, 1 open and 0 closed; iris aperture, 1 open. Ranges left at GDTF's 0-1
///   default take the attribute's default range where 0-1 cannot be meant.
pub fn fix_up_element(parameters: &mut [ParameterMetadata]) {
    let additive = parameters.iter().any(|parameter| {
        matches!(
            parameter.attribute,
            Attribute::Red | Attribute::Green | Attribute::Blue
        )
    });
    for parameter in parameters.iter_mut() {
        let gdtf_name = gdtf_attribute_name(&parameter.attribute, additive);
        if parameter.functions.is_empty()
            && is_color(&parameter.attribute)
            && let Some(name) = gdtf_name
        {
            let function = full_range_function(parameter, name);
            parameter.functions.push(function);
        }
        let key = parameter.attribute.key();
        for function in &mut parameter.functions {
            if let Some(name) = gdtf_name
                && function.attribute == key
            {
                if function.name == key {
                    function.name = name.to_string();
                }
                function.attribute = name.to_string();
            }
            fix_up_function(function);
        }
    }
}

#[cfg(test)]
mod tests;
