// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Writes the compiled built-in fixture profiles as GDTF archives.
//!
//! Every mode of a profile becomes a DMX mode of one fixture type. Elements
//! become geometries under a channel-less `Body`, so no element's dimmer
//! masters another's; parameters become DMX channels at the slots the
//! profile's wiring order gives them, and virtual dimmers become `Multiply`
//! relations. Parameters without functions get one linear function, since a
//! GDTF channel always has one.

use nightfall_dmx::prelude::{Attribute, ParameterUnit};
use nightfall_fixture_model::prelude::*;
use nightfall_fixtures::library::catalog::BuiltinFixtureProfile;
use nightfall_fixtures::prelude::*;

use super::{ChannelSetSpec, ChannelSpec, FunctionSpec, GdtfBuilder, GeometryKind, GeometrySpec};
use super::{IDENTITY, ModeSpec};

/// Name of the root geometry every element geometry hangs from.
const ROOT_GEOMETRY: &str = "Body";

/// Fixture ID given to the fixtures instantiated for export; it is not written.
const EXPORT_FIXTURE_ID: u32 = 1;

/// Builds a GDTF archive holding every mode of `profile`.
///
/// Panics when the profile cannot be instantiated in one of its own modes.
pub fn builtin_profile_gdtf(profile: &BuiltinFixtureProfile) -> GdtfBuilder {
    let fixtures: Vec<Fixture> = profile
        .mode_names()
        .iter()
        .map(|mode| {
            profile
                .create_fixture(EXPORT_FIXTURE_ID, mode)
                .unwrap_or_else(|| panic!("{} offers mode {mode}", profile.model))
        })
        .collect();
    let mut export = Export::default();
    let modes: Vec<ModeSpec> = fixtures
        .iter()
        .map(|fixture| export.mode(fixture))
        .collect();

    let mut builder = GdtfBuilder::new(profile.make, profile.model)
        .description(&format!("Nightfall built-in {}", profile.model))
        .fixture_type_id(
            &uuid::Uuid::new_v5(
                &uuid::Uuid::NAMESPACE_OID,
                format!("nightfall-builtin:{}:{}", profile.make, profile.model).as_bytes(),
            )
            .to_string(),
        )
        .revision(profile.asset_etag)
        .geometry(export.root_geometry(&fixtures));
    for (attribute, unit) in &export.units {
        builder = builder.attribute_unit(attribute, unit);
    }
    for (name, color) in &export.emitters {
        builder = builder.emitter(name, *color);
    }
    for (name, points) in &export.profiles {
        builder = builder.dmx_profile(name, points);
    }
    for mode in modes {
        builder = builder.mode(mode);
    }
    builder
}

/// Definitions shared by the modes of one exported fixture type.
#[derive(Default)]
struct Export {
    /// GDTF physical unit of each attribute the functions use.
    units: Vec<(String, String)>,
    /// Emitters by name, with their CIE `x, y, Y` color.
    emitters: Vec<(String, [f64; 3])>,
    /// DMX profiles by name, as `[DMXPercentage, CFC0, CFC1, CFC2, CFC3]` points.
    profiles: Vec<(String, Vec<[f64; 5]>)>,
}

impl Export {
    /// Converts one mode, wiring its parameters in the order the hardware reads them.
    fn mode(&mut self, fixture: &Fixture) -> ModeSpec {
        let slots = wired_slots(fixture);
        let mut mode = ModeSpec::new(&fixture.mode, ROOT_GEOMETRY);
        for (element_index, element) in fixture.elements.iter().enumerate() {
            for (parameter_index, parameter) in element.parameters.iter().enumerate() {
                let channel = self.channel(
                    &element.label,
                    parameter,
                    &slots[element_index][parameter_index],
                );
                for (function, spec) in parameter.functions.iter().zip(&channel.functions) {
                    for relation in &function.relations {
                        mode = mode.relation(
                            &master_channel(fixture, &relation.master),
                            &format!(
                                "{}_{}.{}.{}",
                                element.label, channel.attribute, channel.attribute, spec.name
                            ),
                            match relation.kind {
                                RelationKind::Multiply => "Multiply",
                                RelationKind::Override => "Override",
                            },
                        );
                    }
                }
                mode = mode.channel(channel);
            }
        }
        mode
    }

