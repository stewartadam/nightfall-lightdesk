// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! A fixture is a physical device that can be controlled by the lighting desk.
use nightfall::prelude::*;
use nightfall_fixture_model::prelude::*;
use serde::{Deserialize, Serialize};

use crate::physical::FixturePhysical;
use crate::placement::FixturePlacement;

/// Logical representation for a physical lighting fixture.
///
/// This struct contains user-configured fixture data that is serialized and persisted.
/// Geometry data for 3D visualization is provided separately via `FixtureGeometry`.
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct Fixture {
    /// Identifiers for the fixture
    pub identifiers: Identifiers,
    /// Name of the fixture manufacturer
    pub make: String,
    /// Fixture model
    pub model: String,
    /// Explicit rendering and element wiring layout, independent of display names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<FixtureLayout>,
    /// DMX mode name (used to look up geometry from library)
    pub mode: String,
    /// List of controllable elements available for the fixture.
    pub elements: Vec<FixtureElement>,
    /// Physical beam characteristics for visualizer rendering
    #[serde(default)]
    pub physical: Option<FixturePhysical>,
    /// 3D position and rotation for visualizer rendering
    #[serde(default)]
    pub placement: FixturePlacement,
    /// Optional fixture library content ETag fingerprint
    #[serde(default)]
    pub library_asset_etag: Option<String>,
    /// The rig file the fixture was imported from, so a later import of a newer revision can
    /// offer to remove it when the file no longer has it; `None` for fixtures made any other
    /// way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig_source: Option<RigSource>,
}

impl Fixture {
    /// Returns the 1-based element IDs in the order the hardware consumes DMX channels.
    ///
    /// Routes that patch a whole fixture assign channels to elements in this order. A fixture
    /// saved with a wired layout follows that layout's table. Otherwise, when every element has
    /// a parameter at an explicit footprint slot, elements are ordered by their lowest
    /// `(break, slot)`, ties keeping declaration order; wiring that runs right to left or starts
    /// in the middle of a bar follows from the profile's offsets alone. A sequentially packed
    /// footprint is wired in declaration order.
    pub fn element_ids_in_dmx_order(&self) -> Vec<u32> {
        if let Some(order) = self.layout.and_then(FixtureLayout::dmx_element_order) {
            return order
                .into_iter()
                .filter(|id| *id as usize <= self.elements.len())
                .collect();
        }
        let first_slots: Option<Vec<(u16, u16)>> = self
            .elements
            .iter()
            .map(|element| {
                element
                    .parameters
                    .iter()
                    .filter_map(|parameter| match &parameter.dmx_slots {
                        DmxSlots::Explicit { dmx_break, offsets } => {
                            offsets.iter().min().map(|slot| (*dmx_break, *slot))
                        }
                        DmxSlots::Sequential | DmxSlots::Virtual => None,
                    })
                    .min()
            })
            .collect();
        let mut ids: Vec<u32> = (1..=self.elements.len() as u32).collect();
        if let Some(first_slots) = first_slots {
            ids.sort_by_key(|id| first_slots[*id as usize - 1]);
        }
        ids
    }
}

impl HasIdentifiers for Fixture {
    fn identifiers(&self) -> &Identifiers {
        &self.identifiers
    }
}

/// Elements are controllable sub-components of a fixture, sometimes known as
/// segments or sub-fixtures in other desks.
///
/// Most older fixtures only have a single element, but modern LED fixtures and
/// light bars typically have several individually controllable segments.
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct FixtureElement {
    /// Label for the element
    pub label: String,
    /// Parameters available for the element
    pub parameters: Vec<ParameterMetadata>,
}

/// Dedicated visualizer renderers and wiring tables that fixtures saved before built-ins moved
/// to GDTF still name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(rename_all = "kebab-case")]
pub enum FixtureLayout {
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

impl FixtureLayout {
    /// Returns the 1-based element IDs in the order the hardware consumes DMX channels,
    /// or `None` when elements are wired in declaration order.
    ///
    /// Fixtures saved with these layouts pack their footprint sequentially, so the table is
    /// the only record of how their hardware is wired. The web UI mirrors this table in
    /// `webui/lib/dmx.ts`; both sides are pinned by
    /// `crates/fixtures/tests/data/fixture_layout_dmx_element_order.json`.
    pub fn dmx_element_order(self) -> Option<Vec<u32>> {
        match self {
            FixtureLayout::RgbStrobeBar => Some(
                (25..=48)
                    .rev()
                    .chain(49..=72)
                    .chain((1..=24).rev())
                    .collect(),
            ),
            FixtureLayout::RotatingWashBeam => Some(
                std::iter::once(1)
                    .chain((2..=13).rev())
                    .chain(14..=37)
                    .collect(),
            ),
            FixtureLayout::LedBar
            | FixtureLayout::MovingHead
            | FixtureLayout::StrobeMatrix
            | FixtureLayout::LinearWashBar => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use nightfall_dmx::prelude::Attribute;

    use super::*;

    /// Builds a fixture with one intensity parameter per element; element `wiring[n]` sits at
    /// footprint slot `n + 1`, and elements absent from `wiring` pack sequentially.
    fn segmented(count: u32, wiring: &[u32]) -> Fixture {
        Fixture {
            elements: (1..=count)
                .map(|id| FixtureElement {
                    label: format!("Segment {id}"),
                    parameters: vec![ParameterMetadata {
                        attribute: Attribute::Intensity,
                        dmx_slots: wiring.iter().position(|element| *element == id).map_or(
                            DmxSlots::Sequential,
                            |slot| DmxSlots::Explicit {
                                dmx_break: 1,
                                offsets: vec![slot as u16 + 1],
                            },
                        ),
                        ..Default::default()
                    }],
                })
                .collect(),
            ..Default::default()
        }
    }

    /// Verifies elements follow their lowest footprint slot when every element has one, as a
    /// bar wired from the middle outwards does, and declaration order otherwise.
    #[test]
    fn elements_follow_their_footprint_slots() {
        let wiring: Vec<u32> = std::iter::once(1)
            .chain((2..=13).rev())
            .chain(14..=37)
            .collect();
        assert_eq!(segmented(37, &wiring).element_ids_in_dmx_order(), wiring);
        assert_eq!(segmented(3, &[]).element_ids_in_dmx_order(), [1, 2, 3]);
        assert_eq!(segmented(3, &[3, 2]).element_ids_in_dmx_order(), [1, 2, 3]);
    }

    /// Verifies a fixture saved with a wired layout and a sequential footprint keeps that
    /// layout's wiring table, since its offsets do not record the wiring.
    #[test]
    fn saved_wired_layouts_keep_their_table() {
        let mut fixture = segmented(37, &[]);
        fixture.layout = Some(FixtureLayout::RotatingWashBeam);
        assert_eq!(
            Some(fixture.element_ids_in_dmx_order()),
            FixtureLayout::RotatingWashBeam.dmx_element_order()
        );
    }
}
