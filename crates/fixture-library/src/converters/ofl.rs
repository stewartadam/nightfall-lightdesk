// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! OFL to Fixture conversion

use std::collections::{BTreeMap, HashMap, HashSet};

use nightfall::prelude::Identifiers;
use nightfall_dmx::prelude::*;
use nightfall_fixture_model::prelude::*;
use nightfall_fixtures::prelude::*;
use open_fixture_library::schema::OflPrecedence;
use open_fixture_library::{
    OflCapabilityType, OflChannel, OflFixture, OflMatrix, OflMode, scale_dmx_value,
};
use uuid::Uuid;

use crate::converters::ofl_functions::{
    ChannelFunctions, WheelCatalog, channel_functions, scale_range,
};
use crate::converters::{apply_position_physical_range, default_merge_strategy};
use crate::{FixtureLibraryError, Result};

/// Convert an OFL fixture to a nightfall Fixture.
///
/// OFL format does not include geometry data, so the returned geometry is `None`.
pub fn convert_ofl_to_fixture(
    ofl: &open_fixture_library::OflFixture,
    mode_name: &str,
    id: u32,
) -> Result<(Fixture, Option<FixtureGeometry>)> {
    // Find the requested mode
    let mode = ofl
        .modes()
        .iter()
        .find(|m| m.name == mode_name)
        .ok_or_else(|| FixtureLibraryError::ModeNotFound {
            make: ofl.manufacturer().to_string(),
            model: ofl.name().to_string(),
            mode: mode_name.to_string(),
        })?;

    // Extract manufacturer and model
    let make = ofl.manufacturer().to_string();
    let model = ofl.name().to_string();

    // Convert OFL channels to Elements
    let elements = convert_mode_channels(ofl, mode);

    // Extract physical properties
    let physical = Some(extract_physical_properties(ofl, mode));

    let fixture = Fixture {
        identifiers: Identifiers {
            id,
            uid: Uuid::new_v4(),
            ..Default::default()
        },
        make,
        model,
        mode: mode_name.to_string(),
        elements,
        physical,
        placement: FixturePlacement::default(),
        layout: None,
        library_asset_etag: None,
        rig_source: None,
    };

    // OFL doesn't have geometry data
    Ok((fixture, None))
}

/// The element an OFL channel belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ElementSlot {
    /// Fixture-wide channels: "Main" for plain fixtures, "Master" for matrix fixtures.
    Shared,
    /// The matrix pixel at this index in [`OflMatrix::pixels`] order.
    Pixel(usize),
    /// The matrix pixel group at this index in definition order.
    Group(usize),
}

/// One byte of a parameter, as named by a key in a mode's channel list.
#[derive(Debug, Clone)]
struct ChannelByte<'a> {
    /// Key of the parameter's coarse channel, which identifies the parameter.
    coarse_key: String,
    /// Byte index: 0 for the coarse channel, 1 and up for `fineChannelAliases`.
    byte: usize,
    element: ElementSlot,
    /// The available or template channel the byte belongs to.
    channel: &'a OflChannel,
}

/// A parameter collected while walking a mode's channel list.
#[derive(Debug)]
struct ModeParameter<'a> {
    coarse_key: String,
    element: ElementSlot,
    channel: &'a OflChannel,
    /// 1-based footprint slot of each byte, indexed by byte, filled as the mode names them.
    offsets: Vec<Option<u16>>,
}

