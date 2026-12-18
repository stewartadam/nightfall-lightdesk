// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! GDTF attribute definitions from the specification's attribute list.
//!
//! The table gives each attribute Nightfall reads its feature, physical unit, the
//! physical range a function covers when its profile states none, and, for color
//! mixing attributes, the CIE color GDTF assigns it. Colors and units follow the
//! attribute listing of DIN SPEC 15800 (GDTF 1.2). Default ranges for attributes
//! whose unit GDTF leaves out, or whose range it leaves to the profile, are
//! Nightfall's own and are documented with the profile fix-ups.

use nightfall_dmx::prelude::Attribute;

use crate::parameter::{CieColor, PhysicalUnit};

/// Definition of one GDTF attribute.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GdtfAttribute {
    /// Attribute name, e.g. `ColorAdd_R`.
    pub name: &'static str,
    /// Short name shown on consoles.
    pub pretty: &'static str,
    /// Feature group the attribute belongs to.
    pub group: &'static str,
    /// Feature within the group.
    pub feature: &'static str,
    /// Physical unit values of the attribute are measured in.
    pub unit: PhysicalUnit,
    /// Physical range, at the lowest and highest DMX value, that a function covers when its
    /// profile leaves the range at GDTF's unauthored default of 0 to 1.
    pub physical: (f32, f32),
    /// Color GDTF assigns a color mixing attribute.
    pub color: Option<CieColor>,
}

/// Builds a definition without a color.
const fn entry(
    name: &'static str,
    pretty: &'static str,
    (group, feature): (&'static str, &'static str),
    unit: PhysicalUnit,
    physical: (f32, f32),
) -> GdtfAttribute {
    GdtfAttribute {
        name,
        pretty,
        group,
        feature,
        unit,
        physical,
        color: None,
    }
}

/// Builds a color mixing definition with the CIE x, y and Y GDTF assigns it.
const fn mix(
    name: &'static str,
    pretty: &'static str,
    [x, y, luminance]: [f32; 3],
) -> GdtfAttribute {
    GdtfAttribute {
        name,
        pretty,
        group: "Color",
        feature: "RGB",
        unit: PhysicalUnit::ColorComponent,
        physical: (0.0, 1.0),
        color: Some(CieColor { x, y, luminance }),
    }
}

/// Feature group and feature of dimmer attributes.
const DIMMER: (&str, &str) = ("Dimmer", "Dimmer");
/// Feature group and feature of pan and tilt.
const POSITION: (&str, &str) = ("Position", "PanTilt");
/// Feature group and feature of wheel colors and color temperature.
const COLOR: (&str, &str) = ("Color", "Color");
/// Feature group and feature of HSB color.
const HSB: (&str, &str) = ("Color", "HSB");
/// Feature group and feature of CIE color.
const CIE: (&str, &str) = ("Color", "CIE");
/// Feature group and feature of gobos.
const GOBO: (&str, &str) = ("Gobo", "Gobo");
/// Feature group and feature of shutters, iris, prisms and frost.
const BEAM: (&str, &str) = ("Beam", "Beam");
/// Feature group and feature of zoom and focus.
const FOCUS: (&str, &str) = ("Focus", "Focus");
/// Feature group and feature of control channels.
const CONTROL: (&str, &str) = ("Control", "Control");

