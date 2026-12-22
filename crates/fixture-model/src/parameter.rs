// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Profile-declared metadata of a fixture parameter and its value mappings.

use nightfall_dmx::prelude::*;
use serde::{Deserialize, Serialize};

/// Merge strategies for combining parameter values
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[typeshare::typeshare]
pub enum MergeStrategy {
    /// Highest Take Priority - the highest value will be used
    HTP,
    /// Last Takes Priority - the most recent value will be used
    LTP,
}

impl MergeStrategy {
    /// Chooses the merge rule for an attribute whose profile doesn't declare one.
    ///
    /// Intensity merges HTP so that equal-priority playbacks raising the same
    /// dimmer keep the brighter level; every other attribute merges LTP so the
    /// most recently activated layer wins.
    pub fn default_for(attribute: &Attribute) -> Self {
        match attribute {
            Attribute::Intensity => Self::HTP,
            _ => Self::LTP,
        }
    }
}

/// Placement of a parameter's bytes within its fixture's DMX footprint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
pub enum DmxSlots {
    /// Bytes directly follow the previous parameter in fixture DMX order.
    #[default]
    Sequential,
    /// Bytes occupy the given footprint slots.
    Explicit {
        /// DMX break (1-based) the slots belong to. Each break has its own start address.
        dmx_break: u16,
        /// 1-based footprint slots of every byte, most significant first.
        offsets: Vec<u16>,
    },
    /// The parameter is computed by the desk and never occupies a DMX slot.
    Virtual,
}

/// A CIE 1931 color: chromaticity `x`, `y` and relative luminance `Y` (0-100).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct CieColor {
    /// Chromaticity x.
    pub x: f32,
    /// Chromaticity y.
    pub y: f32,
    /// Relative luminance, 100 for a white reference.
    #[serde(rename = "Y")]
    pub luminance: f32,
}

impl CieColor {
    /// Converts an sRGB color (D65 white) to CIE 1931 chromaticity and luminance, so
    /// that white is `Y` 100. Black keeps the white point's chromaticity at `Y` 0.
    pub fn from_srgb(red: u8, green: u8, blue: u8) -> Self {
        /// Undoes the sRGB transfer curve of one 8-bit channel.
        fn linear(channel: u8) -> f32 {
            let value = f32::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }
        let (r, g, b) = (linear(red), linear(green), linear(blue));
        let x = 0.4124 * r + 0.3576 * g + 0.1805 * b;
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let z = 0.0193 * r + 0.1192 * g + 0.9505 * b;
        let sum = x + y + z;
        if sum <= f32::EPSILON {
            return Self {
                x: 0.3127,
                y: 0.3290,
                luminance: 0.0,
            };
        }
        Self {
            x: x / sum,
            y: y / sum,
            luminance: y * 100.0,
        }
    }
}

/// Physical quantity of a function's physical values, from the profile's attribute definition.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub enum PhysicalUnit {
    /// No physical unit, or the attribute definition could not be resolved.
    #[default]
    None,
    /// Percentage (%).
    Percent,
    /// Meters (m).
    Length,
    /// Kilograms (kg).
    Mass,
    /// Seconds (s).
    Time,
    /// Kelvin (K).
    Temperature,
    /// Candela (cd).
    LuminousIntensity,
    /// Degrees.
    Angle,
    /// Newtons (N).
    Force,
    /// Hertz (Hz).
    Frequency,
    /// Amperes (A).
    Current,
    /// Volts (V).
    Voltage,
    /// Watts (W).
    Power,
    /// Joules (J).
    Energy,
    /// Square meters (m²).
    Area,
    /// Cubic meters (m³).
    Volume,
    /// Meters per second (m/s).
    Speed,
    /// Meters per second squared (m/s²).
    Acceleration,
    /// Degrees per second.
    AngularSpeed,
    /// Degrees per second squared.
    AngularAcceleration,
    /// Nanometers (nm).
    WaveLength,
    /// Abstract color component intensity from 0 to 1.
    ColorComponent,
}

/// The GDTF attribute family of a wheel. A wheel's attributes are named by family,
/// wheel number and what they do, such as `Color2`, `Gobo1PosRotate` or `Prism1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WheelFamily {
    /// A wheel of color filters (`ColorN`).
    Color,
    /// A wheel of gobos (`GoboN`).
    Gobo,
    /// A wheel of prisms (`PrismN`).
    Prism,
    /// An animation wheel (`AnimationWheelN`).
    AnimationWheel,
}

impl WheelFamily {
    /// Every family, in the order [`WheelFamily::parse`] tries their prefixes.
    pub const ALL: [Self; 4] = [Self::Color, Self::Gobo, Self::Prism, Self::AnimationWheel];