/// Indexes every channel key a mode may name: coarse channels and their fine aliases,
/// template channels instantiated for every matrix pixel and pixel group, and
/// switching channel aliases.
///
/// A switching channel alias stands for whichever channel its trigger channel selects;
/// it resolves to the channel selected while the trigger rests at its default value,
/// as its own parameter so it never merges with that channel's own slot.
fn channel_byte_index(ofl: &OflFixture) -> ChannelIndex<'_> {
    let mut index = HashMap::new();
    // (alias, target channel key) of every switching channel alias.
    let mut switches: Vec<(String, String)> = Vec::new();
    let mut switching: HashMap<String, SwitchingAlias> = HashMap::new();

    for (key, channel) in ofl.available_channels() {
        index_channel(
            &mut index,
            &mut switches,
            &mut switching,
            None,
            key,
            ElementSlot::Shared,
            channel,
        );
    }

    if let Some(matrix) = ofl.matrix() {
        let pixels = matrix
            .pixels()
            .into_iter()
            .enumerate()
            .map(|(index, pixel)| (pixel.key, ElementSlot::Pixel(index)));
        let groups = matrix
            .pixel_groups()
            .into_iter()
            .enumerate()
            .map(|(index, (group_key, _))| (group_key, ElementSlot::Group(index)));
        for (pixel_key, element) in pixels.chain(groups) {
            for (template_key, template) in ofl.template_channels() {
                index_channel(
                    &mut index,
                    &mut switches,
                    &mut switching,
                    Some(&pixel_key),
                    template_key,
                    element,
                    template,
                );
            }
        }
    }

    // A switching alias of a coarse channel becomes its own parameter. A switching
    // alias of a fine channel stays a byte of that fine channel's coarse parameter;
    // `collect_mode_parameters` moves it to a switching alias when the mode lists
    // the coarse channel only through one.
    switches.sort();
    let mut aliases_by_target: HashMap<String, Vec<String>> = HashMap::new();
    for (alias, target) in &switches {
        let Some(target_byte) = index.get(target).cloned() else {
            continue;
        };
        let coarse_key = if target_byte.byte == 0 {
            aliases_by_target
                .entry(target.clone())
                .or_default()
                .push(alias.clone());
            alias.clone()
        } else {
            target_byte.coarse_key.clone()
        };
        let switched = ChannelByte {
            coarse_key,
            ..target_byte
        };
        index.entry(alias.clone()).or_insert(switched);
    }

    ChannelIndex {
        bytes: index,
        aliases_by_target,
        switching,
    }
}

/// Every channel key a fixture's modes may name, with the switching aliases of each
/// switched coarse channel.
struct ChannelIndex<'a> {
    /// The parameter byte each channel key drives.
    bytes: HashMap<String, ChannelByte<'a>>,
    /// The switching aliases that select each coarse channel by default.
    aliases_by_target: HashMap<String, Vec<String>>,
    /// What each switching alias drives, by alias key.
    switching: HashMap<String, SwitchingAlias>,
}

/// A switching channel alias: the trigger channel whose value picks what the alias's
/// slot drives, and the channel each trigger range picks.
#[derive(Debug)]
struct SwitchingAlias {
    /// Key of the trigger channel.
    trigger_key: String,
    /// Width, in bytes, the trigger's capability ranges are written in.
    trigger_bytes: u8,
    /// Each trigger DMX range with the key of the channel it selects, or `None` when
    /// the slot is unused in that range.
    options: Vec<([u32; 2], Option<String>)>,
}

/// Adds one channel's coarse key and fine aliases to `index`, records its switching
/// channel aliases in `switches` with the channel each selects by default, and in
/// `switching` with the channel each of its capability ranges selects.
///
/// For a template channel, `pixel_key` replaces `$pixelKey` in every key it names.
fn index_channel<'a>(
    index: &mut HashMap<String, ChannelByte<'a>>,
    switches: &mut Vec<(String, String)>,
    switching: &mut HashMap<String, SwitchingAlias>,
    pixel_key: Option<&str>,
    coarse_template: &str,
    element: ElementSlot,
    channel: &'a OflChannel,
) {
    let key_for = |template: &str| match pixel_key {
        Some(pixel_key) => template.replace("$pixelKey", pixel_key),
        None => template.to_string(),
    };
    let coarse_key = key_for(coarse_template);
    for (byte, alias) in channel.fine_channel_aliases.iter().enumerate() {
        index.insert(
            key_for(alias),
            ChannelByte {
                coarse_key: coarse_key.clone(),
                byte: byte + 1,
                element,
                channel,
            },
        );
    }
    for alias in channel
        .capabilities()
        .iter()
        .flat_map(|capability| capability.switch_channels.keys())
    {
        // The slot stays controllable when the default selects no channel: fall back
        // to the first channel the alias can switch to.
        let target = channel.default_switch_target(alias).flatten().or_else(|| {
            channel
                .capabilities()
                .iter()
                .find_map(|capability| capability.switch_channels.get(alias)?.as_deref())
        });
        if let Some(target) = target {
            switches.push((key_for(alias), key_for(target)));
        }
    }
    let trigger_bytes = channel.value_resolution();
    let full_range = [0, scale_dmx_value(u32::MAX, 4, trigger_bytes)];
    for capability in channel.capabilities() {
        for (alias, target) in &capability.switch_channels {
            let alias = switching
                .entry(key_for(alias))
                .or_insert_with(|| SwitchingAlias {
                    trigger_key: coarse_key.clone(),
                    trigger_bytes,
                    options: Vec::new(),
                });
            alias.options.push((
                capability.dmx_range.unwrap_or(full_range),
                target.as_deref().map(key_for),
            ));
        }
    }
    // The range holding the trigger's default comes first, so a slot read without the
    // trigger's value drives the channel the trigger selects at rest.
    let resting = channel
        .default_value
        .as_ref()
        .and_then(|value| value.at_resolution(trigger_bytes))
        .unwrap_or(0);
    for alias in switching
        .values_mut()
        .filter(|alias| alias.trigger_key == coarse_key)
    {
        alias
            .options
            .sort_by_key(|([start, end], _)| !(*start..=*end).contains(&resting));
    }
    index.insert(
        coarse_key.clone(),
        ChannelByte {
            coarse_key,
            byte: 0,
            element,
            channel,
        },
    );
}

