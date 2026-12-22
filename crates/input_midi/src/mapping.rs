// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! MIDI mapping storage and lookup

use bevy_ecs::prelude::*;
use nightfall_actions::{ActionBindingStore, ActionInputKind, ActionReference, BindingStore};
use uuid::Uuid;

use crate::command::{MidiMapping, MidiSource};
use crate::devices::MidiDeviceRegistry;

/// Resource storing all MIDI input mappings and the devices they refer to.
///
/// Devices are kept with the mappings, since both describe the show's controllers and are
/// saved, imported, and loaded together.
#[derive(Resource, Default, Debug, Clone)]
pub struct MidiMappings {
    mappings: Vec<MidiMapping>,
    devices: MidiDeviceRegistry,
}

impl MidiMappings {
    /// Create a new empty mappings collection.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the devices the show saves.
    pub fn devices(&self) -> &MidiDeviceRegistry {
        &self.devices
    }

    /// Returns the devices the show saves, for adding devices or changing their feedback.
    pub fn devices_mut(&mut self) -> &mut MidiDeviceRegistry {
        &mut self.devices
    }

    /// Replaces the saved devices, as when loading a showfile.
    pub fn set_devices(&mut self, devices: MidiDeviceRegistry) {
        self.devices = devices;
    }

    /// Replace all mappings with the provided list, as when loading a showfile.
    pub fn set_mappings(&mut self, mappings: Vec<MidiMapping>) {
        self.mappings = mappings;
    }

    /// Get all mappings.
    pub fn mappings(&self) -> &[MidiMapping] {
        &self.mappings
    }

    /// Creates or replaces a mapping and returns the other mappings it displaced.
    ///
    /// A control fires at most one action per edge, so other mappings on the same device and
    /// control are removed when they would fire from the same edge (see
    /// [`nightfall_actions::ControlBehavior::overlaps`]). `input_kind` reports the input kind of a bound action. An
    /// existing mapping with the same ID keeps its list position.
    pub fn upsert(
        &mut self,
        mapping: MidiMapping,
        input_kind: impl Fn(&ActionReference) -> Option<ActionInputKind>,
    ) -> Vec<MidiMapping> {
        let kind = input_kind(&mapping.action);
        let (displaced, kept) = std::mem::take(&mut self.mappings)
            .into_iter()
            .partition::<Vec<_>, _>(|existing| {
                existing.id != mapping.id
                    && existing.device == mapping.device
                    && existing.source == mapping.source
                    && mapping.behavior.overlaps(
                        kind,
                        existing.behavior,
                        input_kind(&existing.action),
                    )
            });
        self.mappings = kept;
        match self
            .mappings
            .iter_mut()
            .find(|existing| existing.id == mapping.id)
        {
            Some(existing) => *existing = mapping,
            None => self.mappings.push(mapping),
        }
        displaced
    }

    /// Deletes a mapping by ID and reports whether it existed.
    pub fn delete(&mut self, id: Uuid) -> bool {
        let before = self.mappings.len();
        self.mappings.retain(|mapping| mapping.id != id);
        self.mappings.len() != before
    }

    /// Returns the mappings bound to one control on a device, at most one per edge.
    pub fn lookup(&self, device: Uuid, source: MidiSource) -> impl Iterator<Item = &MidiMapping> {
        self.mappings
            .iter()
            .filter(move |mapping| mapping.device == device && mapping.source == source)
    }

    /// Returns whether any mapping is bound to a control on device `device`.
    pub fn maps_device(&self, device: Uuid) -> bool {
        self.mappings.iter().any(|mapping| mapping.device == device)
    }
}

impl ActionBindingStore for MidiMappings {
    /// Returns the action the mapping invokes.
    fn binding_action(binding: &MidiMapping) -> &ActionReference {
        &binding.action
    }

    /// Returns a copy of the mapping that invokes `action` instead.
    fn with_action(binding: &MidiMapping, action: ActionReference) -> MidiMapping {
        MidiMapping {
            action,
            ..binding.clone()
        }
    }
}

impl BindingStore for MidiMappings {
    type Binding = MidiMapping;

    /// Returns the mappings in list order.
    fn bindings(&self) -> &[MidiMapping] {
        &self.mappings
    }

    /// Returns the mappings for undo and redo restoration.
    fn bindings_mut(&mut self) -> &mut Vec<MidiMapping> {
        &mut self.mappings
    }

    /// Returns the mapping's stable ID.
    fn binding_id(binding: &MidiMapping) -> Uuid {
        binding.id
    }
}

#[cfg(test)]
mod tests {
    use nightfall_actions::ControlBehavior;
    use serde_json::json;