    /// Returns the attribute prefix of the family, such as `"Gobo"`.
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Color => "Color",
            Self::Gobo => "Gobo",
            Self::Prism => "Prism",
            Self::AnimationWheel => "AnimationWheel",
        }
    }

    /// Returns the attribute that selects slots on wheel `number` of the family, such
    /// as `Gobo2`.
    pub fn attribute(self, number: u32) -> String {
        format!("{}{number}", self.prefix())
    }

    /// Splits an attribute into its wheel family, wheel number and the rest of the
    /// name, such as `Gobo2PosRotate` into `(Gobo, 2, "PosRotate")`.
    ///
    /// A name without a wheel number is wheel 1, as in `Gobo` or `GoboPos`. Every name
    /// starting with a family prefix splits, `ColorAdd_R` into `(Color, 1, "Add_R")`
    /// among them, so callers match the rest to the functions they handle.
    pub fn parse(attribute: &str) -> Option<(Self, u32, &str)> {
        Self::ALL.into_iter().find_map(|family| {
            let (number, rest) = split_number(attribute.strip_prefix(family.prefix())?)?;
            Some((family, number, rest))
        })
    }
}

/// Splits the instance number off the front of the rest of a GDTF attribute name, such
/// as `"2PosRotate"` into `(2, "PosRotate")`. Without digits the number is 1.
fn split_number(rest: &str) -> Option<(u32, &str)> {
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let number = if digits == 0 {
        1
    } else {
        rest[..digits].parse().ok()?
    };
    Some((number, &rest[digits..]))
}

impl PhysicalUnit {
    /// Returns the name GDTF gives the unit in an attribute definition's `PhysicalUnit`.
    ///
    /// Names match the variants except angular acceleration, which GDTF spells `AngularAccc`.
    pub fn gdtf_name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Percent => "Percent",
            Self::Length => "Length",
            Self::Mass => "Mass",
            Self::Time => "Time",
            Self::Temperature => "Temperature",
            Self::LuminousIntensity => "LuminousIntensity",
            Self::Angle => "Angle",
            Self::Force => "Force",
            Self::Frequency => "Frequency",
            Self::Current => "Current",
            Self::Voltage => "Voltage",
            Self::Power => "Power",
            Self::Energy => "Energy",
            Self::Area => "Area",
            Self::Volume => "Volume",
            Self::Speed => "Speed",
            Self::Acceleration => "Acceleration",
            Self::AngularSpeed => "AngularSpeed",
            Self::AngularAcceleration => "AngularAccc",
            Self::WaveLength => "WaveLength",
            Self::ColorComponent => "ColorComponent",
        }
    }
}

/// What a profile function does to the optics of the beams it reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub enum OpticalFunctionKind {
    /// Selects gobo wheel slots; slots with media project an image.
    GoboSelect,
    /// Holds the selected gobo at an angle.
    GoboIndex,
    /// Rotates the selected gobo continuously at an angular speed.
    GoboRotate,
    /// Selects prism wheel slots, splitting the beam into the slot's facets.
    PrismSelect,
    /// Holds the inserted prism at an angle.
    PrismIndex,
    /// Rotates the inserted prism continuously at an angular speed.
    PrismRotate,
    /// Sets the full beam angle in degrees.
    Zoom,
    /// Sets the projection focus distance in meters.
    Focus,
}

/// Optical meaning of a profile function, resolved from its attribute and physical range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct OpticalFunction {
    /// What the function does.
    pub kind: OpticalFunctionKind,
    /// 1-based gobo or prism wheel the function belongs to; 0 for zoom and focus.
    pub wheel: u32,
}

impl OpticalFunction {
    /// Classifies a profile function by its GDTF attribute name, unit and physical range.
    ///
    /// Wheel attributes are `Gobo<n><kind>` or `Prism<n><kind>`, where an empty
    /// `<n>` is wheel 1. `Pos` holds an index angle and `PosRotate` spins; other
    /// `Pos…` kinds (shake) have no projected effect. Any other gobo kind
    /// (selection, spin, shake through slots) picks slots, while prisms only split
    /// on the bare attribute. Zoom counts only when it states real degrees: GDTF
    /// defaults an unauthored PhysicalFrom/To to 0/1, so a span of one degree or
    /// less carries no angle even with an Angle unit. Focus counts only in meters.
    pub fn classify(
        attribute: &str,
        unit: PhysicalUnit,
        physical_from: f32,
        physical_to: f32,
    ) -> Option<Self> {
        let numbered = |prefix: &str| split_number(attribute.strip_prefix(prefix)?);
        if let Some((_, "")) = numbered("Zoom") {
            let span = physical_from.abs().max(physical_to.abs());
            return (unit == PhysicalUnit::Angle && span > 1.0).then_some(Self {
                kind: OpticalFunctionKind::Zoom,
                wheel: 0,
            });
        }
        if let Some((_, "" | "Distance")) = numbered("Focus") {
            return (unit == PhysicalUnit::Length).then_some(Self {
                kind: OpticalFunctionKind::Focus,
                wheel: 0,
            });
        }
        let (family, wheel, rest) = WheelFamily::parse(attribute)?;
        let kind = match (family, rest) {
            (WheelFamily::Gobo, "Pos") => OpticalFunctionKind::GoboIndex,
            (WheelFamily::Gobo, "PosRotate") => OpticalFunctionKind::GoboRotate,
            (WheelFamily::Gobo, rest) if rest.starts_with("Pos") => return None,
            (WheelFamily::Gobo, _) => OpticalFunctionKind::GoboSelect,
            (WheelFamily::Prism, "") => OpticalFunctionKind::PrismSelect,
            (WheelFamily::Prism, "Pos") => OpticalFunctionKind::PrismIndex,
            (WheelFamily::Prism, "PosRotate") => OpticalFunctionKind::PrismRotate,
            _ => return None,
        };
        Some(Self { kind, wheel })
    }
}