/// Walks a mode's resolved channel list by position and collects each parameter with
/// the footprint slot of every byte the mode names.
///
/// Positions matter on the wire: a `null` entry, an unknown key or a fine alias all
/// occupy a DMX slot, so every parameter gets explicit 1-based offsets taken from its
/// position in the list instead of being packed after the previous parameter.
fn collect_mode_parameters<'a>(
    ofl: &OflFixture,
    mode: &OflMode,
    index: &ChannelIndex<'a>,
) -> Vec<ModeParameter<'a>> {
    let keys = ofl.mode_channel_keys(mode);
    let listed: HashSet<&str> = keys.iter().flatten().map(String::as_str).collect();
    let mut parameters: Vec<ModeParameter<'a>> = Vec::new();
    let mut parameter_by_coarse_key = HashMap::new();

    for (position, key) in keys.iter().enumerate() {
        let Some(channel) = key.as_ref().and_then(|key| index.bytes.get(key)) else {
            continue;
        };
        let Ok(slot) = u16::try_from(position + 1) else {
            continue;
        };
        // A fine alias whose coarse channel the mode only lists through a switching
        // alias widens that switching parameter.
        let switched_coarse_key = (channel.byte > 0
            && !listed.contains(channel.coarse_key.as_str()))
        .then(|| index.aliases_by_target.get(&channel.coarse_key))
        .flatten()
        .and_then(|aliases| aliases.iter().find(|alias| listed.contains(alias.as_str())));
        let coarse_key = switched_coarse_key.unwrap_or(&channel.coarse_key);
        let parameter_index = *parameter_by_coarse_key
            .entry(coarse_key.clone())
            .or_insert_with(|| {
                parameters.push(ModeParameter {
                    coarse_key: coarse_key.clone(),
                    element: channel.element,
                    channel: channel.channel,
                    offsets: Vec::new(),
                });
                parameters.len() - 1
            });
        let parameter = &mut parameters[parameter_index];
        if parameter.offsets.len() <= channel.byte {
            parameter.offsets.resize(channel.byte + 1, None);
        }
        parameter.offsets[channel.byte].get_or_insert(slot);
    }

    parameters
}

/// Returns the parameter resolution for a number of DMX bytes.
fn resolution_for_width(width: usize) -> Option<DmxValueResolution> {
    match width {
        1 => Some(DmxValueResolution::Coarse),
        2 => Some(DmxValueResolution::Fine),
        3 => Some(DmxValueResolution::UltraFine),
        4 => Some(DmxValueResolution::Uber),
        _ => None,
    }
}

