// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! MIDI and OSC controller mappings for agents: listing them with their problems, learning
//! which control the operator touches, and building the mapping commands.
//!
//! Learning holds controller mapping mode the way an operator's mapping session does, so
//! touching a control that is already mapped doesn't fire its action while the agent waits.

use bevy_ecs::change_detection::DetectChangesMut;
use bevy_ecs::prelude::World;
use nightfall_actions::{
    ActionReference, ActionRegistry, ActionSurface, BindingDiagnostic, ControlBehavior,
    ControllerMappingMode, MappingTouchLog,
};
use nightfall_engine::prelude::ClientId;
use nightfall_input_midi::MidiDevices;
use nightfall_input_midi::prelude::{
    MidiLedValues, MidiMapping, MidiMappingDiagnostics, MidiMappings, MidiSource, device_list,
    validate_midi_binding,
};
use nightfall_input_osc::prelude::{
    OscMapping, OscMappingDiagnostics, OscMappings, validate_osc_binding,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;
use web_time::Instant;

use crate::reads::resolve_action;

/// Session the agent learns controls under. Websocket sessions count up from zero, so they
/// never reach it.
const LEARN_CLIENT: ClientId = ClientId(u64::MAX);

/// Returns the problem the desk found with a mapping, if any.
fn problem(diagnostics: &[BindingDiagnostic], id: Uuid) -> Option<String> {
    diagnostics
        .iter()
        .find(|diagnostic| diagnostic.binding_id == id)
        .map(|diagnostic| diagnostic.error.message.clone())
}

/// Describes a stored action with the label and object IDs operators see, in the form the
/// mapping tools take. An object that no longer exists reads as null.
fn describe_action(world: &World, action: &ActionReference) -> Value {
    let registry = world.get_resource::<ActionRegistry>();
    let label = registry
        .and_then(|registry| registry.get(&action.id))
        .map(|descriptor| descriptor.label.clone());
    let arguments = registry.map_or_else(
        || action.arguments.clone(),
        |registry| registry.targets_to_ids(world, action).arguments,
    );
    json!({
        "id": action.id.as_str(),
        "label": label,
        "arguments": arguments,
    })
}

/// Lists MIDI devices and every MIDI and OSC mapping, with any problem that keeps a mapping
/// from working, such as a deleted target.
///
/// Devices are the saved ones followed by connected units the show doesn't save yet, so an
/// agent can map a controller that was just plugged in without the operator touching it.
pub fn list_mappings(world: &World) -> Value {
    let midi = world.get_resource::<MidiMappings>();
    let connected = world.get_resource::<MidiDevices>();
    let midi_problems = world
        .get_resource::<MidiMappingDiagnostics>()
        .map(|diagnostics| diagnostics.0.as_slice())
        .unwrap_or_default();
    let osc_problems = world
        .get_resource::<OscMappingDiagnostics>()
        .map(|diagnostics| diagnostics.0.as_slice())
        .unwrap_or_default();

    let devices: Vec<Value> = match (midi, connected) {
        (Some(midi), Some(connected)) => device_list(connected, midi)
            .into_iter()
            .map(|device| {
                json!({
                    "id": device.id.simple().to_string(),
                    "name": device.name,
                    "saved": device.saved,
                    "connected": device.connected,
                })
            })
            .collect(),
        _ => Vec::new(),
    };
    let midi_mappings: Vec<Value> = midi
        .map(|midi| {
            midi.mappings()
                .iter()
                .map(|mapping| {
                    let device = midi.devices().get(mapping.device);
                    let mut row = json!({
                        "id": mapping.id.simple().to_string(),
                        "device": mapping.device.simple().to_string(),
                        "device_name": device.map(|device| device.display_name()),
                        "source": mapping.source,
                        "behavior": mapping.behavior,
                        "action": describe_action(world, &mapping.action),
                    });
                    if let Some(problem) = problem(midi_problems, mapping.id) {
                        row["problem"] = json!(problem);
                    }
                    row
                })
                .collect()
        })
        .unwrap_or_default();
    let osc_mappings: Vec<Value> = world
        .get_resource::<OscMappings>()
        .map(|osc| {
            osc.mappings()
                .iter()
                .map(|mapping| {
                    let mut row = json!({
                        "id": mapping.id.simple().to_string(),
                        "address": mapping.address,
                        "source": mapping.source,
                        "arg_index": mapping.arg_index,
                        "arg_value": mapping.arg_value,
                        "release_value": mapping.release_value,
                        "range": mapping.range,
                        "behavior": mapping.behavior,
                        "action": describe_action(world, &mapping.action),
                    });
                    if let Some(problem) = problem(osc_problems, mapping.id) {
                        row["problem"] = json!(problem);
                    }
                    row
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "midi_devices": devices,
        "midi_mappings": midi_mappings,
        "osc_mappings": osc_mappings,
    })
}

/// Parses a mapping ID as tools print it, with or without hyphens.
pub fn parse_id(id: &str) -> Result<Uuid, String> {
    Uuid::parse_str(id.trim()).map_err(|_| format!("{id} is not a mapping ID"))
}

/// Builds a MIDI mapping, keeping the ID of the mapping it replaces when given.
pub fn midi_mapping(
    id: Option<&str>,
    device: &str,
    source: MidiSource,
    behavior: ControlBehavior,
    action: ActionReference,
) -> Result<MidiMapping, String> {
    Ok(MidiMapping {
        id: id.map(parse_id).transpose()?.unwrap_or_else(Uuid::new_v4),
        device: Uuid::parse_str(device.trim())
            .map_err(|_| format!("{device} is not a MIDI device ID"))?,
        source,
        behavior,
        action,
        led: Default::default(),
    })
}

/// Turns every action of a batch from the object IDs agents give into the references
/// mappings store. Errors name the mapping as `midi[i]` or `osc[i]`.
pub fn resolve_actions(
    world: &World,
    midi: &mut [MidiMapping],
    osc: &mut [OscMapping],
) -> Result<(), String> {
    for (index, mapping) in midi.iter_mut().enumerate() {
        mapping.action = resolve_action(world, &mapping.action)
            .map_err(|error| format!("midi[{index}]: {error}"))?;
    }
    for (index, mapping) in osc.iter_mut().enumerate() {
        mapping.action = resolve_action(world, &mapping.action)
            .map_err(|error| format!("osc[{index}]: {error}"))?;
    }
    Ok(())
}

/// The desk state a mapping batch is checked against, borrowed from the world or from a
/// system's parameters.
#[derive(Clone, Copy)]
pub struct MappingState<'a> {
    /// Registered actions, which decide what a mapping may fire.
    pub registry: Option<&'a ActionRegistry>,
    /// Saved MIDI mappings and devices.
    pub midi: Option<&'a MidiMappings>,
    /// Saved OSC mappings.
    pub osc: Option<&'a OscMappings>,
    /// Connected MIDI units.
    pub devices: Option<&'a MidiDevices>,
}

impl<'a> MappingState<'a> {
    /// Borrows the mapping state from `world`.
    pub fn of(world: &'a World) -> Self {
        Self {
            registry: world.get_resource(),
            midi: world.get_resource(),
            osc: world.get_resource(),
            devices: world.get_resource(),
        }
    }

    /// Returns which kind of mapping `id` names, `"midi"` or `"osc"`.
    fn kind(&self, id: Uuid) -> Result<&'static str, String> {
        if self
            .midi
            .is_some_and(|midi| midi.mappings().iter().any(|mapping| mapping.id == id))
        {
            return Ok("midi");
        }
        if self
            .osc
            .is_some_and(|osc| osc.mappings().iter().any(|mapping| mapping.id == id))
        {
            return Ok("osc");
        }
        Err(format!(
            "No mapping has ID {}; list_mappings shows them",
            id.simple()
        ))
    }

    /// Returns the LED values of the MIDI mapping with `id`, if it is one.
    fn led(&self, id: Uuid) -> Option<MidiLedValues> {
        self.midi.and_then(|midi| {
            midi.mappings()
                .iter()
                .find(|mapping| mapping.id == id)
                .map(|mapping| mapping.led)
        })
    }
}

/// Returns which kind of mapping `id` names, `"midi"` or `"osc"`.
pub fn mapping_kind(world: &World, id: Uuid) -> Result<&'static str, String> {
    MappingState::of(world).kind(id)
}

