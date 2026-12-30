// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Addressless RGB projector for the visualizer's built-in scan shapes.

use nightfall::prelude::Identifiers;
use nightfall_dmx::prelude::Attribute;
use nightfall_fixture_model::prelude::*;
use uuid::Uuid;

use super::virtual_dimmer::virtual_dimmer_parameter;
use crate::prelude::{Fixture, FixtureElement, FixtureLayout};

/// Start with a dark projector that reveals a cyan fan when its intensity rises.
pub(super) fn create_virtual_laser(id: u32, make: &str, model: &str) -> Fixture {
    Fixture {
        identifiers: Identifiers {
            id,
            uid: Uuid::new_v4(),
            ..Default::default()
        },
        make: make.to_owned(),
        model: model.to_owned(),
        layout: Some(FixtureLayout::VirtualLaser),
        elements: vec![FixtureElement {
            label: "Aperture".to_owned(),
            parameters: vec![
                ParameterMetadata {
                    default_dmx: Some(0),
                    ..virtual_dimmer_parameter()
                },
                control(Attribute::Red, 0),
                control(Attribute::Green, 255),
                control(Attribute::Blue, 255),
                pattern_selector(),
                control(Attribute::Zoom, 128),
            ],
        }],
        ..Default::default()
    }
}

/// Expose a programmer control without allocating a console or transport slot.
fn control(attribute: Attribute, default: u32) -> ParameterMetadata {
    ParameterMetadata {
        dmx_slots: DmxSlots::Virtual,
        native_unit: attribute.native_unit(),
        value_polarity: attribute.value_polarity(),
        attribute,
        default_dmx: Some(default),
        merge_type: MergeStrategy::LTP,
        ..Default::default()
    }
}

/// Divide the selector into three named ranges for the built-in procedural shapes.
fn pattern_selector() -> ParameterMetadata {
    let label = "Pattern".to_owned();
    let sets = [
        ("Fan", 0, 84),
        ("Circle", 85, 169),
        ("Disconnected", 170, 255),
    ]
    .into_iter()
    .map(|(name, dmx_from, dmx_to)| ParameterFunctionSet {
        name: name.to_owned(),
        dmx_from,
        dmx_to,
        ..Default::default()
    })
    .collect();
    ParameterMetadata {
        is_snap: true,
        functions: vec![ParameterFunction {
            name: label.clone(),
            attribute: label.clone(),
            dmx_to: 255,
            physical_to: 1.0,
            sets,
            ..Default::default()
        }],
        ..control(Attribute::Custom { label }, 0)
    }
}