    /// Converts a parameter to a DMX channel of geometry `label` at `slots`.
    fn channel(
        &mut self,
        label: &str,
        parameter: &ParameterMetadata,
        slots: &Option<Vec<i32>>,
    ) -> ChannelSpec {
        let attribute = gdtf_attribute(parameter);
        let mut channel = match slots {
            Some(offsets) => ChannelSpec::new(label, &attribute, offsets),
            None => ChannelSpec::virtual_channel(label, &attribute),
        };
        channel.highlight = parameter.highlight_dmx;
        channel.snap = parameter.is_snap;
        let functions = if parameter.functions.is_empty() {
            vec![linear_function(parameter, &attribute)]
        } else {
            parameter.functions.clone()
        };
        for function in &functions {
            let mut spec = FunctionSpec::new(&function.attribute)
                .named(&function.name)
                .from_dmx(function.dmx_from)
                .physical(
                    f64::from(function.physical_from),
                    f64::from(function.physical_to),
                );
            let default = parameter
                .default_dmx
                .filter(|value| (function.dmx_from..=function.dmx_to).contains(value))
                .unwrap_or(function.dmx_from);
            spec = spec.default_dmx(default);
            self.unit(&function.attribute, function.physical_unit);
            if let Some(color) = function.emitter_color {
                spec = spec.emitter(&self.emitter(&function.attribute, color));
            }
            if !function.profile.is_empty() {
                spec = spec.dmx_profile(&self.profile(&function.profile));
            }
            spec.sets = function
                .sets
                .iter()
                .map(|set| ChannelSetSpec {
                    name: set.name.clone(),
                    dmx_from: set.dmx_from,
                    wheel_slot_index: set.wheel_slot.map(|slot| slot as i32),
                    physical: set
                        .physical_from
                        .zip(set.physical_to)
                        .map(|(from, to)| (f64::from(from), f64::from(to))),
                })
                .collect();
            channel = channel.function(spec);
        }
        channel
    }

    /// Records the GDTF unit of `attribute`, keeping the first unit seen.
    fn unit(&mut self, attribute: &str, unit: PhysicalUnit) {
        if self.units.iter().all(|(known, _)| known != attribute) {
            self.units
                .push((attribute.to_string(), gdtf_unit(unit).to_string()));
        }
    }

    /// Returns the name of the emitter with `color`, adding it named after the attribute that
    /// first uses it.
    fn emitter(&mut self, attribute: &str, color: CieColor) -> String {
        let color = [
            f64::from(color.x),
            f64::from(color.y),
            f64::from(color.luminance),
        ];
        if let Some((name, _)) = self.emitters.iter().find(|(_, known)| *known == color) {
            return name.clone();
        }
        let base = attribute.strip_prefix("ColorAdd_").unwrap_or(attribute);
        let name = if self.emitters.iter().any(|(name, _)| name == base) {
            format!("{base} {}", self.emitters.len() + 1)
        } else {
            base.to_string()
        };
        self.emitters.push((name.clone(), color));
        name
    }

    /// Returns the name of the DMX profile with `points`, adding it when new.
    fn profile(&mut self, points: &[ProfilePoint]) -> String {
        let points: Vec<[f64; 5]> = points
            .iter()
            .map(|point| {
                [
                    f64::from(point.dmx_percent),
                    f64::from(point.cfc0),
                    f64::from(point.cfc1),
                    f64::from(point.cfc2),
                    f64::from(point.cfc3),
                ]
            })
            .collect();
        if let Some((name, _)) = self.profiles.iter().find(|(_, known)| *known == points) {
            return name.clone();
        }
        let name = format!("Curve {}", self.profiles.len() + 1);
        self.profiles.push((name.clone(), points));
        name
    }