    use super::*;

    /// Reports every bound action as a trigger.
    fn triggers(_: &ActionReference) -> Option<ActionInputKind> {
        Some(ActionInputKind::Trigger)
    }

    /// Device the tests map first.
    const DEVICE_A: Uuid = Uuid::from_u128(0xA);

    /// Another device, whose controls are separate from [`DEVICE_A`]'s.
    const DEVICE_B: Uuid = Uuid::from_u128(0xB);

    /// Builds a note mapping with a deterministic ID.
    fn note_mapping(id: u128, device: Uuid, note: u8, action: &str) -> MidiMapping {
        MidiMapping {
            id: Uuid::from_u128(id),
            device,
            source: MidiSource::Note { channel: 0, note },
            behavior: ControlBehavior::Press,
            led: Default::default(),
            action: ActionReference::new(action, json!({})),
        }
    }

    /// Verifies lookup matches both the device and the control.
    #[test]
    fn lookup_matches_device_and_control() {
        let mut mappings = MidiMappings::new();
        mappings.upsert(note_mapping(1, DEVICE_A, 60, "test.a"), triggers);

        assert!(
            mappings
                .lookup(
                    DEVICE_A,
                    MidiSource::Note {
                        channel: 0,
                        note: 60
                    }
                )
                .next()
                .is_some()
        );
        assert!(
            mappings
                .lookup(
                    DEVICE_B,
                    MidiSource::Note {
                        channel: 0,
                        note: 60
                    }
                )
                .next()
                .is_none()
        );
        assert!(
            mappings
                .lookup(
                    DEVICE_A,
                    MidiSource::ControlChange {
                        channel: 0,
                        controller: 60
                    }
                )
                .next()
                .is_none()
        );
    }

    /// Verifies binding a control again replaces its previous mapping.
    #[test]
    fn upsert_replaces_other_mappings_on_the_same_control() {
        let mut mappings = MidiMappings::new();
        mappings.upsert(note_mapping(1, DEVICE_A, 60, "test.a"), triggers);
        mappings.upsert(note_mapping(2, DEVICE_A, 61, "test.b"), triggers);

        let displaced = mappings.upsert(note_mapping(3, DEVICE_A, 60, "test.c"), triggers);

        assert_eq!(displaced, vec![note_mapping(1, DEVICE_A, 60, "test.a")]);
        assert_eq!(
            mappings
                .mappings()
                .iter()
                .map(|mapping| mapping.action.id.as_str())
                .collect::<Vec<_>>(),
            vec!["test.b", "test.c"]
        );
    }

    /// Verifies editing a mapping by ID updates it in place.
    #[test]
    fn upsert_edits_existing_mapping_in_place() {
        let mut mappings = MidiMappings::new();
        mappings.upsert(note_mapping(1, DEVICE_A, 60, "test.a"), triggers);
        mappings.upsert(note_mapping(2, DEVICE_A, 61, "test.b"), triggers);

        let displaced = mappings.upsert(note_mapping(1, DEVICE_A, 62, "test.c"), triggers);

        assert!(displaced.is_empty());
        assert_eq!(mappings.mappings()[0].action.id.as_str(), "test.c");
        assert!(mappings.delete(Uuid::from_u128(1)));
        assert!(!mappings.delete(Uuid::from_u128(1)));
    }

    /// Verifies one control keeps a press and a release trigger, and a held action takes over both.
    #[test]
    fn press_and_release_bindings_share_a_control_until_an_action_uses_both() {
        let input_kind = |action: &ActionReference| {
            Some(if action.id.as_str() == "test.hold" {
                ActionInputKind::Momentary
            } else {
                ActionInputKind::Trigger
            })
        };
        let mut mappings = MidiMappings::new();
        mappings.upsert(note_mapping(1, DEVICE_A, 60, "test.start"), input_kind);
        let release = MidiMapping {
            behavior: ControlBehavior::Release,
            ..note_mapping(2, DEVICE_A, 60, "test.stop")
        };

        assert!(mappings.upsert(release, input_kind).is_empty());
        let pad = MidiSource::Note {
            channel: 0,
            note: 60,
        };
        assert_eq!(mappings.lookup(DEVICE_A, pad).count(), 2);

        let displaced = mappings.upsert(note_mapping(3, DEVICE_A, 60, "test.hold"), input_kind);
        assert_eq!(
            displaced
                .iter()
                .map(|mapping| mapping.id)
                .collect::<Vec<_>>(),
            vec![Uuid::from_u128(1), Uuid::from_u128(2)]
        );
        assert_eq!(mappings.lookup(DEVICE_A, pad).count(), 1);
    }
}