/// Converts the channels of an OFL mode to fixture elements.
///
/// Plain fixtures get one "Main" element. Matrix fixtures get a "Master" element for
/// fixture-wide channels, then one element per pixel and per pixel group that the mode
/// uses. Each parameter keeps the DMX slots its channels occupy in the mode, and a
/// parameter whose mode also lists its fine aliases is widened to 16, 24 or 32 bits.
/// A switching channel alias drives the functions of every channel its trigger can
/// select, each under a mode master condition on the trigger.
fn convert_mode_channels(ofl: &OflFixture, mode: &OflMode) -> Vec<FixtureElement> {
    let mut by_element: BTreeMap<ElementSlot, Vec<(u16, bool, ParameterMetadata)>> =
        BTreeMap::new();
    let wheels = WheelCatalog::new(ofl);
    let index = channel_byte_index(ofl);
    // Element, position in the element and width of every converted parameter, by
    // coarse key.
    let mut converted: HashMap<String, (ElementSlot, usize, u8)> = HashMap::new();
    // Switching parameters to link once their triggers exist: element, position in
    // the element, width and alias.
    let mut switched: Vec<(ElementSlot, usize, u8, &SwitchingAlias)> = Vec::new();

    for parameter in collect_mode_parameters(ofl, mode, &index) {
        // Only bytes named contiguously from the coarse channel are usable: a
        // fine alias without its coarse channel cannot be driven on its own. Widths
        // beyond 32 bits keep their four most significant bytes.
        let offsets: Vec<u16> = parameter
            .offsets
            .iter()
            .map_while(|slot| *slot)
            .take(4)
            .collect();
        let Some(resolution) = resolution_for_width(offsets.len()) else {
            continue;
        };
        let coarse_slot = offsets[0];
        let bytes = offsets.len() as u8;
        let colorless = is_colorless_color_intensity(parameter.channel);
        if let Some(metadata) = convert_channel_to_parameter(
            &parameter.coarse_key,
            parameter.channel,
            resolution,
            bytes,
            DmxSlots::Explicit {
                dmx_break: 1,
                offsets,
            },
            &wheels,
        ) {
            let parameters = by_element.entry(parameter.element).or_default();
            converted.insert(
                parameter.coarse_key.clone(),
                (parameter.element, parameters.len(), bytes),
            );
            if let Some(alias) = index.switching.get(&parameter.coarse_key) {
                switched.push((parameter.element, parameters.len(), bytes, alias));
            }
            parameters.push((coarse_slot, colorless, metadata));
        }
    }

    for (element, position, bytes, alias) in switched {
        let Some(&(trigger_element, trigger_position, trigger_bytes)) =
            converted.get(&alias.trigger_key)
        else {
            continue;
        };
        let Some(master) = trigger_reference(&by_element, trigger_element, trigger_position) else {
            continue;
        };
        let functions = switched_functions(&index, &wheels, alias, master, bytes, trigger_bytes);
        if let Some((_, _, metadata)) = by_element
            .get_mut(&element)
            .and_then(|parameters| parameters.get_mut(position))
        {
            metadata.functions = functions;
        }
    }

    let pixel_labels = ofl.matrix().map(pixel_labels).unwrap_or_default();
    let group_keys: Vec<String> = ofl
        .matrix()
        .map(|matrix| matrix.pixel_groups.keys().cloned().collect())
        .unwrap_or_default();
    by_element
        .into_iter()
        .map(|(element, mut parameters)| {
            parameters.sort_by_key(|(slot, _, _)| *slot);
            rename_extra_dimmers(&mut parameters);
            let label = match element {
                ElementSlot::Shared if ofl.matrix().is_some() => "Master".to_string(),
                ElementSlot::Shared => "Main".to_string(),
                ElementSlot::Pixel(pixel) => pixel_labels[pixel].clone(),
                ElementSlot::Group(group) => group_keys[group].clone(),
            };
            FixtureElement {
                label,
                parameters: parameters
                    .into_iter()
                    .map(|(_, _, parameter)| parameter)
                    .collect(),
            }
        })
        .collect()
}

/// Returns true when an OFL channel's first capability is a `ColorIntensity` with no color,
/// which imports as a dimmer.
fn is_colorless_color_intensity(channel: &OflChannel) -> bool {
    channel.capabilities().first().is_some_and(|capability| {
        capability.capability_type == OflCapabilityType::ColorIntensity
            && capability.color.is_none()
    })
}