    /// Builds `Body` with one geometry per element label of any mode, in first-seen order.
    ///
    /// Elements that emit light become beams carrying the fixture's photometry when it has
    /// any; the rest are plain geometries.
    fn root_geometry(&self, fixtures: &[Fixture]) -> GeometrySpec {
        let mut root = GeometrySpec::generic(ROOT_GEOMETRY);
        let mut seen: Vec<&str> = Vec::new();
        for fixture in fixtures {
            for element in &fixture.elements {
                if seen.contains(&element.label.as_str()) {
                    continue;
                }
                seen.push(&element.label);
                let emits = element.parameters.iter().any(|parameter| {
                    parameter
                        .functions
                        .iter()
                        .any(|function| function.emitter_color.is_some())
                        || parameter.attribute == Attribute::Intensity
                });
                let child = match fixture.physical.as_ref().filter(|_| emits) {
                    Some(physical) => GeometrySpec {
                        name: element.label.clone(),
                        kind: GeometryKind::Beam {
                            beam_type: gdtf_beam_type(physical.beam_type).to_string(),
                            beam_angle: f64::from(physical.beam_angle),
                            field_angle: f64::from(physical.field_angle),
                            luminous_flux: f64::from(physical.lumens),
                            color_temperature: f64::from(
                                physical.color_temperature.unwrap_or_default(),
                            ),
                        },
                        model: None,
                        position: IDENTITY,
                        children: Vec::new(),
                    },
                    None => GeometrySpec::generic(&element.label),
                };
                root = root.child(child);
            }
        }
        root
    }
}

/// Returns each parameter's 1-based slots in the profile's wiring order, `None` for virtual
/// parameters.
fn wired_slots(fixture: &Fixture) -> Vec<Vec<Option<Vec<i32>>>> {
    let order: Vec<usize> = fixture
        .layout
        .and_then(FixtureLayout::dmx_element_order)
        .map(|order| order.iter().map(|id| *id as usize - 1).collect())
        .unwrap_or_else(|| (0..fixture.elements.len()).collect());
    let mut slots: Vec<Vec<Option<Vec<i32>>>> = fixture
        .elements
        .iter()
        .map(|element| vec![None; element.parameters.len()])
        .collect();
    let layout = WireLayout::new(order.iter().flat_map(|element| {
        fixture.elements[*element]
            .parameters
            .iter()
            .enumerate()
            .map(move |(parameter, metadata)| ((*element, parameter), metadata))
    }));
    for placed in layout.parameters {
        let (element, parameter) = placed.target;
        slots[element][parameter] = Some(
            placed
                .slots
                .iter()
                .map(|slot| i32::from(*slot) + 1)
                .collect(),
        );
    }
    slots
}

/// Returns the DMX channel name of the parameter `master` refers to.
fn master_channel(fixture: &Fixture, master: &ElementParameterRef) -> String {
    let element = &fixture.elements[master.element as usize];
    let parameter = element
        .parameters
        .iter()
        .find(|parameter| parameter.attribute == master.attribute)
        .unwrap_or_else(|| panic!("{} has no {:?}", element.label, master.attribute));
    format!("{}_{}", element.label, gdtf_attribute(parameter))
}