/// One facet of a prism wheel slot: how it displaces the beam and the color it transmits.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct PrismFacet {
    /// Column-major homogeneous 2D facet transform: `[0..3]` and `[3..6]` are the scaled x
    /// and y axes, `[6]`/`[7]` the translation, and `[2]`, `[5]`, `[8]` are `0, 0, 1`.
    pub transform: [f32; 9],
    /// Transmission color of the facet.
    pub color: CieColor,
}

/// A named DMX sub-range within a parameter function, e.g. one gobo or color slot.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct ParameterFunctionSet {
    /// Display name, e.g. "Open" or "Gobo 3".
    pub name: String,
    /// First DMX value of the set, at the parameter's resolution.
    pub dmx_from: u32,
    /// Last DMX value of the set, inclusive.
    pub dmx_to: u32,
    /// 1-based slot of the function's wheel selected by this set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wheel_slot: Option<u32>,
    /// Filter color of the selected wheel slot, when it colors the beam.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<CieColor>,
    /// Image of the selected wheel slot (e.g. a gobo), as its archive media name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<String>,
    /// Facets of the selected wheel slot when it is a prism; empty means the beam is not split.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facets: Vec<PrismFacet>,
    /// Physical value at `dmx_from` when the set overrides its function's scale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical_from: Option<f32>,
    /// Physical value at `dmx_to` when the set overrides its function's scale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical_to: Option<f32>,
}

/// Another parameter of the same fixture, by element position and attribute.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct ElementParameterRef {
    /// 0-based index into the fixture's elements.
    pub element: u32,
    /// Attribute of the referenced parameter within that element.
    pub attribute: Attribute,
}

/// Activates a function only while another parameter outputs a DMX value in range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct ModeMasterCondition {
    /// Parameter whose DMX value selects the mode.
    pub master: ElementParameterRef,
    /// First master DMX value activating the function, at the master's resolution.
    pub dmx_from: u32,
    /// Last master DMX value activating the function, inclusive.
    pub dmx_to: u32,
}

/// How a relation's master combines with its follower function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub enum RelationKind {
    /// The follower's level is scaled by the master's level.
    Multiply,
    /// The follower's level is replaced by the master's level.
    Override,
}

/// A master parameter that modifies a function's output level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct FunctionRelation {
    /// Master parameter.
    pub master: ElementParameterRef,
    /// How the master combines with the function.
    pub kind: RelationKind,
}

/// One segment start of a piecewise cubic DMX-to-physical curve.
///
/// From `dmx_percent` up to the next point, the physical percentage is
/// `cfc0 + cfc1·d + cfc2·d² + cfc3·d³`, where `d` is the DMX percentage past
/// `dmx_percent`. Percentages are of the function's DMX and physical spans.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct ProfilePoint {
    /// DMX percentage (0-100) where the segment starts.
    pub dmx_percent: f32,
    /// Constant coefficient.
    pub cfc0: f32,
    /// Linear coefficient.
    pub cfc1: f32,
    /// Quadratic coefficient.
    pub cfc2: f32,
    /// Cubic coefficient.
    pub cfc3: f32,
}

/// Evaluates a DMX profile at a DMX percentage (0-100), returning a physical percentage.
///
/// Positions before the first point use the first segment. An empty profile
/// is linear.
pub fn evaluate_profile(points: &[ProfilePoint], dmx_percent: f32) -> f32 {
    let Some(point) = points
        .iter()
        .rev()
        .find(|point| point.dmx_percent <= dmx_percent)
        .or_else(|| points.first())
    else {
        return dmx_percent;
    };
    let d = dmx_percent - point.dmx_percent;
    point.cfc0 + d * (point.cfc1 + d * (point.cfc2 + d * point.cfc3))
}

