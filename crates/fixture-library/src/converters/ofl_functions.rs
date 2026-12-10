// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Converts OFL capabilities to profile functions named like GDTF attributes.
//!
//! See: https://github.com/OpenLightingProject/open-fixture-library/blob/master/docs/capability-types.md

use std::collections::HashMap;

use nightfall_dmx::prelude::*;
use nightfall_fixture_model::prelude::*;
use open_fixture_library::{
    OflCapability, OflChannel, OflEntity, OflFixture, OflUnit, OflWheel, OflWheelSlot,
    scale_dmx_value,
};

use super::gdtf::map_gdtf_attribute_to_nightfall;
use super::ofl::map_color_to_attribute;

/// Entity properties that carry a capability's physical value, tried in order.
fn entity_properties(capability_type: &str) -> &'static [&'static str] {
    match capability_type {
        "Intensity" | "ColorIntensity" => &["brightness"],
        "ColorPreset" | "ColorTemperature" => &["colorTemperature"],
        "ShutterStrobe" => &["speed", "duration"],
        "StrobeSpeed" | "EffectSpeed" | "Speed" | "IrisEffect" | "FrostEffect" => &["speed"],
        "StrobeDuration" | "EffectDuration" => &["duration"],
        "Pan" | "Tilt" | "Zoom" | "BeamAngle" | "BladeSystemRotation" => &["angle"],
        "PanContinuous" | "TiltContinuous" => &["speed"],
        "PanTiltSpeed" => &["speed", "duration"],
        "WheelShake" => &["shakeSpeed", "shakeAngle"],
        "WheelSlotRotation" | "WheelRotation" | "Prism" | "PrismRotation" | "Rotation"
        | "BladeRotation" => &["speed", "angle"],
        "Effect" => &["speed", "duration", "parameter"],
        "EffectParameter" | "Maintenance" => &["parameter"],
        "SoundSensitivity" => &["soundSensitivity"],
        "BeamPosition" => &["horizontalAngle", "verticalAngle"],
        "Focus" => &["distance"],
        "Iris" => &["openPercent"],
        "Frost" => &["frostIntensity"],
        "BladeInsertion" => &["insertion"],
        "Fog" | "FogOutput" => &["fogOutput"],
        "Time" => &["time"],
        _ => &[],
    }
}

/// Kind of wheel, which picks the GDTF attribute family of the functions that use it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum WheelKind {
    /// A wheel of color filters (`ColorN`).
    Color,
    /// A wheel of gobos (`GoboN`).
    Gobo,
    /// A wheel of prisms (`PrismN`).
    Prism,
    /// An animation wheel (`AnimationWheelN`).
    Animation,
}

impl WheelKind {
    /// Returns the GDTF attribute prefix of the wheel kind.
    fn prefix(self) -> &'static str {
        match self {
            Self::Color => "Color",
            Self::Gobo => "Gobo",
            Self::Prism => "Prism",
            Self::Animation => "AnimationWheel",
        }
    }

    /// Guesses the kind of a wheel the fixture does not define from its name.
    fn from_name(name: &str) -> Self {
        let name = name.to_lowercase();
        if name.contains("color") || name.contains("colour") {
            Self::Color
        } else if name.contains("prism") {
            Self::Prism
        } else {
            Self::Gobo
        }
    }
}

/// The GDTF attribute family and number of every wheel of a fixture, such as `Gobo2`
/// for the fixture's second gobo wheel.
pub(super) struct WheelCatalog<'a> {
    /// Kind, 1-based number within that kind and definition, by wheel name.
    wheels: HashMap<&'a str, (WheelKind, u32, &'a OflWheel)>,
}