/// Returns the GDTF attribute of a parameter's logical channel.
///
/// The first function names it when there is one, since it was imported from that attribute;
/// otherwise the parameter's attribute maps to the GDTF name the importer reads back to it.
fn gdtf_attribute(parameter: &ParameterMetadata) -> String {
    let name = match &parameter.attribute {
        Attribute::Intensity => "Dimmer",
        Attribute::Red => "ColorAdd_R",
        Attribute::Green => "ColorAdd_G",
        Attribute::Blue => "ColorAdd_B",
        Attribute::White => "ColorAdd_W",
        Attribute::Amber => "ColorAdd_Amber",
        Attribute::Cyan => "ColorAdd_C",
        Attribute::Magenta => "ColorAdd_M",
        Attribute::Yellow => "ColorAdd_Y",
        Attribute::UV => "ColorAdd_UV",
        Attribute::Pan => "Pan",
        Attribute::Tilt => "Tilt",
        Attribute::Zoom => "Zoom",
        Attribute::Focus => "Focus1",
        Attribute::Gobo => "Gobo1",
        Attribute::GoboRot => "Gobo1Rot",
        Attribute::Prism => "Prism1",
        Attribute::Frost => "Frost1",
        Attribute::StrobeShutter => "Shutter1",
        Attribute::StrobeRate => "StrobeRate",
        Attribute::Custom { label } => label,
        other => panic!("No GDTF attribute for {other:?}"),
    };
    match parameter.functions.first() {
        Some(function) if parameter.attribute != Attribute::StrobeShutter => {
            function.attribute.clone()
        }
        _ => name.to_string(),
    }
}

/// Builds the single linear function a parameter without functions has implicitly.
///
/// Pan and tilt in degrees span their angular range, so the importer reads the same range
/// back; other parameters span GDTF's default 0 to 1.
fn linear_function(parameter: &ParameterMetadata, attribute: &str) -> ParameterFunction {
    let angular = matches!(parameter.attribute, Attribute::Pan | Attribute::Tilt)
        && parameter.native_unit == ParameterUnit::Degrees;
    let (physical_from, physical_to, physical_unit) = if angular {
        (parameter.min, parameter.max, PhysicalUnit::Angle)
    } else {
        (0.0, 1.0, PhysicalUnit::None)
    };
    ParameterFunction {
        name: attribute.to_string(),
        attribute: attribute.to_string(),
        dmx_from: 0,
        dmx_to: parameter.resolution.dmx_max(),
        physical_from,
        physical_to,
        physical_unit,
        optical: OpticalFunction::classify(attribute, physical_unit, physical_from, physical_to),
        ..Default::default()
    }
}

/// Returns the GDTF name of a physical unit.
fn gdtf_unit(unit: PhysicalUnit) -> &'static str {
    match unit {
        PhysicalUnit::None => "None",
        PhysicalUnit::Percent => "Percent",
        PhysicalUnit::Length => "Length",
        PhysicalUnit::Mass => "Mass",
        PhysicalUnit::Time => "Time",
        PhysicalUnit::Temperature => "Temperature",
        PhysicalUnit::LuminousIntensity => "LuminousIntensity",
        PhysicalUnit::Angle => "Angle",
        PhysicalUnit::Force => "Force",
        PhysicalUnit::Frequency => "Frequency",
        PhysicalUnit::Current => "Current",
        PhysicalUnit::Voltage => "Voltage",
        PhysicalUnit::Power => "Power",
        PhysicalUnit::Energy => "Energy",
        PhysicalUnit::Area => "Area",
        PhysicalUnit::Volume => "Volume",
        PhysicalUnit::Speed => "Speed",
        PhysicalUnit::Acceleration => "Acceleration",
        PhysicalUnit::AngularSpeed => "AngularSpeed",
        PhysicalUnit::AngularAcceleration => "AngularAccc",
        PhysicalUnit::WaveLength => "WaveLength",
        PhysicalUnit::ColorComponent => "ColorComponent",
    }
}

/// Returns the GDTF `BeamType` of a beam style.
fn gdtf_beam_type(beam_type: BeamType) -> &'static str {
    match beam_type {
        BeamType::Spot => "Spot",
        BeamType::Wash => "Wash",
        BeamType::Fresnel => "Fresnel",
        BeamType::Pc => "PC",
        BeamType::Rectangle => "Rectangle",
        BeamType::Glow => "Glow",
    }
}

#[cfg(test)]
mod tests {
    use nightfall_fixtures::library::catalog::builtin_fixture_profiles;