/// A DMX range of a parameter with one meaning, e.g. a GDTF channel function.
///
/// A single DMX channel can select a gobo in one range and rotate it in
/// another; each range keeps its own attribute and physical scale.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct ParameterFunction {
    /// Function name.
    pub name: String,
    /// Profile attribute name the range controls, e.g. "Gobo1" or "Gobo1PosRotate".
    pub attribute: String,
    /// First DMX value of the range, at the parameter's resolution.
    pub dmx_from: u32,
    /// Last DMX value of the range, inclusive.
    pub dmx_to: u32,
    /// Physical value at `dmx_from`.
    pub physical_from: f32,
    /// Physical value at `dmx_to`.
    pub physical_to: f32,
    /// Unit of the physical values; values with [`PhysicalUnit::None`] must not be read as
    /// metres or degrees.
    #[serde(default)]
    pub physical_unit: PhysicalUnit,
    /// Wheel the range indexes into, when it selects wheel slots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wheel: Option<String>,
    /// What the range does to beam optics, when it drives a gobo, prism, zoom or focus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optical: Option<OpticalFunction>,
    /// Measured color of the emitter this range drives, for additive color mixing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emitter_color: Option<CieColor>,
    /// Named sub-ranges in ascending DMX order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sets: Vec<ParameterFunctionSet>,
    /// Condition under which this function applies. Functions with different
    /// conditions may overlap in DMX range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_master: Option<ModeMasterCondition>,
    /// Masters that modify this function's level.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relations: Vec<FunctionRelation>,
    /// DMX-to-physical curve; empty means linear.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profile: Vec<ProfilePoint>,
}

/// Metadata for a parameter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct ParameterMetadata {
    /// Where this parameter's bytes are placed in the fixture footprint.
    #[serde(default)]
    pub dmx_slots: DmxSlots,
    /// DMX ranges with distinct meanings, in ascending DMX order. Empty means
    /// the whole range is one linear function.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<ParameterFunction>,
    /// DMX value the fixture rests at when nothing controls it, at the parameter's resolution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_dmx: Option<u32>,
    /// DMX value to output while the element is highlighted, at the parameter's resolution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlight_dmx: Option<u32>,
    /// The DMX channel width of this logical parameter
    pub resolution: DmxValueResolution,
    /// Which attribute this parameter controls
    pub attribute: Attribute,
    /// Unit used for values entered and displayed by operators.
    #[serde(default)]
    pub native_unit: ParameterUnit,
    /// Whether this parameter's logical values are unsigned or centered around zero.
    #[serde(default)]
    pub value_polarity: ParameterValuePolarity,
    /// The minimum value of this parameter. The parameter can hold values
    /// outside this bound in individual layers, but final output will be
    /// clamped to this value.
    pub min: ParameterDmxValue,
    /// The maximum value of this parameter. The parameter can hold values
    /// outside this bound in individual layers, but final output will be
    /// clamped to this value.
    pub max: ParameterDmxValue,
    /// Fixed offset applied after merging and before clamping.
    /// Can be specified as a raw DMX value or as a percentage of the parameter's range.
    pub offset: ParameterValue,
    /// Whether low and high values should be inverted upon output. This
    /// can be useful for pan/tilt if a fixture was mounted rotated 180 degrees,
    /// for example.
    pub is_inverted: bool,
    /// Whether this parameter is a 'snap' parameter (not fade-able)
    pub is_snap: bool,
    /// The merge strategy for this parameter
    pub merge_type: MergeStrategy,
    /// Whether intensity masters scale this parameter.
    ///
    /// Every intensity master applies, whether it targets all fixtures, a group or a
    /// selection. Importers clear it on virtual dimmers whose light path another dimmer
    /// already scales, and playback faders skip those dimmers too, so the level is not
    /// applied twice.
    pub scaled_by_intensity_masters: bool,
}

impl Default for ParameterMetadata {
    fn default() -> Self {
        Self {
            dmx_slots: DmxSlots::Sequential,
            functions: Vec::new(),
            default_dmx: None,
            highlight_dmx: None,
            resolution: DmxValueResolution::Coarse,
            attribute: Attribute::Intensity,
            native_unit: ParameterUnit::Percent,
            value_polarity: ParameterValuePolarity::Unsigned,
            min: 0.0,
            max: ChannelDmxValue::MAX as ParameterDmxValue,
            offset: ParameterValue::Absolute { value: 0.0 },
            is_inverted: false,
            is_snap: false,
            merge_type: MergeStrategy::HTP,
            scaled_by_intensity_masters: false,
        }
    }
}

impl ParameterMetadata {
    /// Gives a pan or tilt parameter the angular range its profile states, in degrees, or
    /// keeps it in percent when the profile states none.
    ///
    /// A range written high to low inverts the parameter, so values still rise with the
    /// angle. Ranges that are not finite or span nothing count as missing. Other attributes
    /// are left untouched.
    pub fn apply_position_physical_range(&mut self, physical_range: Option<(f32, f32)>) {
        if !matches!(self.attribute, Attribute::Pan | Attribute::Tilt) {
            return;
        }

        let Some((first, second)) = physical_range.filter(|(first, second)| {
            first.is_finite() && second.is_finite() && (*first - *second).abs() > f32::EPSILON
        }) else {
            self.native_unit = ParameterUnit::Percent;
            return;
        };

        self.native_unit = ParameterUnit::Degrees;
        self.min = first.min(second);
        self.max = first.max(second);
        self.is_inverted ^= first > second;
    }

    /// Returns the DMX break this parameter writes bytes to, or `None` for virtual parameters.
    ///
    /// Sequential parameters always belong to the primary break 1.
    pub fn dmx_break(&self) -> Option<u16> {
        match &self.dmx_slots {
            DmxSlots::Sequential => Some(1),
            DmxSlots::Explicit { dmx_break, .. } => Some(*dmx_break),
            DmxSlots::Virtual => None,
        }
    }