impl<'a> WheelCatalog<'a> {
    /// Works out which GDTF family each wheel belongs to, then numbers the wheels of
    /// each family in the order the fixture lists them.
    ///
    /// OFL wheels have no type of their own, only typed slots, so the slots decide:
    ///
    /// - Any `AnimationGoboStart` or `AnimationGoboEnd` slot makes an animation wheel.
    /// - Otherwise the wheel takes the family it has the most slots of among `Color`,
    ///   `Gobo` and `Prism`, so a wheel of seven colors and an open slot is a color
    ///   wheel. A tie goes to gobo, then color.
    /// - A wheel with none of those slots, such as one with only open and frost slots,
    ///   is guessed from its name.
    pub(super) fn new(ofl: &'a OflFixture) -> Self {
        let mut counts: HashMap<WheelKind, u32> = HashMap::new();
        let wheels = ofl
            .wheels()
            .iter()
            .map(|(name, wheel)| {
                let count = |types: &[&str]| {
                    wheel
                        .slots
                        .iter()
                        .filter(|slot| types.contains(&slot.slot_type.as_str()))
                        .count()
                };
                let kind = if count(&["AnimationGoboStart", "AnimationGoboEnd"]) > 0 {
                    WheelKind::Animation
                } else {
                    [
                        (WheelKind::Gobo, count(&["Gobo"])),
                        (WheelKind::Color, count(&["Color"])),
                        (WheelKind::Prism, count(&["Prism"])),
                    ]
                    .into_iter()
                    .filter(|(_, slots)| *slots > 0)
                    .fold(
                        None,
                        |best: Option<(WheelKind, usize)>, candidate| match best {
                            Some(best) if best.1 >= candidate.1 => Some(best),
                            _ => Some(candidate),
                        },
                    )
                    .map_or_else(|| WheelKind::from_name(name), |(kind, _)| kind)
                };
                let number = counts.entry(kind).or_insert(0);
                *number += 1;
                (name.as_str(), (kind, *number, wheel))
            })
            .collect();
        Self { wheels }
    }

    /// Returns the GDTF attribute stem of a wheel, such as `"Gobo1"`. A wheel the
    /// fixture does not define is guessed from its name and numbered 1.
    fn stem(&self, wheel: &str) -> String {
        let (kind, number) = self.wheels.get(wheel).map_or_else(
            || (WheelKind::from_name(wheel), 1),
            |(kind, number, _)| (*kind, *number),
        );
        format!("{}{number}", kind.prefix())
    }

    /// Returns a wheel's slot by 1-based slot number, or `None` when the fixture
    /// does not define the wheel or the slot.
    fn slot(&self, wheel: &str, number: u32) -> Option<&'a OflWheelSlot> {
        let (_, _, wheel) = self.wheels.get(wheel)?;
        wheel
            .slots
            .get(usize::try_from(number).ok()?.checked_sub(1)?)
    }
}

/// The profile functions of one OFL channel and what they say about the parameter.
pub(super) struct ChannelFunctions {
    /// One function per capability, in ascending DMX order.
    pub functions: Vec<ParameterFunction>,
    /// Attribute of the capability covering the most DMX values, or `None` without
    /// capabilities.
    pub attribute: Option<Attribute>,
    /// Whether the channel selects discrete states (wheel slots, presets, effects) that
    /// must not fade.
    pub is_snap: bool,
}