/// Renames colorless color intensity channels to a custom "Color Intensity" attribute when
/// their element also has a real `Intensity` channel, so an element never has two dimmers
/// under one name. Each parameter is paired with whether it is a colorless color intensity.
fn rename_extra_dimmers(parameters: &mut [(u16, bool, ParameterMetadata)]) {
    let has_real_dimmer = parameters
        .iter()
        .any(|(_, colorless, parameter)| !colorless && parameter.attribute == Attribute::Intensity);
    if !has_real_dimmer {
        return;
    }
    let color_intensity = Attribute::Custom {
        label: "Color Intensity".to_string(),
    };
    for (_, colorless, parameter) in parameters.iter_mut() {
        if *colorless && parameter.attribute == Attribute::Intensity {
            parameter.native_unit = color_intensity.native_unit();
            parameter.value_polarity = color_intensity.value_polarity();
            parameter.attribute = color_intensity.clone();
        }
    }
}

/// Returns the reference by which a switching parameter names its trigger: the
/// trigger's element index and attribute.
///
/// References find a parameter by attribute within its element, so this returns
/// `None`, leaving the switching parameter unlinked, when another parameter of the
/// element shares the trigger's attribute, as well as when the trigger is not in
/// `by_element`.
fn trigger_reference(
    by_element: &BTreeMap<ElementSlot, Vec<(u16, bool, ParameterMetadata)>>,
    element: ElementSlot,
    position: usize,
) -> Option<ElementParameterRef> {
    let element_index = u32::try_from(by_element.keys().position(|key| *key == element)?).ok()?;
    let parameters = by_element.get(&element)?;
    let attribute = parameters.get(position)?.2.attribute.clone();
    let shared = parameters
        .iter()
        .filter(|(_, _, parameter)| parameter.attribute == attribute)
        .count()
        > 1;
    (!shared).then_some(ElementParameterRef {
        element: element_index,
        attribute,
    })
}

/// Returns the functions of a `bytes`-wide switching parameter: every channel its
/// trigger can select contributes its functions, each active only while `master`, the
/// trigger at `trigger_bytes` wide, sits in the range that selects that channel.
///
/// Ranges selecting an unused slot, or a channel that is not a coarse channel,
/// contribute nothing.
fn switched_functions(
    index: &ChannelIndex<'_>,
    wheels: &WheelCatalog<'_>,
    alias: &SwitchingAlias,
    master: ElementParameterRef,
    bytes: u8,
    trigger_bytes: u8,
) -> Vec<ParameterFunction> {
    alias
        .options
        .iter()
        .filter_map(|([start, end], target)| {
            let target = target.as_ref()?;
            let channel = index.bytes.get(target).filter(|byte| byte.byte == 0)?;
            let (dmx_from, dmx_to) = scale_range(*start, *end, alias.trigger_bytes, trigger_bytes);
            let condition = ModeMasterCondition {
                master: master.clone(),
                dmx_from,
                dmx_to,
            };
            let functions = channel_functions(target, channel.channel, bytes, wheels).functions;
            Some(
                functions
                    .into_iter()
                    .map(move |function| ParameterFunction {
                        mode_master: Some(condition.clone()),
                        ..function
                    }),
            )
        })
        .flatten()
        .collect()
}

/// Returns the element label of every matrix pixel in [`OflMatrix::pixels`] order.
///
/// Matrices spanning several axes use their positions on those axes, outermost first
/// ("Pixel 2-3" for row 2, column 3); a single row or column uses its position along
/// that axis ("Pixel 7"), so a gap in the matrix leaves a gap in the numbering.
fn pixel_labels(matrix: &OflMatrix) -> Vec<String> {
    let axes = matrix.defined_axes();
    matrix
        .pixels()
        .iter()
        .map(|pixel| {
            let position: Vec<String> = axes
                .iter()
                .map(|axis| pixel.position[*axis].to_string())
                .collect();
            match position.is_empty() {
                true => "Pixel 1".to_string(),
                false => format!("Pixel {}", position.join("-")),
            }
        })
        .collect()
}

/// Returns the rotation range, in degrees, that a Pan or Tilt channel covers across
/// its DMX range: the first matching capability's start angle and the last one's end
/// angle. Returns `None` when the angles are not given in degrees.
fn position_range_degrees(
    channel: &OflChannel,
    capability_type: OflCapabilityType,
) -> Option<(f32, f32)> {
    let matching: Vec<_> = channel
        .capabilities()
        .iter()
        .filter(|capability| capability.capability_type == capability_type)
        .collect();
    let (start, _) = matching.first()?.angle_range_degrees()?;
    let (_, end) = matching.last()?.angle_range_degrees()?;
    Some((start, end))
}

