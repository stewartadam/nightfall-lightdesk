// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Schema 35 → 36: fixture types no longer name a dedicated layout.
//!
//! Built-in fixtures saved before the built-ins moved to GDTF named the dedicated renderer
//! that drew them, and packed their footprint sequentially. For the RGB strobe bar and the
//! rotating wash beam, whose hardware is not wired in element order, that name was also the
//! only record of the wiring. Every fixture now draws from its geometry and takes its element
//! order from explicit DMX offsets, so this migration writes those fixtures' channels at the
//! slots their wiring put them on and drops the layout.

use nightfall_fixture_model::prelude::*;
use nightfall_fixtures::prelude::*;
use serde::Deserialize;
use serde_json::Value;

/// Dedicated renderer a fixture saved before schema 36 could name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum LegacyLayout {
    /// Linear row of independently colored segments.
    LedBar,
    /// Moving head with a single emitter.
    MovingHead,
    /// Tilting matrix with RGB pixels and white strobe segments.
    StrobeMatrix,
    /// Bar with 24 white and 48 RGB segments in hardware wiring order.
    RgbStrobeBar,
    /// Twelve rotating beams with two decorative twelve-segment strips.
    RotatingWashBeam,
    /// Ten rotating RGBW segments without decorative strips.
    LinearWashBar,
}

impl LegacyLayout {
    /// Reads and removes the layout a saved fixture or fixture type names, if any.
    ///
    /// A layout this build doesn't know is dropped like the rest: it can only have named a
    /// renderer, and no renderer reads it any more.
    pub(super) fn take(object: &mut Value) -> Option<Self> {
        let value = object.as_object_mut()?.remove("layout")?;
        serde_json::from_value(value).ok()
    }

    /// Returns the 1-based element IDs in the order the layout's hardware consumes DMX
    /// channels, or `None` when its elements are wired in declaration order.
    fn wiring_order(self) -> Option<Vec<u32>> {
        match self {
            LegacyLayout::RgbStrobeBar => Some(
                (25..=48)
                    .rev()
                    .chain(49..=72)
                    .chain((1..=24).rev())
                    .collect(),
            ),
            LegacyLayout::RotatingWashBeam => Some(
                std::iter::once(1)
                    .chain((2..=13).rev())
                    .chain(14..=37)
                    .collect(),
            ),
            LegacyLayout::LedBar
            | LegacyLayout::MovingHead
            | LegacyLayout::StrobeMatrix
            | LegacyLayout::LinearWashBar => None,
        }
    }

    /// Places every sequentially packed parameter of `elements` at the explicit slot the
    /// layout's wiring gave it.
    ///
    /// Elements are walked in wiring order, then any the table doesn't name in declaration
    /// order, and each sequential parameter takes the next free slots of break 1 after every
    /// slot already used, exactly as routes packed them while the layout was saved. Layouts
    /// wired in declaration order are left alone, since packing already follows it.
    pub(super) fn write_wired_offsets(self, elements: &mut [FixtureElement]) {
        let Some(order) = self.wiring_order() else {
            return;
        };
        let count = elements.len() as u32;
        let mut walk: Vec<usize> = order
            .into_iter()
            .filter(|id| *id <= count)
            .map(|id| id as usize - 1)
            .collect();
        let unnamed: Vec<usize> = (0..elements.len())
            .filter(|index| !walk.contains(index))
            .collect();
        walk.extend(unnamed);

        let mut next_free = 0u16;
        for index in walk {
            for parameter in &mut elements[index].parameters {
                match &parameter.dmx_slots {
                    DmxSlots::Explicit {
                        dmx_break: 1,
                        offsets,
                    } => {
                        if let Some(last) = offsets.iter().max() {
                            next_free = next_free.max(*last);
                        }
                    }
                    DmxSlots::Sequential => {
                        let width = parameter.resolution.channel_width();
                        parameter.dmx_slots = DmxSlots::Explicit {
                            dmx_break: 1,
                            offsets: (1..=width).map(|byte| next_free + byte).collect(),
                        };
                        next_free += width;
                    }
                    DmxSlots::Explicit { .. } | DmxSlots::Virtual => {}
                }
            }
        }
    }
}