/// Converts every capability of an OFL channel to a profile function at a parameter
/// width of `bytes`.
///
/// The parameter's attribute comes from its wheel slots when it has any, since a
/// wheel channel selects slots even when a scroll or spin range covers more values,
/// and otherwise from the capability covering the most DMX values. `NoFunction`
/// ranges are skipped, so a channel opening with a short "no function" range still
/// reads as what it mostly does.
pub(super) fn channel_functions(
    channel_key: &str,
    channel: &OflChannel,
    bytes: u8,
    wheels: &WheelCatalog<'_>,
) -> ChannelFunctions {
    let resolution = channel.value_resolution();
    let max = scale_dmx_value(u32::MAX, 4, bytes);
    // The capability that starts each function, alongside the function.
    let mut capabilities: Vec<&OflCapability> = Vec::new();
    let mut functions: Vec<ParameterFunction> = Vec::new();
    for capability in channel.capabilities() {
        let (dmx_from, dmx_to) = capability.dmx_range.map_or((0, max), |[start, end]| {
            scale_range(start, end, resolution, bytes)
        });
        let function = convert_capability(channel_key, capability, dmx_from, dmx_to, wheels);
        let set = (capability.capability_type == "WheelSlot").then(|| {
            wheel_slot_set(
                capability,
                function.wheel.as_deref(),
                dmx_from,
                dmx_to,
                wheels,
            )
        });
        let Some(set) = set else {
            capabilities.push(capability);
            functions.push(function);
            continue;
        };
        // Neighbouring slots of one wheel form one function with a set per slot.
        if let (Some(previous), Some(last)) = (capabilities.last(), functions.last_mut())
            && previous.capability_type == "WheelSlot"
            && last.wheel == function.wheel
        {
            last.dmx_to = dmx_to;
            last.sets.push(set);
            continue;
        }
        capabilities.push(capability);
        functions.push(ParameterFunction {
            name: function.wheel.clone().unwrap_or_default(),
            sets: vec![set],
            ..function
        });
    }

    let dominant = capabilities
        .iter()
        .copied()
        .zip(&functions)
        .filter(|(capability, _)| capability.capability_type != "NoFunction")
        .fold(
            None,
            |best: Option<(&OflCapability, &ParameterFunction)>, next| {
                let rank = |(capability, function): (&OflCapability, &ParameterFunction)| {
                    (
                        capability.capability_type == "WheelSlot",
                        function.dmx_to - function.dmx_from,
                    )
                };
                match best {
                    Some(best) if rank(best) >= rank(next) => Some(best),
                    _ => Some(next),
                }
            },
        )
        .or_else(|| capabilities.iter().copied().zip(&functions).next());

    let attribute =
        dominant.map(|(capability, function)| parameter_attribute(capability, &function.attribute));
    let is_snap = dominant.is_some_and(|(capability, _)| {
        matches!(
            capability.capability_type.as_str(),
            "WheelSlot" | "ColorPreset" | "Effect" | "Maintenance"
        )
    });
    ChannelFunctions {
        functions,
        attribute,
        is_snap,
    }
}

/// Scales an inclusive OFL DMX range from `from_bytes` to a `to_bytes`-wide parameter
/// so neighbouring ranges stay contiguous: a widened range starts at its first value's
/// lowest fine step and ends at its last value's highest one.
pub(super) fn scale_range(start: u32, end: u32, from_bytes: u8, to_bytes: u8) -> (u32, u32) {
    if to_bytes <= from_bytes {
        return (
            scale_dmx_value(start, from_bytes, to_bytes),
            scale_dmx_value(end, from_bytes, to_bytes),
        );
    }
    let shift = 8 * u32::from(to_bytes - from_bytes);
    let fine_steps = (1u64 << shift) - 1;
    let start = u64::from(start) << shift;
    let end = (u64::from(end) << shift) | fine_steps;
    let max = u64::from(scale_dmx_value(u32::MAX, 4, to_bytes));
    (start.min(max) as u32, end.min(max) as u32)
}

/// Converts one capability to a profile function over `dmx_from..=dmx_to`.
fn convert_capability(
    channel_key: &str,
    capability: &OflCapability,
    dmx_from: u32,
    dmx_to: u32,
    wheels: &WheelCatalog<'_>,
) -> ParameterFunction {
    let attribute = function_attribute(channel_key, capability, wheels);
    let (physical_from, physical_to, physical_unit) = physical_range(capability, &attribute);
    let optical = OpticalFunction::classify(&attribute, physical_unit, physical_from, physical_to);
    let wheel = is_wheel_capability(capability).then(|| {
        capability
            .wheel_names(channel_key)
            .first()
            .map(|name| name.to_string())
            .unwrap_or_default()
    });
    ParameterFunction {
        name: function_name(capability),
        attribute,
        dmx_from,
        dmx_to,
        physical_from,
        physical_to,
        physical_unit,
        wheel,
        optical,
        ..Default::default()
    }
}

