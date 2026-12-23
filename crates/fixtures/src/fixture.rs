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
    /// Routes that patch a whole fixture assign channels to elements in this order. When every
    /// element has a parameter at an explicit footprint slot, elements are ordered by their lowest
    /// `(break, slot)`, ties keeping declaration order; wiring that runs right to left or starts
    /// in the middle of a bar follows from the profile's offsets alone. A sequentially packed
    /// footprint is wired in declaration order.
    pub fn element_ids_in_dmx_order(&self) -> Vec<u32> {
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
}