    /// Returns true when the profile places the parameter in no DMX slot, so
    /// it exists only in the console and only the console can apply relations
    /// involving it.
    pub fn is_virtual(&self) -> bool {
        self.dmx_slots == DmxSlots::Virtual
    }

    /// Returns true for parameters that dim an element.
    pub fn is_dimmer(&self) -> bool {
        self.attribute == Attribute::Intensity
    }

    /// Returns true when the parameter's default is at or below its minimum,
    /// so releasing it to the default takes it dark. A parameter without a
    /// default DMX value rests at zero.
    pub fn default_is_dark(&self) -> bool {
        self.default_dmx
            .is_none_or(|dmx| self.logical_value_from_dmx(dmx) <= self.min)
    }

    /// Returns true for parameters that emit light of their own color: color
    /// attributes and any parameter with a function driving a measured emitter.
    pub fn is_emitter(&self) -> bool {
        self.attribute.category() == AttributeCategory::Color
            || self
                .functions
                .iter()
                .any(|function| function.emitter_color.is_some())
    }

    /// Returns the function whose DMX range contains `dmx`.
    pub fn function_at(&self, dmx: u32) -> Option<&ParameterFunction> {
        self.functions
            .iter()
            .find(|function| (function.dmx_from..=function.dmx_to).contains(&dmx))
    }

    /// Converts a DMX integer at this parameter's resolution to the logical
    /// value that outputs it, inverting the output mapping (range and inversion).
    pub fn logical_value_from_dmx(&self, dmx: u32) -> ParameterDmxValue {
        let max_dmx = self.resolution.dmx_max() as ParameterDmxValue;
        let normalized = (dmx as ParameterDmxValue / max_dmx).clamp(0.0, 1.0);
        let min = self.logical_min();
        let max = self.logical_max();
        let value = min + normalized * (max - min);
        if self.is_inverted {
            min + max - value
        } else {
            value
        }
    }

    /// Converts a DMX integer at this parameter's resolution to the value that outputs it,
    /// the exact inverse of [`Self::dmx_value`]: range, inversion and calibration offset are
    /// all undone, so asserting the result writes `dmx` back to the wire.
    ///
    /// DMX values that only a clamped offset could reach map to the edge of the range.
    pub fn value_from_dmx(&self, dmx: u32) -> ParameterDmxValue {
        let min = self.logical_min();
        let max = self.logical_max();
        let offset = self.offset.resolve_as_dmx_offset(min, max);
        (self.logical_value_from_dmx(dmx) - offset).clamp(min, max)
    }

    /// Returns the value operators see for a logical `value`: clamped to the
    /// logical range and inverted when configured, without calibration offset.
    ///
    /// Inversion mirrors the range, so applying this to a logical output
    /// recovers the value that produced it.
    pub fn logical_output(&self, value: ParameterDmxValue) -> ParameterDmxValue {
        let min = self.logical_min();
        let max = self.logical_max();
        let value = value.clamp(min, max);
        if self.is_inverted {
            min + max - value
        } else {
            value
        }
    }

    /// Returns the physical output value for a logical `value`: applies the
    /// calibration offset, clamps to the logical range and applies inversion.
    pub fn raw_value(&self, value: ParameterDmxValue) -> ParameterDmxValue {
        let min = self.logical_min();
        let max = self.logical_max();
        let offset = self.offset.resolve_as_dmx_offset(min, max);
        let value = (value + offset).clamp(min, max);
        if self.is_inverted {
            min + max - value
        } else {
            value
        }
    }

    /// Returns the DMX integer at this parameter's resolution that a logical
    /// `value` outputs, the forward mapping of [`Self::logical_value_from_dmx`].
    pub fn dmx_value(&self, value: ParameterDmxValue) -> u32 {
        (self.output_level(value) * self.resolution.dmx_max() as ParameterDmxValue).round() as u32
    }