/// Converts one OFL channel (plain or pixel template) to parameter metadata.
///
/// `resolution` and `dmx_slots` come from the mode layout, since OFL expresses width
/// through the fine aliases a mode lists rather than on the channel. Default and
/// highlight values are rescaled to that width, and Pan and Tilt take their degree
/// range from the capabilities' angles. Each capability becomes a profile function,
/// and the capability covering the most DMX values picks the attribute.
fn convert_channel_to_parameter(
    channel_key: &str,
    channel: &OflChannel,
    resolution: DmxValueResolution,
    bytes: u8,
    dmx_slots: DmxSlots,
    wheels: &WheelCatalog<'_>,
) -> Option<ParameterMetadata> {
    let ChannelFunctions {
        functions,
        attribute,
        is_snap,
    } = channel_functions(channel_key, channel, bytes, wheels);
    let attribute = attribute.or_else(|| map_channel_key_to_attribute(channel_key))?;
    // A switching trigger with a generic attribute is named by its key, so switched
    // slots can find it among other generic channels in every mode.
    let switches = channel
        .capabilities()
        .iter()
        .any(|capability| !capability.switch_channels.is_empty());
    let attribute = match attribute {
        Attribute::Custom { .. } if switches => Attribute::Custom {
            label: channel_key.to_string(),
        },
        attribute => attribute,
    };

    let merge_type = match channel.precedence {
        Some(OflPrecedence::Htp) => MergeStrategy::HTP,
        Some(OflPrecedence::Ltp) => MergeStrategy::LTP,
        None => default_merge_strategy(&attribute),
    };

    let scaled_by_intensity_masters = matches!(attribute, Attribute::Intensity);

    let position_range = match attribute {
        Attribute::Pan => position_range_degrees(channel, OflCapabilityType::Pan),
        Attribute::Tilt => position_range_degrees(channel, OflCapabilityType::Tilt),
        _ => None,
    };

    let mut metadata = ParameterMetadata {
        dmx_slots,
        functions,
        default_dmx: channel.default_value_at(bytes),
        highlight_dmx: channel.highlight_value_at(bytes),
        native_unit: attribute.native_unit(),
        value_polarity: attribute.value_polarity(),
        attribute,
        resolution,
        min: 0.0,
        max: resolution.dmx_max() as f32,
        offset: ParameterValue::Absolute { value: 0.0 },
        is_inverted: false,
        is_snap,
        merge_type,
        scaled_by_intensity_masters,
    };
    apply_position_physical_range(&mut metadata, position_range);
    Some(metadata)
}

/// Map OFL color name to nightfall Attribute
///
/// Handles common color names used in OFL ColorIntensity capabilities.
/// TODO: Implement mappings for all attributes in the OFL specification, per:
/// https://github.com/OpenLightingProject/open-fixture-library/blob/master/docs/fixture-format.md
pub(super) fn map_color_to_attribute(color: &str) -> Option<Attribute> {
    match color.to_lowercase().as_str() {
        "red" => Some(Attribute::Red),
        "green" => Some(Attribute::Green),
        "blue" => Some(Attribute::Blue),
        "white" => Some(Attribute::White),
        "warm white" | "warmwhite" => Some(Attribute::WarmWhite),
        "cold white" | "cool white" | "coolwhite" => Some(Attribute::CoolWhite),
        "amber" => Some(Attribute::Amber),
        "uv" | "ultraviolet" => Some(Attribute::UV),
        "cyan" => Some(Attribute::Cyan),
        "magenta" => Some(Attribute::Magenta),
        "yellow" => Some(Attribute::Yellow),
        // For colors not in the Attribute enum (like Lime), create custom attributes
        _ => Some(Attribute::Custom {
            label: format!("{} Intensity", color),
        }),
    }
}

