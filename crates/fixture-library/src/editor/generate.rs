// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Generic GDTF fallback for fixtures without an original definition.

use std::collections::{BTreeSet, HashSet};
use std::num::NonZeroU8;

use gdtf::dmx_mode::DmxBreak;
use nightfall_dmx::prelude::Attribute;
use nightfall_fixtures::prelude::{Fixture, FixtureLayout, WireLayout};
use uuid::Uuid;

use super::{BodyShape, edit, save, templates};

/// Generates a single-mode profile with generic geometry and linear functions.
/// Rejects ambiguous channels so the operator can opt for external matching instead.
pub fn generate_profile(fixture: &Fixture) -> Result<Vec<u8>, String> {
    let shape = match fixture.layout {
        Some(FixtureLayout::MovingHead) => BodyShape::MovingHead,
        Some(FixtureLayout::LedBar) => BodyShape::Bar,
        _ => BodyShape::Par,
    };
    let mut profile = templates::fixture_type(&fixture.model, &fixture.make, shape)?;
    profile.dmx_modes[0].name = Some(edit::gdtf_name(&fixture.mode)?);
    if fixture
        .layout
        .and_then(FixtureLayout::dmx_element_order)
        .is_some()
    {
        return Err("Custom hardware wiring requires external matching".into());
    }
    let parameters: Vec<_> = fixture
        .elements
        .iter()
        .flat_map(|e| &e.parameters)
        .collect();
    let breaks: BTreeSet<_> = parameters.iter().filter_map(|p| p.dmx_break()).collect();
    if breaks.is_empty() || breaks.contains(&0) {
        return Err("No valid DMX break".into());
    }
    let mut offsets = Vec::new();
    for number in breaks {
        let layout = WireLayout::for_break(parameters.iter().map(|&p| (p, p)), number);
        let mut used = HashSet::new();
        for placed in layout.parameters {
            if placed.slots.iter().any(|&s| s >= 512 || !used.insert(s)) {
                return Err("Overlapping or out-of-range DMX slots".into());
            }
            let parameter = placed.target;
            let attribute = match parameter.attribute {
                Attribute::Intensity => "Dimmer",
                Attribute::Red => "ColorAdd_R",
                Attribute::Green => "ColorAdd_G",
                Attribute::Blue => "ColorAdd_B",
                Attribute::White => "ColorAdd_W",
                Attribute::Amber => "ColorAdd_RY",
                Attribute::Cyan => "ColorSub_C",
                Attribute::Magenta => "ColorSub_M",
                Attribute::Yellow => "ColorSub_Y",
                Attribute::Pan => "Pan",
                Attribute::Tilt => "Tilt",
                Attribute::Zoom => "Zoom",
                Attribute::Focus => "Focus1",
                Attribute::StrobeShutter => "Shutter1",
                Attribute::StrobeRate => "Shutter1Strobe",
                Attribute::Frost => "Frost1",
                Attribute::Gobo => "Gobo1",
                Attribute::Prism => "Prism1",
                _ => return Err(format!("Unsupported attribute {:?}", parameter.attribute)),
            };
            let width = NonZeroU8::new(placed.slots.len() as u8).ok_or("Empty channel")?;
            edit::add_channel(&mut profile, 0, None, attribute, width.get())?;
            let channel = profile.dmx_modes[0]
                .dmx_channels
                .last_mut()
                .ok_or("Missing channel")?;
            channel.dmx_break = DmxBreak::Value(i32::from(number));
            if let Some(value) = parameter.default_dmx {
                channel.logical_channels[0].channel_functions[0].default =
                    edit::dmx_value(value, width, "default")?;
            }
            offsets.push(placed.slots.into_iter().map(|s| i32::from(s) + 1).collect());
        }
    }
    // Editor insertion packs adjacent slots. Restore gaps and non-contiguous fine bytes last.
    for (channel, slots) in profile.dmx_modes[0].dmx_channels.iter_mut().zip(offsets) {
        channel.offset = Some(slots);
    }
    profile.fixture_type_id = Uuid::nil();
    let mut description = gdtf::Description::new();
    description.fixture_types.push(profile);
    let canonical = description.to_string().map_err(|e| e.to_string())?;
    description.fixture_types[0].fixture_type_id =
        Uuid::new_v5(&Uuid::NAMESPACE_OID, canonical.as_bytes());
    save::description_archive(&description.to_string().map_err(|e| e.to_string())?)
}

#[cfg(test)]
mod tests {
    use nightfall_dmx::prelude::DmxValueResolution;
    use nightfall_fixture_model::prelude::{DmxSlots, ParameterMetadata};
    use nightfall_fixtures::prelude::FixtureElement;

    use super::*;

    /// Generated archives parse with the GDTF library and preserve explicit fine slots.
    #[test]
    fn preserves_breaks_and_offsets() {
        let mut fixture = Fixture {
            make: "Example".into(),
            model: "Test".into(),
            mode: "Fine".into(),
            elements: vec![FixtureElement {
                label: "Main".into(),
                parameters: vec![ParameterMetadata {
                    resolution: DmxValueResolution::Fine,
                    attribute: Attribute::Intensity,
                    dmx_slots: DmxSlots::Explicit {
                        dmx_break: 2,
                        offsets: vec![1, 5],
                    },
                    ..Default::default()
                }],
            }],
            ..Default::default()
        };
        let bytes = generate_profile(&fixture).unwrap();
        let file = gdtf::GdtfFile::new(std::io::Cursor::new(bytes)).unwrap();
        let channel = &file.description.fixture_types[0].dmx_modes[0].dmx_channels[0];
        assert_eq!(channel.dmx_break, DmxBreak::Value(2));
        assert_eq!(channel.offset, Some(vec![1, 5]));
        let duplicate = fixture.elements[0].clone();
        fixture.elements.push(duplicate);
        assert!(generate_profile(&fixture).is_err());
    }
}