/// Converts a WheelSlot capability over `dmx_from..=dmx_to` to a channel set of
/// `wheel`'s function.
///
/// A whole slot number names the slot, gives its 1-based index and, for a color
/// slot, its filter color (the average of a split slot's colors). Half slots and
/// ranges scrolling across slots have no index.
fn wheel_slot_set(
    capability: &OflCapability,
    wheel: Option<&str>,
    dmx_from: u32,
    dmx_to: u32,
    wheels: &WheelCatalog<'_>,
) -> ParameterFunctionSet {
    let index = capability
        .slot_number
        .filter(|number| number.fract() == 0.0 && *number >= 1.0)
        .map(|number| number as u32);
    let slot = wheel
        .zip(index)
        .and_then(|(wheel, index)| wheels.slot(wheel, index));
    let fallback = || match (
        capability.slot_number,
        capability.slot_number_start,
        capability.slot_number_end,
    ) {
        (Some(number), _, _) => format!("Slot {number}"),
        (None, Some(start), Some(end)) => format!("Slot {start} to {end}"),
        _ => function_name(capability),
    };
    let name = capability
        .comment
        .clone()
        .filter(|comment| !comment.is_empty())
        .or_else(|| slot.and_then(|slot| slot.name.clone()))
        .or_else(|| slot.map(|slot| words(&slot.slot_type)))
        .unwrap_or_else(fallback);
    ParameterFunctionSet {
        name,
        dmx_from,
        dmx_to,
        wheel_slot: index,
        color: slot.and_then(|slot| slot_color(&slot.colors)),
        ..Default::default()
    }
}

/// Returns the filter color of a wheel slot's hex colors, averaging the light of a
/// split slot's colors, or `None` without a readable color.
fn slot_color(colors: &[String]) -> Option<CieColor> {
    let rgb: Vec<[u8; 3]> = colors.iter().filter_map(|hex| parse_hex(hex)).collect();
    if rgb.is_empty() {
        return None;
    }
    // Average in linear light by converting each color and mixing their XYZ.
    let (x, y, z) = rgb
        .iter()
        .map(|[red, green, blue]| CieColor::from_srgb(*red, *green, *blue))
        .map(|color| {
            let y = color.luminance;
            let safe = color.y.max(f32::EPSILON);
            (color.x * y / safe, y, (1.0 - color.x - color.y) * y / safe)
        })
        .fold((0.0, 0.0, 0.0), |sum, xyz| {
            (sum.0 + xyz.0, sum.1 + xyz.1, sum.2 + xyz.2)
        });
    let count = rgb.len() as f32;
    let sum = x + y + z;
    if sum <= f32::EPSILON {
        return Some(CieColor::from_srgb(0, 0, 0));
    }
    Some(CieColor {
        x: x / sum,
        y: y / sum,
        luminance: y / count,
    })
}

/// Parses an OFL hex color such as `"#ff8000"`.
fn parse_hex(hex: &str) -> Option<[u8; 3]> {
    let digits = hex.strip_prefix('#')?;
    if digits.len() != 6 {
        return None;
    }
    let channel = |range: std::ops::Range<usize>| u8::from_str_radix(digits.get(range)?, 16).ok();
    Some([channel(0..2)?, channel(2..4)?, channel(4..6)?])
}

/// Returns whether a capability selects or moves a wheel.
fn is_wheel_capability(capability: &OflCapability) -> bool {
    matches!(
        capability.capability_type.as_str(),
        "WheelSlot" | "WheelShake" | "WheelSlotRotation" | "WheelRotation"
    )
}