/// Returns the LED values of the MIDI mapping with `id`, if it is one.
pub fn midi_led(world: &World, id: Uuid) -> Option<MidiLedValues> {
    MappingState::of(world).led(id)
}

/// Checks a batch of mappings before any of them is saved, so a batch is refused as a whole
/// instead of failing halfway.
///
/// Each mapping must name a device that is saved or connected (MIDI), fit its action and
/// behavior, and pass `check_action`, which checks that the action's target exists. A mapping that
/// changes an existing one (`changes` holds its position) must change one of its own kind,
/// and MIDI mappings keep the LED values the operator set up. Two mappings in the batch may
/// not share an ID or land on the same control, since the later one would silently replace
/// the earlier. Errors name the mapping as `midi[i]` or `osc[i]`. Returns how many saved
/// mappings the batch would replace on the same controls.
pub fn check_batch(
    state: MappingState,
    midi: &mut [MidiMapping],
    osc: &[OscMapping],
    changes: &BatchChanges,
    check_action: impl Fn(&ActionReference) -> Result<(), String>,
) -> Result<usize, String> {
    let registry = state.registry.ok_or("The desk has no actions registered")?;
    let connected = state.devices;
    let mut seen_ids = std::collections::HashSet::new();
    for id in midi.iter().map(|m| m.id).chain(osc.iter().map(|m| m.id)) {
        if !seen_ids.insert(id) {
            return Err(format!(
                "Two mappings in the batch have ID {}; give each mapping its own ID",
                id.simple()
            ));
        }
    }

    let mut replaced = 0;
    let mut simulated = state.midi.cloned().unwrap_or_default();
    for index in 0..midi.len() {
        let (earlier_entries, rest) = midi.split_at_mut(index);
        let mapping = &mut rest[0];
        let fail = |error: String| format!("midi[{index}]: {error}");
        if changes.midi.contains(&index) {
            if state.kind(mapping.id).map_err(fail)? != "midi" {
                return Err(fail(format!(
                    "Mapping {} is not a MIDI mapping",
                    mapping.id.simple()
                )));
            }
            if let Some(led) = state.led(mapping.id) {
                mapping.led = led;
            }
        }
        let known = simulated.devices().get(mapping.device).is_some()
            || connected.is_some_and(|connected| connected.is_connected(mapping.device));
        if !known {
            return Err(fail(format!(
                "MIDI device {} is neither saved nor connected; list_mappings shows the devices",
                mapping.device.simple()
            )));
        }
        validate_midi_binding(registry, mapping)
            .map_err(|error| fail(format!("{} ({})", error.message, error.code)))?;
        check_action(&mapping.action).map_err(fail)?;
        let displaced = simulated.upsert(mapping.clone(), |action| registry.input_kind(&action.id));
        replaced += displaced.len();
        if let Some(earlier) = displaced
            .iter()
            .find_map(|old| earlier_entries.iter().position(|m| m.id == old.id))
        {
            return Err(fail(format!(
                "it maps the same control as midi[{earlier}], so it would replace it"
            )));
        }
    }

    let mut simulated = state.osc.cloned().unwrap_or_default();
    for (index, mapping) in osc.iter().enumerate() {
        let fail = |error: String| format!("osc[{index}]: {error}");
        if changes.osc.contains(&index) && state.kind(mapping.id).map_err(fail)? != "osc" {
            return Err(fail(format!(
                "Mapping {} is not an OSC mapping",
                mapping.id.simple()
            )));
        }
        validate_osc_binding(registry, mapping)
            .map_err(|error| fail(format!("{} ({})", error.message, error.code)))?;
        check_action(&mapping.action).map_err(fail)?;
        let displaced = simulated.upsert(mapping.clone(), |action| registry.input_kind(&action.id));
        replaced += displaced.len();
        if let Some(earlier) = displaced
            .iter()
            .find_map(|old| osc[..index].iter().position(|m| m.id == old.id))
        {
            return Err(fail(format!(
                "it maps the same control as osc[{earlier}], so it would replace it"
            )));
        }
    }
    Ok(replaced)
}