    /// Returns the 0-1 level a logical `value` outputs, before rounding to a
    /// DMX integer: its position in the logical range after calibration
    /// offset and inversion, so an inverted channel at its logical maximum
    /// outputs level 0.
    pub fn output_level(&self, value: ParameterDmxValue) -> ParameterDmxValue {
        let min = self.logical_min();
        let range = self.logical_max() - min;
        if range > 0.0 {
            ((self.raw_value(value) - min) / range).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Returns the minimum logical value operators should use for this parameter.
    pub fn logical_min(&self) -> ParameterDmxValue {
        if self.value_polarity == ParameterValuePolarity::Signed && self.min >= 0.0 {
            -(self.max - self.min) / 2.0
        } else {
            self.min
        }
    }

    /// Returns the maximum logical value operators should use for this parameter.
    pub fn logical_max(&self) -> ParameterDmxValue {
        if self.value_polarity == ParameterValuePolarity::Signed && self.min >= 0.0 {
            (self.max - self.min) / 2.0
        } else {
            self.max
        }
    }

    /// Returns the logical value span for this parameter.
    pub fn logical_range(&self) -> ParameterDmxValue {
        self.logical_max() - self.logical_min()
    }

    /// Converts an absolute logical parameter value into an absolute percentage.
    pub fn absolute_value_to_percent(&self, value: ParameterDmxValue) -> Percentage {
        let min = self.logical_min();
        let range = self.logical_range();
        if range <= 0.0 {
            return 0.0.into();
        }

        let normalized = ((value.clamp(min, self.logical_max()) - min) / range).clamp(0.0, 1.0);
        match self.value_polarity {
            ParameterValuePolarity::Unsigned => normalized.into(),
            ParameterValuePolarity::Signed => (normalized * 2.0 - 1.0).into(),
        }
    }

    /// Converts an absolute percentage into an absolute logical parameter value.
    pub fn absolute_percent_to_value(&self, value: Percentage) -> ParameterDmxValue {
        let min = self.logical_min();
        let range = self.logical_range();
        match self.value_polarity {
            ParameterValuePolarity::Unsigned => {
                let clamped_percent = value.clamp(0.0.into(), 1.0.into());
                min + range * clamped_percent.as_f32()
            }
            ParameterValuePolarity::Signed => {
                let percent = value.clamp((-1.0).into(), 1.0.into()).as_f32();
                min + range * ((percent + 1.0) / 2.0)
            }
        }
    }

    /// Converts absolute parameter values to raw logical-value representation.
    pub fn parameter_value_as_absolute(&self, value: &ParameterValue) -> ParameterValue {
        match value {
            ParameterValue::AbsolutePercent { value } => ParameterValue::Absolute {
                value: self.absolute_percent_to_value(*value),
            },
            _ => *value,
        }
    }

    /// Converts absolute parameter values to percentage representation.
    pub fn parameter_value_as_absolute_percent(&self, value: &ParameterValue) -> ParameterValue {
        match value {
            ParameterValue::Absolute { value } => ParameterValue::AbsolutePercent {
                value: self.absolute_value_to_percent(*value),
            },
            _ => *value,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies position imports without physical bounds retain percentage semantics.
    #[test]
    fn missing_position_bounds_fall_back_to_percent() {
        let mut metadata = ParameterMetadata {
            attribute: Attribute::Pan,
            native_unit: ParameterUnit::Degrees,
            max: 65_535.0,
            ..Default::default()
        };

        metadata.apply_position_physical_range(None);

        assert_eq!(metadata.native_unit, ParameterUnit::Percent);
        assert_eq!(metadata.min, 0.0);
        assert_eq!(metadata.max, 65_535.0);
    }

    /// Verifies physical position bounds replace raw DMX ranges with degree ranges.
    #[test]
    fn position_bounds_enable_degree_units() {
        let mut metadata = ParameterMetadata {
            attribute: Attribute::Tilt,
            native_unit: ParameterUnit::Percent,
            max: 65_535.0,
            ..Default::default()
        };

        metadata.apply_position_physical_range(Some((270.0, 0.0)));

        assert_eq!(metadata.native_unit, ParameterUnit::Degrees);
        assert_eq!(metadata.min, 0.0);
        assert_eq!(metadata.max, 270.0);
        assert!(metadata.is_inverted);
    }

    /// Verifies showfiles written before native units were introduced remain readable.
    #[test]
    fn parameter_metadata_defaults_missing_native_unit() {
        let metadata: ParameterMetadata = serde_json::from_value(serde_json::json!({
            "resolution": "Coarse",
            "attribute": { "type": "Intensity" },
            "value_polarity": "Unsigned",
            "min": 0.0,
            "max": 255.0,
            "offset": { "type": "Absolute", "data": { "value": 0.0 } },
            "is_inverted": false,
            "is_snap": false,
            "merge_type": "HTP",
            "scaled_by_intensity_masters": true
        }))
        .expect("deserialize legacy parameter metadata");

        assert_eq!(metadata.native_unit, ParameterUnit::Percent);
    }

    /// Builds parameter metadata with overridable polarity for value-resolution tests.
    fn metadata(value_polarity: ParameterValuePolarity) -> ParameterMetadata {
        ParameterMetadata {
            value_polarity,
            max: 540.0,
            merge_type: MergeStrategy::LTP,
            ..Default::default()
        }
    }

    /// Verifies metadata conversion preserves unsigned absolute values through percentage form.
    #[test]
    fn unsigned_absolute_values_round_trip_through_absolute_percent() {
        let metadata = metadata(ParameterValuePolarity::Unsigned);
        let percent = metadata
            .parameter_value_as_absolute_percent(&ParameterValue::Absolute { value: 270.0 });
        assert_eq!(
            percent,
            ParameterValue::AbsolutePercent { value: 0.5.into() }
        );

        assert_eq!(
            metadata.parameter_value_as_absolute(&percent),
            ParameterValue::Absolute { value: 270.0 }
        );
    }

    /// Verifies metadata conversion preserves signed absolute values through percentage form.
    #[test]
    fn signed_absolute_values_round_trip_through_absolute_percent() {
        let metadata = metadata(ParameterValuePolarity::Signed);
        let percent = metadata
            .parameter_value_as_absolute_percent(&ParameterValue::Absolute { value: 135.0 });
        assert_eq!(
            percent,
            ParameterValue::AbsolutePercent { value: 0.5.into() }
        );

        assert_eq!(
            metadata.parameter_value_as_absolute(&percent),
            ParameterValue::Absolute { value: 135.0 }
        );
    }

    /// Verifies the DMX-to-logical inverse reproduces the same DMX on output, including inversion.
    #[test]
    fn logical_value_from_dmx_round_trips_through_output() {
        for (is_inverted, min, max) in [
            (false, -125.0, 125.0),
            (true, -270.0, 270.0),
            (false, 0.0, 65_535.0),
        ] {
            let metadata = ParameterMetadata {
                attribute: Attribute::Tilt,
                value_polarity: ParameterValuePolarity::Signed,
                resolution: DmxValueResolution::Fine,
                min,
                max,
                is_inverted,
                merge_type: MergeStrategy::LTP,
                ..Default::default()
            };
            for dmx in [0u32, 1, 12_345, 32_768, 65_535] {
                assert_eq!(
                    metadata.dmx_value(metadata.logical_value_from_dmx(dmx)),
                    dmx,
                    "inverted={is_inverted} range={min}..{max}"
                );
            }
        }
    }

    /// Verifies the DMX-to-value inverse undoes the calibration offset as well as inversion, so
    /// the value it returns writes the same DMX back.
    #[test]
    fn value_from_dmx_round_trips_through_offset_and_inversion() {
        for (is_inverted, offset) in [(false, 10.0), (true, 0.0), (true, -20.0)] {
            let metadata = ParameterMetadata {
                attribute: Attribute::Pan,
                resolution: DmxValueResolution::Coarse,
                max: 255.0,
                offset: ParameterValue::Absolute { value: offset },
                is_inverted,
                ..Default::default()
            };
            for dmx in [40u32, 128, 200] {
                assert_eq!(
                    metadata.dmx_value(metadata.value_from_dmx(dmx)),
                    dmx,
                    "inverted={is_inverted} offset={offset}"
                );
            }
        }
    }

    /// Verifies the logical output of an inverted parameter maps back to the
    /// value that produced it.
    #[test]
    fn logical_output_inverts_itself() {
        let metadata = ParameterMetadata {
            is_inverted: true,
            ..Default::default()
        };
        assert_eq!(metadata.logical_output(51.0), 204.0);
        assert_eq!(metadata.logical_output(metadata.logical_output(51.0)), 51.0);
        assert_eq!(metadata.logical_output(300.0), 0.0);
    }

    /// Verifies only virtual slots make a parameter virtual.
    #[test]
    fn virtual_slots_make_parameters_virtual() {
        assert!(!ParameterMetadata::default().is_virtual());
        let virtual_slots = ParameterMetadata {
            dmx_slots: DmxSlots::Virtual,
            ..Default::default()
        };
        assert!(virtual_slots.is_virtual());
    }

    /// Verifies color attributes and measured emitters emit light, while
    /// dimmers and beam attributes do not.
    #[test]
    fn emitters_are_color_attributes_or_measured_emitters() {
        let of = |attribute| ParameterMetadata {
            attribute,
            ..Default::default()
        };
        assert!(of(Attribute::Red).is_emitter());
        assert!(of(Attribute::Cyan).is_emitter());
        assert!(!of(Attribute::Intensity).is_emitter());
        assert!(!of(Attribute::Zoom).is_emitter());
        let measured = ParameterMetadata {
            functions: vec![ParameterFunction {
                emitter_color: Some(CieColor {
                    x: 0.3,
                    y: 0.3,
                    luminance: 100.0,
                }),
                ..Default::default()
            }],
            ..of(Attribute::Custom {
                label: "Lime".to_string(),
            })
        };
        assert!(measured.is_emitter());
    }

    /// Verifies profiles evaluate each point's cubic from its own start, and
    /// that an empty profile is linear.
    #[test]
    fn profiles_evaluate_piecewise_cubics() {
        let point = |dmx_percent, cfc0, cfc1| ProfilePoint {
            dmx_percent,
            cfc0,
            cfc1,
            cfc2: 0.0,
            cfc3: 0.0,
        };
        // Flat at 0% until half-way, then rising to 100%.
        let profile = [point(0.0, 0.0, 0.0), point(50.0, 0.0, 2.0)];
        assert_eq!(evaluate_profile(&profile, 25.0), 0.0);
        assert_eq!(evaluate_profile(&profile, 75.0), 50.0);
        assert_eq!(evaluate_profile(&profile, 100.0), 100.0);
        assert_eq!(evaluate_profile(&[], 40.0), 40.0);
    }

    /// Verifies function lookup finds the range containing a DMX value.
    #[test]
    fn function_at_finds_containing_range() {
        let function = |name: &str, dmx_from, dmx_to| ParameterFunction {
            name: name.to_string(),
            attribute: name.to_string(),
            dmx_from,
            dmx_to,
            physical_from: 0.0,
            physical_to: 1.0,
            ..Default::default()
        };
        let metadata = ParameterMetadata {
            functions: vec![
                function("Gobo1", 0, 127),
                function("Gobo1PosRotate", 128, 255),
            ],
            ..Default::default()
        };
        assert_eq!(metadata.function_at(10).unwrap().name, "Gobo1");
        assert_eq!(metadata.function_at(200).unwrap().name, "Gobo1PosRotate");
        assert!(ParameterMetadata::default().function_at(10).is_none());
    }

    /// Verifies sRGB colors convert to the D65 white point, sRGB primaries and their
    /// luminance, and that black keeps the white chromaticity at no luminance.
    #[test]
    fn srgb_converts_to_cie_chromaticity_and_luminance() {
        let close = |color: CieColor, x: f32, y: f32, luminance: f32| {
            assert!((color.x - x).abs() < 1e-3, "{color:?}");
            assert!((color.y - y).abs() < 1e-3, "{color:?}");
            assert!((color.luminance - luminance).abs() < 0.1, "{color:?}");
        };
        close(CieColor::from_srgb(255, 255, 255), 0.3127, 0.3290, 100.0);
        close(CieColor::from_srgb(255, 0, 0), 0.64, 0.33, 21.26);
        close(CieColor::from_srgb(0, 0, 255), 0.15, 0.06, 7.22);
        close(CieColor::from_srgb(0, 0, 0), 0.3127, 0.3290, 0.0);
    }

    /// Verifies wheel attribute names split into family, wheel number and the rest, a
    /// missing number reading as wheel 1, and that building a name parses back.
    #[test]
    fn wheel_family_splits_and_builds_attributes() {
        assert_eq!(
            WheelFamily::parse("Gobo2PosRotate"),
            Some((WheelFamily::Gobo, 2, "PosRotate"))
        );
        assert_eq!(
            WheelFamily::parse("Prism"),
            Some((WheelFamily::Prism, 1, ""))
        );
        assert_eq!(
            WheelFamily::parse("AnimationWheel1"),
            Some((WheelFamily::AnimationWheel, 1, ""))
        );
        assert_eq!(WheelFamily::parse("Zoom"), None);
        assert_eq!(WheelFamily::Color.attribute(3), "Color3");
        for family in WheelFamily::ALL {
            assert_eq!(
                WheelFamily::parse(&family.attribute(4)),
                Some((family, 4, ""))
            );
        }
    }

    /// Verifies wheel attributes classify by family, wheel number and function kind, and
    /// zoom and focus only when their physical range carries degrees or meters.
    #[test]
    fn optical_function_classifies_attributes() {
        use OpticalFunctionKind::*;
        let classify = |attribute: &str| {
            OpticalFunction::classify(attribute, PhysicalUnit::None, 0.0, 1.0)
                .map(|optical| (optical.kind, optical.wheel))
        };
        assert_eq!(classify("Gobo1"), Some((GoboSelect, 1)));
        assert_eq!(classify("Gobo"), Some((GoboSelect, 1)));
        assert_eq!(classify("Gobo2SelectSpin"), Some((GoboSelect, 2)));
        assert_eq!(classify("Gobo1Pos"), Some((GoboIndex, 1)));
        assert_eq!(classify("Gobo3PosRotate"), Some((GoboRotate, 3)));
        assert_eq!(classify("Gobo1PosShake"), None);
        assert_eq!(classify("Prism1"), Some((PrismSelect, 1)));
        assert_eq!(classify("Prism2PosRotate"), Some((PrismRotate, 2)));
        assert_eq!(classify("Prism1Pos"), Some((PrismIndex, 1)));
        assert_eq!(classify("Prism1Macro"), None);
        assert_eq!(classify("Dimmer"), None);

        let angle = |from, to| {
            OpticalFunction::classify("Zoom", PhysicalUnit::Angle, from, to)
                .map(|optical| optical.kind)
        };
        assert_eq!(angle(5.0, 40.0), Some(Zoom));
        assert_eq!(
            angle(0.0, 1.0),
            None,
            "GDTF's unauthored 0-1 range has no degrees"
        );
        assert_eq!(
            OpticalFunction::classify("Zoom", PhysicalUnit::Percent, 0.0, 100.0),
            None
        );
        assert_eq!(
            OpticalFunction::classify("ZoomModeSpot", PhysicalUnit::Angle, 5.0, 40.0),
            None
        );
        for focus in ["Focus1", "Focus1Distance"] {
            assert_eq!(
                OpticalFunction::classify(focus, PhysicalUnit::Length, 1.0, 20.0)
                    .map(|optical| optical.kind),
                Some(Focus)
            );
        }
        assert_eq!(
            OpticalFunction::classify("Focus1", PhysicalUnit::None, 0.0, 1.0),
            None
        );
    }
}