/// Returns the GDTF attribute name a capability's function controls, such as
/// `"Shutter1Strobe"` or `"Gobo2PosRotate"`.
///
/// Capability types without a GDTF counterpart (Generic, Speed, Time, Rotation, fog
/// and blade types) keep their OFL type name.
fn function_attribute(
    channel_key: &str,
    capability: &OflCapability,
    wheels: &WheelCatalog<'_>,
) -> String {
    let wheel_stem = || {
        capability
            .wheel_names(channel_key)
            .first()
            .map_or_else(|| wheels.stem(channel_key), |wheel| wheels.stem(wheel))
    };
    let rotates = || capability.entity_range("speed").is_some();
    match capability.capability_type.as_str() {
        "NoFunction" => "NoFeature".to_string(),
        "Intensity" => "Dimmer".to_string(),
        "ColorIntensity" => color_attribute(capability.color.as_deref().unwrap_or_default()),
        "ColorPreset" => "ColorMacro1".to_string(),
        "ColorTemperature" => "CTC".to_string(),
        "ShutterStrobe" => shutter_attribute(capability),
        "StrobeSpeed" => "StrobeRate".to_string(),
        "StrobeDuration" => "StrobeDuration".to_string(),
        "Pan" => "Pan".to_string(),
        "Tilt" => "Tilt".to_string(),
        "PanContinuous" => "PanRotate".to_string(),
        "TiltContinuous" => "TiltRotate".to_string(),
        "PanTiltSpeed" => "PositionMSpeed".to_string(),
        "WheelSlot" => wheel_stem(),
        "WheelShake" => format!("{}SelectShake", wheel_stem()),
        "WheelSlotRotation" if rotates() => format!("{}PosRotate", wheel_stem()),
        "WheelSlotRotation" => format!("{}Pos", wheel_stem()),
        "WheelRotation" if rotates() => format!("{}WheelSpin", wheel_stem()),
        "WheelRotation" => format!("{}WheelIndex", wheel_stem()),
        "Prism" => "Prism1".to_string(),
        "PrismRotation" if rotates() => "Prism1PosRotate".to_string(),
        "PrismRotation" => "Prism1Pos".to_string(),
        "Effect" => "Effects1".to_string(),
        "EffectSpeed" => "Effects1Rate".to_string(),
        "EffectParameter" => "Effects1Adjust1".to_string(),
        "Zoom" | "BeamAngle" => "Zoom".to_string(),
        "Focus" => "Focus1".to_string(),
        "Iris" => "Iris".to_string(),
        "Frost" => "Frost1".to_string(),
        other => other.to_string(),
    }
}

/// Returns the `ColorAdd_*` attribute of an emitter color, matching the names the
/// GDTF importer maps to color attributes.
fn color_attribute(color: &str) -> String {
    let suffix = match color.to_lowercase().as_str() {
        "red" => "R",
        "green" => "G",
        "blue" => "B",
        "cyan" => "C",
        "magenta" => "M",
        "yellow" => "Y",
        "white" => "W",
        "warm white" => "WW",
        "cold white" | "cool white" => "CW",
        "amber" => "Amber",
        "uv" => "UV",
        _ => return format!("ColorAdd_{}", color.replace(' ', "")),
    };
    format!("ColorAdd_{suffix}")
}

/// Returns the GDTF shutter attribute of a ShutterStrobe capability from its shutter
/// effect: `Shutter1` for open and closed, `Shutter1Strobe…` for the strobe kinds,
/// with `Random` added for random timing.
fn shutter_attribute(capability: &OflCapability) -> String {
    let effect = capability.shutter_effect.as_deref().unwrap_or("Strobe");
    if matches!(effect, "Open" | "Closed") {
        return "Shutter1".to_string();
    }
    let random = capability
        .extra
        .get("randomTiming")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let kind = if effect == "Strobe" { "" } else { effect };
    match random {
        true => format!("Shutter1StrobeRandom{kind}"),
        false => format!("Shutter1Strobe{kind}"),
    }
}

/// Returns the parameter attribute a channel gets when `capability` is its main one.
///
/// Emitter colors keep their color attribute and every shutter function reads as the
/// strobe shutter; the rest map like GDTF attributes.
fn parameter_attribute(capability: &OflCapability, function_attribute: &str) -> Attribute {
    match capability.capability_type.as_str() {
        "ColorIntensity" => capability
            .color
            .as_deref()
            .and_then(map_color_to_attribute)
            .unwrap_or(Attribute::Intensity),
        "ShutterStrobe" => Attribute::StrobeShutter,
        _ => map_gdtf_attribute_to_nightfall(&function_attribute).unwrap_or(Attribute::Custom {
            label: function_attribute.to_string(),
        }),
    }
}