/// Positions of the batch mappings that change an existing mapping rather than add one.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BatchChanges {
    /// Positions in the batch's MIDI list.
    pub midi: Vec<usize>,
    /// Positions in the batch's OSC list.
    pub osc: Vec<usize>,
}

/// Enters controller mapping mode for the agent, or renews its hold, and returns where the
/// touch log stands.
///
/// Renewing doesn't mark mapping mode changed, so waiting doesn't republish it to clients.
pub fn hold_learning(world: &mut World) -> u64 {
    if let Some(mut mode) = world.get_resource_mut::<ControllerMappingMode>() {
        if mode.contains(LEARN_CLIENT) {
            mode.bypass_change_detection()
                .enter(LEARN_CLIENT, Instant::now());
        } else {
            mode.enter(LEARN_CLIENT, Instant::now());
        }
    }
    world
        .get_resource::<MappingTouchLog>()
        .map_or(0, MappingTouchLog::next_sequence)
}

/// Leaves controller mapping mode, so controllers drive their actions again.
pub fn stop_learning(world: &mut World) {
    if let Some(mut mode) = world.get_resource_mut::<ControllerMappingMode>() {
        mode.leave(LEARN_CLIENT);
    }
}

/// Which controllers a learn waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LearnKind {
    /// MIDI or OSC.
    Any,
    /// MIDI only.
    Midi,
    /// OSC only.
    Osc,
}