/// GDTF attributes Nightfall reads or offers in the fixture editor.
///
/// Numbered attributes such as `Shutter(n)` are listed once, as their first instance;
/// [`gdtf_attribute`] finds the other instances through it.
pub const GDTF_ATTRIBUTES: &[GdtfAttribute] = &[
    entry("Dimmer", "Dim", DIMMER, PhysicalUnit::None, (0.0, 1.0)),
    entry("Pan", "P", POSITION, PhysicalUnit::Angle, (-270.0, 270.0)),
    entry("Tilt", "T", POSITION, PhysicalUnit::Angle, (-135.0, 135.0)),
    mix("ColorAdd_R", "R", [0.64, 0.33, 21.3]),
    mix("ColorAdd_G", "G", [0.3, 0.6, 71.5]),
    mix("ColorAdd_B", "B", [0.15, 0.06, 7.2]),
    mix("ColorAdd_C", "C", [0.225, 0.329, 78.7]),
    mix("ColorAdd_M", "M", [0.321, 0.154, 28.5]),
    mix("ColorAdd_Y", "Y", [0.419, 0.505, 92.8]),
    mix("ColorAdd_RY", "Amber", [0.477, 0.46, 57.0]),
    mix("ColorAdd_GY", "Lime", [0.372, 0.543, 82.1]),
    mix("ColorAdd_GC", "Blue-Green", [0.25, 0.419, 75.1]),
    mix("ColorAdd_BC", "Light-Blue", [0.2, 0.239, 43.0]),
    mix("ColorAdd_BM", "Purple", [0.254, 0.117, 17.9]),
    mix("ColorAdd_RM", "Pink", [0.403, 0.2, 24.9]),
    mix("ColorAdd_W", "White", [0.313, 0.329, 100.0]),
    mix("ColorAdd_WW", "WW", [0.319, 0.34, 99.3]),
    mix("ColorAdd_CW", "CW", [0.306, 0.329, 97.9]),
    mix("ColorAdd_UV", "UV", [0.176, 0.005, 0.6]),
    mix("ColorSub_R", "R", [0.64, 0.33, 21.3]),
    mix("ColorSub_G", "G", [0.3, 0.6, 71.5]),
    mix("ColorSub_B", "B", [0.15, 0.06, 7.2]),
    mix("ColorSub_C", "C", [0.225, 0.329, 78.7]),
    mix("ColorSub_M", "M", [0.321, 0.154, 28.5]),
    mix("ColorSub_Y", "Y", [0.419, 0.505, 92.8]),
    entry("Color1", "C1", COLOR, PhysicalUnit::None, (0.0, 0.0)),
    entry(
        "CTO",
        "CTO",
        COLOR,
        PhysicalUnit::Temperature,
        (6500.0, 3200.0),
    ),
    entry(
        "CTC",
        "CTC",
        COLOR,
        PhysicalUnit::Temperature,
        (10000.0, 2000.0),
    ),
    entry(
        "CTB",
        "CTB",
        COLOR,
        PhysicalUnit::Temperature,
        (6500.0, 10000.0),
    ),
    entry("HSB_Hue", "H", HSB, PhysicalUnit::Angle, (0.0, 360.0)),
    entry(
        "HSB_Saturation",
        "S",
        HSB,
        PhysicalUnit::Percent,
        (0.0, 100.0),
    ),
    entry(
        "HSB_Brightness",
        "B",
        HSB,
        PhysicalUnit::Percent,
        (0.0, 100.0),
    ),
    entry("CIE_X", "X", CIE, PhysicalUnit::None, (0.0, 1.0)),
    entry("CIE_Y", "Y", CIE, PhysicalUnit::None, (0.0, 1.0)),
    entry(
        "CIE_Brightness",
        "B",
        CIE,
        PhysicalUnit::Percent,
        (0.0, 100.0),
    ),
    entry("Gobo1", "G1", GOBO, PhysicalUnit::None, (0.0, 0.0)),
    entry("Shutter1", "Sh1", BEAM, PhysicalUnit::None, (1.0, 1.0)),
    entry(
        "Shutter1Strobe",
        "Strobe1",
        BEAM,
        PhysicalUnit::Frequency,
        (1.0, 20.0),
    ),
    entry(
        "Shutter1StrobePulse",
        "Pulse1",
        BEAM,
        PhysicalUnit::Frequency,
        (1.0, 20.0),
    ),
    entry(
        "Shutter1StrobePulseOpen",
        "Pulse Open1",
        BEAM,
        PhysicalUnit::Frequency,
        (1.0, 20.0),
    ),
    entry(
        "Shutter1StrobePulseClose",
        "Pulse Close1",
        BEAM,
        PhysicalUnit::Frequency,
        (1.0, 20.0),
    ),
    entry(
        "Shutter1StrobeRandom",
        "Random1",
        BEAM,
        PhysicalUnit::Frequency,
        (1.0, 20.0),
    ),
    entry(
        "Shutter1StrobeRandomPulse",
        "Random Pulse1",
        BEAM,
        PhysicalUnit::Frequency,
        (1.0, 20.0),
    ),
    entry(
        "Shutter1StrobeRandomPulseOpen",
        "Random Pulse Open1",
        BEAM,
        PhysicalUnit::Frequency,
        (1.0, 20.0),
    ),
    entry(
        "Shutter1StrobeRandomPulseClose",
        "Random Pulse Close1",
        BEAM,
        PhysicalUnit::Frequency,
        (1.0, 20.0),
    ),
    entry(
        "Shutter1StrobeEffect",
        "Effect1",
        BEAM,
        PhysicalUnit::Frequency,
        (1.0, 20.0),
    ),
    entry("Iris", "Iris", BEAM, PhysicalUnit::None, (1.0, 0.0)),
    entry("Prism1", "Prism1", BEAM, PhysicalUnit::None, (0.0, 1.0)),
    entry("Frost1", "Frost1", BEAM, PhysicalUnit::None, (0.0, 1.0)),
    entry("Zoom", "Zoom", FOCUS, PhysicalUnit::Angle, (10.0, 40.0)),
    entry("Focus1", "Focus1", FOCUS, PhysicalUnit::None, (0.0, 1.0)),
    entry("Control1", "Ctrl1", CONTROL, PhysicalUnit::None, (0.0, 1.0)),
];