    use super::*;
    use crate::converters::gdtf::convert_gdtf_mode;

    /// Returns `fixture` as the GDTF importer is expected to read it back from its export.
    ///
    /// Sequential slots become the explicit slots the wiring order gives them, function-less
    /// parameters gain their implicit linear function, a missing default becomes the first
    /// function's start, and merge strategies follow the importer's attribute rules.
    fn as_imported(fixture: &Fixture) -> Vec<FixtureElement> {
        let slots = wired_slots(fixture);
        let mut elements = fixture.elements.clone();
        for (element_index, element) in elements.iter_mut().enumerate() {
            for (parameter_index, parameter) in element.parameters.iter_mut().enumerate() {
                if let Some(offsets) = &slots[element_index][parameter_index] {
                    parameter.dmx_slots = DmxSlots::Explicit {
                        dmx_break: 1,
                        offsets: offsets.iter().map(|slot| *slot as u16).collect(),
                    };
                }
                if parameter.functions.is_empty() {
                    let attribute = gdtf_attribute(parameter);
                    parameter.functions = vec![linear_function(parameter, &attribute)];
                }
                if parameter.default_dmx.is_none() {
                    parameter.default_dmx = Some(parameter.functions[0].dmx_from);
                }
                parameter.merge_type = match parameter.attribute {
                    Attribute::Intensity => MergeStrategy::HTP,
                    _ => MergeStrategy::LTP,
                };
            }
        }
        elements
    }

    /// Every mode of every built-in profile reads back from its GDTF export as the same
    /// elements, parameters, functions, wiring and photometry.
    #[test]
    fn builtin_profiles_round_trip_through_gdtf() {
        let dir = tempfile::tempdir().expect("temp dir");
        for profile in builtin_fixture_profiles() {
            let builder = builtin_profile_gdtf(profile);
            let metadata = builder.write_metadata(dir.path());
            let mut archive = builder.parse();
            for mode in profile.mode_names() {
                let original = profile.create_fixture(EXPORT_FIXTURE_ID, &mode).unwrap();
                let converted =
                    convert_gdtf_mode(&mut archive, &metadata, &mode, EXPORT_FIXTURE_ID)
                        .unwrap_or_else(|error| panic!("{} {mode}: {error}", profile.model));
                assert!(
                    converted.diagnostics.is_empty(),
                    "{} {mode}: {:?}",
                    profile.model,
                    converted.diagnostics
                );
                let expected = as_imported(&original);
                assert_eq!(
                    converted.fixture.elements.len(),
                    expected.len(),
                    "{} {mode}: element count",
                    profile.model
                );
                for (imported, expected) in converted.fixture.elements.iter().zip(&expected) {
                    assert_eq!(imported.label, expected.label, "{} {mode}", profile.model);
                    for (index, (imported, expected)) in imported
                        .parameters
                        .iter()
                        .zip(&expected.parameters)
                        .enumerate()
                    {
                        assert_eq!(
                            imported,
                            expected,
                            "{} {mode}: {} parameter {index}",
                            profile.model,
                            expected_label(&converted.fixture, imported)
                        );
                    }
                    assert_eq!(
                        imported.parameters.len(),
                        expected.parameters.len(),
                        "{} {mode}: {} parameter count",
                        profile.model,
                        imported.label
                    );
                }
                assert_eq!(
                    converted.fixture.physical, original.physical,
                    "{} {mode}: photometry",
                    profile.model
                );
            }
        }
    }

    /// Returns the label of the element holding `parameter`, for assertion messages.
    fn expected_label<'a>(fixture: &'a Fixture, parameter: &ParameterMetadata) -> &'a str {
        fixture
            .elements
            .iter()
            .find(|element| {
                element
                    .parameters
                    .iter()
                    .any(|candidate| std::ptr::eq(candidate, parameter))
            })
            .map_or("?", |element| element.label.as_str())
    }
}