/// Returns the first control touched at or after `since` that can drive a mapping,
/// described as the mapping tools take it.
pub fn touched_control(world: &World, since: u64, kind: LearnKind) -> Option<Value> {
    let log = world.get_resource::<MappingTouchLog>()?;
    log.since(since).find_map(|touch| match touch.surface {
        ActionSurface::Midi if kind != LearnKind::Osc => {
            let source = touch
                .event
                .get("source")
                .filter(|source| !source.is_null())?;
            Some(json!({
                "kind": "midi",
                "device": touch.event.get("device"),
                "device_name": touch.event.get("device_name"),
                "source": source,
                "value": touch.event.get("velocity"),
            }))
        }
        ActionSurface::Osc if kind != LearnKind::Midi => Some(json!({
            "kind": "osc",
            "address": touch.event.get("address"),
            "sender": touch.event.get("source"),
            "args": touch.event.get("args"),
        })),
        _ => None,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use bevy_ecs::change_detection::DetectChanges;
    use nightfall::prelude::Identifiers;

    use super::*;

    /// Builds a world with mapping mode and a touch log, as the actions plugin sets up.
    fn world() -> World {
        let mut world = World::new();
        world.init_resource::<ControllerMappingMode>();
        world.init_resource::<MappingTouchLog>();
        world
    }

    /// Saved MIDI device the batch tests map to.
    pub(crate) const PAD: &str = "00000000000000000000000000000d01";

    /// Builds a world with one saved MIDI device and a registry holding a `clip.go` action
    /// without parameters, which any control can fire.
    pub(crate) fn batch_world() -> World {
        let mut registry = ActionRegistry::default();
        registry.register::<Value, _>(
            nightfall_actions::ActionDescriptor::new("clip.go", "Go", "Clips"),
            |_world: &mut World,
             _arguments: Value,
             _invocation: &nightfall_actions::ActionInvocation| {
                Ok(nightfall_actions::InvocationDispatch::succeeded())
            },
        );
        let mut midi = MidiMappings::new();
        *midi.devices_mut() = nightfall_input_midi::prelude::MidiDeviceRegistry::new([
            nightfall_input_midi::prelude::MidiDeviceSetting {
                id: Uuid::parse_str(PAD).unwrap(),
                model: "Pad".into(),
                number: 1,
                units: Vec::new(),
                hardware: None,
                aliases: Vec::new(),
                feedback: None,
            },
        ]);
        let mut world = World::new();
        world.insert_resource(registry);
        world.insert_resource(midi);
        world.insert_resource(OscMappings::default());
        world
    }

    /// Builds a MIDI mapping of note `note` on `device` to `clip.go`.
    pub(crate) fn note(device: &str, note: u8) -> MidiMapping {
        midi_mapping(
            None,
            device,
            MidiSource::Note { channel: 0, note },
            ControlBehavior::Press,
            ActionReference::new("clip.go", json!({})),
        )
        .unwrap()
    }

    /// Builds an OSC mapping of address `address` to `clip.go`, firing on every message.
    pub(crate) fn osc(address: &str) -> OscMapping {
        OscMapping {
            id: Uuid::new_v4(),
            source: None,
            address: address.into(),
            arg_index: None,
            arg_value: None,
            release_value: None,
            range: None,
            behavior: ControlBehavior::Press,
            action: ActionReference::new("clip.go", json!({})),
        }
    }

    /// Verifies a batch of distinct controls on a saved device passes the check.
    #[test]
    fn accepts_a_valid_batch() {
        let world = batch_world();
        let mut midi = vec![note(PAD, 36), note(PAD, 37)];
        let result = check_batch(
            MappingState::of(&world),
            &mut midi,
            &[osc("/go")],
            &BatchChanges::default(),
            |_| Ok(()),
        );
        assert_eq!(result, Ok(0));
    }

    /// Verifies two batch entries on one control are refused, naming both, since the later
    /// would replace the earlier.
    #[test]
    fn refuses_two_mappings_on_one_control() {
        let world = batch_world();
        let mut midi = vec![note(PAD, 36), note(PAD, 37), note(PAD, 36)];
        let error = check_batch(
            MappingState::of(&world),
            &mut midi,
            &[],
            &BatchChanges::default(),
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(error.starts_with("midi[2]:"), "{error}");
        assert!(error.contains("midi[0]"), "{error}");

        let error = check_batch(
            MappingState::of(&world),
            &mut [],
            &[osc("/go"), osc("/go")],
            &BatchChanges::default(),
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(error.starts_with("osc[1]:"), "{error}");
    }

    /// Verifies a mapping to a device that is neither saved nor connected is refused, and
    /// that the action check's error names the mapping it rejected.
    #[test]
    fn refuses_unknown_devices_and_unusable_actions() {
        let world = batch_world();
        let mut midi = vec![note(PAD, 36), note("00000000000000000000000000000d02", 36)];
        let error = check_batch(
            MappingState::of(&world),
            &mut midi,
            &[],
            &BatchChanges::default(),
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(error.starts_with("midi[1]:"), "{error}");
        assert!(error.contains("neither saved nor connected"), "{error}");

        let error = check_batch(
            MappingState::of(&world),
            &mut [],
            &[osc("/go")],
            &BatchChanges::default(),
            |_| Err("Clip 9 does not exist".into()),
        )
        .unwrap_err();
        assert_eq!(error, "osc[0]: Clip 9 does not exist");
    }

    /// Verifies a batch entry may only change an existing mapping of its own kind.
    #[test]
    fn refuses_changing_a_mapping_of_another_kind() {
        let mut world = batch_world();
        let existing = osc("/go");
        let id = existing.id;
        world
            .resource_mut::<OscMappings>()
            .set_mappings(vec![existing]);
        let mut changed = note(PAD, 36);
        changed.id = id;
        let changes = BatchChanges {
            midi: vec![0],
            osc: Vec::new(),
        };
        let error = check_batch(
            MappingState::of(&world),
            &mut [changed],
            &[],
            &changes,
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(error.contains("is not a MIDI mapping"), "{error}");
    }

    /// Verifies a mapping saved for a clip ID stores the clip's UID, lists the clip's
    /// current ID after it changes, and shows no ID once the clip is gone.
    #[test]
    fn mappings_take_and_show_clip_ids() {
        let mut app = bevy_app::App::new();
        app.add_plugins(nightfall_actions::ActionsPlugin);
        nightfall_clips::register_clip_actions(&mut app);
        let world = app.world_mut();
        let clip = nightfall_clips::Clip {
            identifiers: Identifiers {
                id: 5,
                ..Default::default()
            },
            ..Default::default()
        };
        let uid = clip.identifiers.uid;
        let entity = world.spawn(clip).id();
        let mut mapped = note(PAD, 36);
        mapped.action = ActionReference::new("clip.go", json!({ "clip": 5 }));
        let mut midi = [mapped.clone()];
        resolve_actions(world, &mut midi, &mut []).unwrap();
        assert_eq!(midi[0].action.arguments, json!({ "clip": uid }));

        let mut stored = MidiMappings::new();
        stored.set_mappings(midi.to_vec());
        world.insert_resource(stored);
        let shown = |world: &World| {
            list_mappings(world)["midi_mappings"][0]["action"]["arguments"]["clip"].clone()
        };
        assert_eq!(shown(world), json!(5));
        world
            .get_mut::<nightfall_clips::Clip>(entity)
            .unwrap()
            .identifiers
            .id = 8;
        assert_eq!(shown(world), json!(8));

        let error = resolve_actions(
            world,
            &mut [],
            &mut [OscMapping {
                action: mapped.action,
                ..osc("/go")
            }],
        )
        .unwrap_err();
        assert_eq!(error, "osc[0]: Clip 5 does not exist (clip.not_found)");
        world.despawn(entity);
        assert_eq!(shown(world), json!(null));
    }

    /// Verifies mappings are listed with the problem the desk found for them.
    #[test]
    fn lists_mapping_problems() {
        let mut world = World::new();
        let mapping = midi_mapping(
            None,
            "00000000000000000000000000000d01",
            MidiSource::Note {
                channel: 0,
                note: 36,
            },
            ControlBehavior::Press,
            ActionReference::new("clip.go", json!({ "clip": "missing" })),
        )
        .unwrap();
        let id = mapping.id;
        let mut midi = MidiMappings::new();
        midi.set_mappings(vec![mapping]);
        world.insert_resource(midi);
        world.insert_resource(MidiMappingDiagnostics(vec![BindingDiagnostic {
            binding_id: id,
            error: nightfall_actions::InvocationError::new("clip.not_found", "Clip is gone"),
        }]));
        let listed = list_mappings(&world);
        let row = &listed["midi_mappings"][0];
        assert_eq!(row["id"], id.simple().to_string());
        assert_eq!(row["problem"], "Clip is gone");
        assert_eq!(listed["osc_mappings"], json!([]));
    }

    /// Verifies learning holds mapping mode until it stops, and reports only touches after
    /// it began that can drive a mapping.
    #[test]
    fn learns_controls_touched_after_starting() {
        let mut world = world();
        world.resource_mut::<MappingTouchLog>().record(
            ActionSurface::Osc,
            json!({ "source": "10.0.0.2:9000", "address": "/early", "args": [] }),
        );
        let since = hold_learning(&mut world);
        assert!(world.resource::<ControllerMappingMode>().is_active());
        assert_eq!(touched_control(&world, since, LearnKind::Any), None);

        let mut log = world.resource_mut::<MappingTouchLog>();
        log.record(
            ActionSurface::Midi,
            json!({ "device": "d1", "device_name": "Pad", "source": null, "velocity": 3 }),
        );
        log.record(
            ActionSurface::Midi,
            json!({
                "device": "d1",
                "device_name": "Pad",
                "source": { "type": "Note", "data": { "channel": 0, "note": 36 } },
                "velocity": 127,
            }),
        );
        let touched = touched_control(&world, since, LearnKind::Any).unwrap();
        assert_eq!(touched["kind"], "midi");
        assert_eq!(touched["source"]["data"]["note"], 36);
        assert_eq!(touched_control(&world, since, LearnKind::Osc), None);

        world.clear_trackers();
        hold_learning(&mut world);
        assert!(
            !world.resource_ref::<ControllerMappingMode>().is_changed(),
            "renewing should not republish mapping mode"
        );

        stop_learning(&mut world);
        assert!(!world.resource::<ControllerMappingMode>().is_active());
    }
}