/// Returns the definition of a GDTF attribute.
///
/// An instance of a numbered attribute (`Shutter2Strobe`, `Frost3`) resolves to the listed
/// first instance (`Shutter1Strobe`, `Frost1`); the returned definition keeps that name.
pub fn gdtf_attribute(name: &str) -> Option<&'static GdtfAttribute> {
    let find = |name: &str| {
        GDTF_ATTRIBUTES
            .iter()
            .find(|attribute| attribute.name == name)
    };
    find(name).or_else(|| {
        let start = name.find(|c: char| c.is_ascii_digit())?;
        let end = start
            + name[start..]
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(name.len() - start);
        find(&format!("{}1{}", &name[..start], &name[end..]))
    })
}

/// Returns the GDTF attribute a parameter with a Nightfall attribute drives, when it has one.
///
/// Cyan, magenta and yellow are additive emitters on an element that also mixes red, green
/// or blue, and subtractive filters otherwise; `additive` says which.
pub fn gdtf_attribute_name(attribute: &Attribute, additive: bool) -> Option<&'static str> {
    Some(match attribute {
        Attribute::Intensity => "Dimmer",
        Attribute::Pan => "Pan",
        Attribute::Tilt => "Tilt",
        Attribute::Red => "ColorAdd_R",
        Attribute::Green => "ColorAdd_G",
        Attribute::Blue => "ColorAdd_B",
        Attribute::Amber => "ColorAdd_RY",
        Attribute::White => "ColorAdd_W",
        Attribute::WarmWhite => "ColorAdd_WW",
        Attribute::CoolWhite => "ColorAdd_CW",
        Attribute::UV => "ColorAdd_UV",
        Attribute::Cyan if additive => "ColorAdd_C",
        Attribute::Magenta if additive => "ColorAdd_M",
        Attribute::Yellow if additive => "ColorAdd_Y",
        Attribute::Cyan => "ColorSub_C",
        Attribute::Magenta => "ColorSub_M",
        Attribute::Yellow => "ColorSub_Y",
        Attribute::Zoom => "Zoom",
        Attribute::Focus => "Focus1",
        Attribute::Gobo => "Gobo1",
        Attribute::Prism => "Prism1",
        Attribute::Frost => "Frost1",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies numbered instances resolve to the listed first instance and unknown names to none.
    #[test]
    fn numbered_instances_resolve_to_first_instance() {
        assert_eq!(
            gdtf_attribute("Shutter2Strobe").unwrap().name,
            "Shutter1Strobe"
        );
        assert_eq!(gdtf_attribute("Frost12").unwrap().name, "Frost1");
        assert_eq!(gdtf_attribute("ColorAdd_R").unwrap().name, "ColorAdd_R");
        assert!(gdtf_attribute("Shutter2Wobble").is_none());
        assert!(gdtf_attribute("Pan2").is_none());
    }

    /// Verifies every color mixing attribute carries a color and every listed name is unique.
    #[test]
    fn table_is_consistent() {
        for attribute in GDTF_ATTRIBUTES {
            let mixes =
                attribute.name.starts_with("ColorAdd_") || attribute.name.starts_with("ColorSub_");
            assert_eq!(attribute.color.is_some(), mixes, "{}", attribute.name);
            let count = GDTF_ATTRIBUTES
                .iter()
                .filter(|other| other.name == attribute.name)
                .count();
            assert_eq!(count, 1, "{} listed once", attribute.name);
        }
    }

    /// Verifies cyan, magenta and yellow map to additive emitters only on additive elements.
    #[test]
    fn cmy_follow_the_element_mixing() {
        assert_eq!(
            gdtf_attribute_name(&Attribute::Cyan, true),
            Some("ColorAdd_C")
        );
        assert_eq!(
            gdtf_attribute_name(&Attribute::Cyan, false),
            Some("ColorSub_C")
        );
        assert_eq!(
            gdtf_attribute_name(&Attribute::Red, false),
            Some("ColorAdd_R")
        );
        assert_eq!(gdtf_attribute_name(&Attribute::Raw, false), None);
    }
}