/// Returns a capability's physical values at the start and end of its DMX range and
/// their unit.
///
/// Values in a real unit convert to the profile's units (bpm to Hz, rpm to degrees
/// per second, ms to s). Percentages and keywords stay percentages. Without a value,
/// or with ends in different units, the range is a unitless 0 to 1, as GDTF assumes
/// for an unauthored physical range. Pan and Tilt only state degrees, because the
/// visualizer reads their physical values as angles.
fn physical_range(capability: &OflCapability, attribute: &str) -> (f32, f32, PhysicalUnit) {
    const UNAUTHORED: (f32, f32, PhysicalUnit) = (0.0, 1.0, PhysicalUnit::None);
    let Some((start, end)) = entity_properties(&capability.capability_type)
        .iter()
        .find_map(|property| capability.entity_range(property))
    else {
        return UNAUTHORED;
    };
    let (Some((start, start_unit)), Some((end, end_unit))) =
        (physical_value(start), physical_value(end))
    else {
        return UNAUTHORED;
    };
    if start_unit != end_unit
        || (matches!(attribute, "Pan" | "Tilt") && start_unit != PhysicalUnit::Angle)
    {
        return UNAUTHORED;
    }
    (start, end, start_unit)
}

/// Converts an entity value to the profile's unit for its quantity, or `None` for a
/// unit the profile model has no quantity for (lumens, fog volume).
fn physical_value(entity: OflEntity) -> Option<(f32, PhysicalUnit)> {
    let value = entity.value;
    Some(match entity.unit {
        OflUnit::Percent => (value, PhysicalUnit::Percent),
        OflUnit::None => (value, PhysicalUnit::None),
        OflUnit::Hertz => (value, PhysicalUnit::Frequency),
        OflUnit::BeatsPerMinute => (value / 60.0, PhysicalUnit::Frequency),
        OflUnit::RoundsPerMinute => (value * 6.0, PhysicalUnit::AngularSpeed),
        OflUnit::Degrees => (value, PhysicalUnit::Angle),
        OflUnit::Meters => (value, PhysicalUnit::Length),
        OflUnit::Kelvin => (value, PhysicalUnit::Temperature),
        OflUnit::Seconds => (value, PhysicalUnit::Time),
        OflUnit::Milliseconds => (value / 1000.0, PhysicalUnit::Time),
        OflUnit::Lumens | OflUnit::CubicMetersPerMinute => return None,
    })
}

/// Returns a function's display name: the capability's comment, else its shutter
/// effect or type in words with the values it spans, such as "Strobe 1Hz to 20Hz".
fn function_name(capability: &OflCapability) -> String {
    if let Some(comment) = capability.comment.as_deref().filter(|c| !c.is_empty()) {
        return comment.to_string();
    }
    let mut name = match &capability.shutter_effect {
        Some(effect) => words(effect),
        None => words(&capability.capability_type),
    };
    if let Some(color) = &capability.color {
        name = format!("{color} {}", name.to_lowercase());
    }
    if let Some(slot) = capability.slot_number {
        name.push_str(&format!(" {slot}"));
    }
    if let Some(values) = entity_properties(&capability.capability_type)
        .iter()
        .find_map(|property| entity_text(capability, property))
    {
        name.push(' ');
        name.push_str(&values);
    }
    name
}

/// Returns an entity property as written, such as `"90deg"` or `"slow to 20Hz"`.
fn entity_text(capability: &OflCapability, property: &str) -> Option<String> {
    let text = |name: &str| match capability.extra.get(name)? {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        _ => None,
    };
    if let Some(fixed) = text(property) {
        return Some(fixed);
    }
    let start = text(&format!("{property}Start"))?;
    let end = text(&format!("{property}End"))?;
    Some(format!("{start} to {end}"))
}

/// Splits a PascalCase capability type into words, such as "Shutter strobe".
fn words(capability_type: &str) -> String {
    let mut words = String::new();
    for (index, character) in capability_type.chars().enumerate() {
        if index > 0 && character.is_ascii_uppercase() {
            words.push(' ');
            words.push(character.to_ascii_lowercase());
        } else {
            words.push(character);
        }
    }
    words
}