/// Map channel key to attribute (fallback)
pub(super) fn map_channel_key_to_attribute(key: &str) -> Option<Attribute> {
    let key_lower = key.to_lowercase();

    if key_lower.contains("dimmer") || key_lower.contains("intensity") {
        Some(Attribute::Intensity)
    } else if key_lower.contains("pan") {
        Some(Attribute::Pan)
    } else if key_lower.contains("tilt") {
        Some(Attribute::Tilt)
    } else if key_lower.contains("red") {
        Some(Attribute::Red)
    } else if key_lower.contains("green") {
        Some(Attribute::Green)
    } else if key_lower.contains("blue") {
        Some(Attribute::Blue)
    } else if key_lower.contains("white") {
        Some(Attribute::White)
    } else if key_lower.contains("amber") {
        Some(Attribute::Amber)
    } else if key_lower.contains("zoom") {
        Some(Attribute::Zoom)
    } else if key_lower.contains("focus") {
        Some(Attribute::Focus)
    } else if key_lower.contains("iris") {
        Some(Attribute::Custom {
            label: "Iris".to_string(),
        })
    } else if key_lower.contains("shutter") || key_lower.contains("strobe") {
        Some(Attribute::StrobeShutter)
    } else {
        Some(Attribute::Custom {
            label: key.to_string(),
        })
    }
}

/// Lens angles, in degrees, assumed when an OFL profile states none.
const DEFAULT_LENS_DEGREES: (f32, f32) = (15.0, 40.0);

/// Extracts photometry from OFL, filling what the profile omits.
///
/// Every OFL fixture gets photometry so renderers never invent their own: a
/// profile without a physical block, bulb flux or lens angles falls back to
/// [`DEFAULT_LUMENS`] and [`DEFAULT_LENS_DEGREES`].
fn extract_physical_properties(
    ofl: &open_fixture_library::OflFixture,
    mode: &open_fixture_library::OflMode,
) -> FixturePhysical {
    // Check mode-specific physical first, then fixture-level
    let physical = mode.physical.as_ref().or_else(|| ofl.physical());
    let bulb = physical.and_then(|physical| physical.bulb.as_ref());
    let (beam_angle, field_angle) = physical
        .and_then(|physical| physical.lens.as_ref())
        .and_then(|lens| lens.degrees_min_max)
        .map_or(DEFAULT_LENS_DEGREES, |[min, max]| (min, max));

    FixturePhysical {
        beam_angle,
        field_angle,
        lumens: bulb.and_then(|bulb| bulb.lumens).unwrap_or(DEFAULT_LUMENS),
        color_temperature: bulb.and_then(|bulb| bulb.color_temperature),
        // Infer beam type from fixture categories
        beam_type: infer_beam_type_from_categories(ofl.categories()),
    }
}

/// Infer beam type from OFL fixture categories
///
/// Uses the fixture's category list to determine the most appropriate beam type.
/// Categories like "Blinder", "Strobe", "Effect", "Hazer" suggest wash-type beams,
/// while "Moving Head" or "Scanner" with specific features suggest spot beams.
pub(super) fn infer_beam_type_from_categories(categories: &[String]) -> BeamType {
    // Convert to lowercase for case-insensitive matching
    let categories_lower: Vec<String> = categories.iter().map(|c| c.to_lowercase()).collect();

    // Check for wash-type fixtures
    if categories_lower.iter().any(|c| {
        c.contains("wash")
            || c.contains("blinder")
            || c.contains("strobe")
            || c.contains("effect")
            || c.contains("flower")
            || c.contains("matrix")
            || c.contains("pixel")
    }) {
        return BeamType::Wash;
    }

    // Check for fresnel fixtures
    if categories_lower.iter().any(|c| c.contains("fresnel")) {
        return BeamType::Fresnel;
    }

    // Check for PC (plano-convex) fixtures
    if categories_lower
        .iter()
        .any(|c| c.contains("pc") || c.contains("plano"))
    {
        return BeamType::Pc;
    }

    // Check for spot fixtures (profile spots, moving heads with gobos, etc.)
    if categories_lower.iter().any(|c| {
        c.contains("spot")
            || c.contains("profile")
            || c.contains("gobo")
            || c.contains("scanner")
            || c.contains("beam")
    }) {
        return BeamType::Spot;
    }

    // Default to spot for moving heads and scanners, wash for everything else
    if categories_lower
        .iter()
        .any(|c| c.contains("moving head") || c.contains("scanner"))
    {
        BeamType::Spot
    } else {
        BeamType::Wash
    }
}