/// Drops the layout from every saved fixture type, writing the wired offsets of types whose
/// layout recorded their wiring.
///
/// Fails when a type with a wired layout has elements that don't read as fixture elements,
/// so a damaged show isn't silently loaded with its channels in the wrong place.
pub(super) fn migrate_v35_to_v36(showfile: &mut Value) -> Result<(), String> {
    let Some(types) = showfile
        .pointer_mut("/fixtures/types")
        .and_then(Value::as_array_mut)
    else {
        return Ok(());
    };
    for fixture_type in types {
        let Some(layout) = LegacyLayout::take(fixture_type) else {
            continue;
        };
        let Some(elements) = fixture_type.get_mut("elements") else {
            continue;
        };
        let mut parsed: Vec<FixtureElement> = serde_json::from_value(elements.take())
            .map_err(|error| format!("could not read a saved fixture type: {error}"))?;
        layout.write_wired_offsets(&mut parsed);
        *elements = serde_json::to_value(parsed).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use nightfall_dmx::prelude::{Attribute, DmxValueResolution};
    use serde_json::json;

    use super::*;

    /// Builds `count` elements with one sequentially packed coarse intensity each.
    fn sequential_elements(count: u32) -> Vec<FixtureElement> {
        (1..=count)
            .map(|id| FixtureElement {
                label: format!("Segment {id}"),
                parameters: vec![ParameterMetadata {
                    attribute: Attribute::Intensity,
                    resolution: DmxValueResolution::Coarse,
                    dmx_slots: DmxSlots::Sequential,
                    ..Default::default()
                }],
            })
            .collect()
    }

    /// Returns each element's first explicit slot, or `None` for one left unplaced.
    fn first_slots(elements: &[FixtureElement]) -> Vec<Option<u16>> {
        elements
            .iter()
            .map(|element| match &element.parameters[0].dmx_slots {
                DmxSlots::Explicit { offsets, .. } => offsets.first().copied(),
                _ => None,
            })
            .collect()
    }

    /// Verifies a saved wash beam's channels land where its wiring table put them, so whole
    /// fixture routes keep sending each element on the same address, and that the element
    /// order then read from the offsets is the old table.
    #[test]
    fn wired_layout_becomes_explicit_offsets() {
        let mut elements = sequential_elements(37);
        LegacyLayout::RotatingWashBeam.write_wired_offsets(&mut elements);

        let slots = first_slots(&elements);
        assert_eq!(slots[0], Some(1));
        assert_eq!(slots[12], Some(2), "beam 12 is wired second");
        assert_eq!(slots[1], Some(13), "beam 1 is wired after the other beams");
        assert_eq!(slots[13], Some(14));
        assert_eq!(slots[36], Some(37));

        let fixture = Fixture {
            elements,
            ..Default::default()
        };
        assert_eq!(
            fixture.element_ids_in_dmx_order(),
            LegacyLayout::RotatingWashBeam.wiring_order().unwrap()
        );
    }

    /// Verifies a fine parameter takes two slots and later parameters follow it.
    #[test]
    fn wide_parameters_take_their_full_width() {
        let mut elements = sequential_elements(37);
        elements[0].parameters[0].resolution = DmxValueResolution::Fine;
        LegacyLayout::RotatingWashBeam.write_wired_offsets(&mut elements);
        assert_eq!(
            elements[0].parameters[0].dmx_slots,
            DmxSlots::Explicit {
                dmx_break: 1,
                offsets: vec![1, 2]
            }
        );
        assert_eq!(first_slots(&elements)[12], Some(3));
    }

    /// Verifies layouts wired in declaration order keep their sequential footprint.
    #[test]
    fn declaration_order_layouts_stay_sequential() {
        let mut elements = sequential_elements(4);
        LegacyLayout::LedBar.write_wired_offsets(&mut elements);
        assert_eq!(first_slots(&elements), [None; 4]);
    }

    /// Verifies the migration drops every type's layout, wired or not, and writes the wired
    /// type's offsets.
    #[test]
    fn migration_drops_layouts_and_keeps_wiring() {
        let elements = serde_json::to_value(sequential_elements(37)).unwrap();
        let mut showfile = json!({
            "fixtures": {
                "types": [
                    {"make": "Generic", "model": "Wash", "mode": "Beam",
                     "layout": "rotating-wash-beam", "elements": elements},
                    {"make": "Generic", "model": "Bar", "mode": "RGB",
                     "layout": "led-bar", "elements": []},
                ],
                "patch": [],
            }
        });

        migrate_v35_to_v36(&mut showfile).unwrap();

        let types = showfile["fixtures"]["types"].as_array().unwrap();
        assert!(
            types
                .iter()
                .all(|fixture_type| fixture_type.get("layout").is_none())
        );
        let wash: Vec<FixtureElement> =
            serde_json::from_value(types[0]["elements"].clone()).unwrap();
        assert_eq!(first_slots(&wash)[12], Some(2));
    }
}
