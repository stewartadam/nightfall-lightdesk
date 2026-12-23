// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Saving many MIDI and OSC mappings as one all-or-nothing change.
//!
//! A batch is checked against the mappings as they stand when the command runs, then
//! replaced by at most one MIDI and one OSC multi-mapping upsert queued together under the
//! batch's command and undo IDs. Both apply in the same frame, nothing can land between them,
//! and undo takes back the whole batch in one step.

use bevy_app::App;
use bevy_ecs::prelude::*;
use bevy_ecs::system::SystemParam;
use nightfall_actions::ActionRegistry;
use nightfall_engine::prelude::*;
use nightfall_input_midi::MidiDevices;
use nightfall_input_midi::prelude::{MidiCommand, MidiMapping, MidiMappings};
use nightfall_input_osc::prelude::{OscCommand, OscMapping, OscMappings};
use serde::{Deserialize, Serialize};

use crate::mappings::{BatchChanges, MappingState, check_batch};

/// Commands that change many controller mappings at once.
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
#[serde(tag = "type", content = "data")]
#[serde(deny_unknown_fields)]
pub enum MappingBatchCommand {
    /// Create or replace every mapping listed, all or none.
    Upsert {
        /// MIDI mappings, applied in list order.
        midi: Vec<MidiMapping>,
        /// OSC mappings, applied in list order.
        osc: Vec<OscMapping>,
        /// Which entries change a mapping that already exists rather than add one.
        changes: BatchChanges,
    },
}

impl IngressCommand for MappingBatchCommand {}

/// Registers the batch command and the expansion that turns it into mapping upserts.
pub fn build(app: &mut App) {
    register_client_command::<MappingBatchCommand>(app, Undo::Captured);
    app.add_systems(
        ApplyCommands,
        expand_mapping_batches
            .after(DeskEventSet::EvalExpansion)
            .in_set(PendingCommandExpansion),
    );
}

/// Replaces each queued mapping batch with a MIDI and an OSC multi-mapping upsert under the
/// batch's command and undo IDs, or fails the batch without queuing anything when any
/// mapping in it is wrong.
///
/// Runs in the pending command expansion stage, so undo captures the upserts as one step
/// and the batch finishes when they have. The check runs against the world as it stands, so
/// an edit that landed since the agent's own check is caught here. Only one batch expands
/// per frame and the rest wait in `held` for the next, so each is checked against the
/// mappings the one before it saved.
pub fn expand_mapping_batches(
    mut pending: ResMut<PendingCommandBuffer>,
    mut held: Local<Vec<PayloadEnvelope>>,
    state: BatchCheckState,
    mut responder: CommandResponder,
) {
    if held.is_empty() && pending.is_empty() {
        return;
    }
    let state = state.borrow();
    let mut queued = std::mem::take(&mut *held);
    queued.extend(pending.drain());
    let mut kept = Vec::with_capacity(queued.len());
    let mut expanded = false;
    for envelope in queued {
        if expanded && envelope.payload.as_any().is::<MappingBatchCommand>() {
            held.push(envelope);
            continue;
        }
        let Some(MappingBatchCommand::Upsert {
            mut midi,
            osc,
            changes,
        }) = envelope
            .payload
            .as_any()
            .downcast_ref::<MappingBatchCommand>()
            .cloned()
        else {
            kept.push(envelope);
            continue;
        };
        let command_id = envelope.command_id;
        let result = match check_batch(state, &mut midi, &osc, &changes, |_| Ok(())) {
            Ok(_) => {
                expanded = true;
                let mut upserts: Vec<DynEnginePayload> = Vec::new();
                if !midi.is_empty() {
                    upserts.push(Box::new(MidiCommand::UpsertMappings(midi)));
                }
                if !osc.is_empty() {
                    upserts.push(Box::new(OscCommand::UpsertMappings(osc)));
                }
                let count = upserts.len();
                kept.extend(upserts.into_iter().map(|upsert| {
                    PayloadEnvelope::with_context(command_id, envelope.undo_id, upsert)
                }));
                if count == 0 {
                    responder.succeed(command_id)
                } else {
                    responder.expect_completions(command_id, count)
                }
            }
            Err(message) => responder.fail(
                command_id,
                CommandError::new("agent.mapping_batch_invalid", message),
            ),
        };
        if let Err(error) = result {
            tracing::error!(%command_id, %error, "mapping_batch_completion_failed");
        }
    }
    for envelope in kept {
        pending.push(envelope);
    }
}

/// The mapping state a batch is checked against when it expands.
#[derive(SystemParam)]
pub struct BatchCheckState<'w> {
    /// Registered actions.
    registry: Option<Res<'w, ActionRegistry>>,
    /// Saved MIDI mappings and devices.
    midi: Option<Res<'w, MidiMappings>>,
    /// Saved OSC mappings.
    osc: Option<Res<'w, OscMappings>>,
    /// Connected MIDI units.
    devices: Option<Res<'w, MidiDevices>>,
}

impl BatchCheckState<'_> {
    /// Borrows the state in the form the batch check reads.
    fn borrow(&self) -> MappingState<'_> {
        MappingState {
            registry: self.registry.as_deref(),
            midi: self.midi.as_deref(),
            osc: self.osc.as_deref(),
            devices: self.devices.as_deref(),
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy_ecs::message::Messages;
    use bevy_ecs::system::RunSystemOnce;

    use super::*;
    use crate::mappings::tests::{PAD, batch_world, note, osc};

    /// Builds a world that can run the expansion: the mapping resources of `batch_world`
    /// plus command tracking.
    fn expansion_world() -> World {
        let mut world = batch_world();
        world.init_resource::<CommandTracker>();
        world.init_resource::<PendingCommandBuffer>();
        world.init_resource::<Messages<CommandResult>>();
        world.init_resource::<Messages<CommandReply>>();
        world.init_resource::<Messages<FinishedCommand>>();
        world.init_resource::<Messages<CommandNoticeReply>>();
        let (sender, _receiver) = async_channel::unbounded();
        world.insert_resource(ClientEventSink::new(sender));
        world
    }

    /// Registers `command` as received and queues it for expansion, returning its envelope's
    /// command and undo IDs.
    fn queue(world: &mut World, command: MappingBatchCommand) -> (CommandId, UndoId) {
        let envelope = CommandEnvelope::new(command, CommandOrigin::Cli, ReplyTarget::Detached);
        world
            .resource_mut::<CommandTracker>()
            .register(&envelope)
            .unwrap();
        world
            .resource_mut::<PendingCommandBuffer>()
            .push(PayloadEnvelope::with_context(
                envelope.command_id,
                envelope.undo_id,
                Box::new(envelope.command.clone()),
            ));
        (envelope.command_id, envelope.undo_id)
    }

    /// Verifies a valid batch becomes one MIDI and one OSC upsert carrying every mapping,
    /// both under the batch's command and undo IDs, so they apply and undo together.
    #[test]
    fn valid_batch_becomes_one_upsert_per_kind() {
        let mut world = expansion_world();
        let (command_id, undo_id) = queue(
            &mut world,
            MappingBatchCommand::Upsert {
                midi: vec![note(PAD, 36), note(PAD, 37)],
                osc: vec![osc("/go")],
                changes: BatchChanges::default(),
            },
        );
        world.run_system_once(expand_mapping_batches).unwrap();

        let queued = world.resource_mut::<PendingCommandBuffer>().drain();
        assert_eq!(queued.len(), 2);
        assert!(
            queued.iter().all(|envelope| {
                envelope.command_id == command_id && envelope.undo_id == undo_id
            })
        );
        let Some(MidiCommand::UpsertMappings(midi)) =
            queued[0].payload.as_any().downcast_ref::<MidiCommand>()
        else {
            panic!("expected a MIDI upsert first");
        };
        assert_eq!(midi.len(), 2);
        assert!(matches!(
            queued[1].payload.as_any().downcast_ref::<OscCommand>(),
            Some(OscCommand::UpsertMappings(osc)) if osc.len() == 1
        ));
        assert!(world.resource::<CommandTracker>().is_active(command_id));
    }

    /// Verifies two batches queued in one frame expand one per frame, so the second is
    /// checked only once the first has been queued to apply.
    #[test]
    fn second_batch_waits_for_the_next_frame() {
        let mut world = expansion_world();
        let expand = world.register_system(expand_mapping_batches);
        let batch = || MappingBatchCommand::Upsert {
            midi: vec![note(PAD, 36)],
            osc: Vec::new(),
            changes: BatchChanges::default(),
        };
        let (first, _) = queue(&mut world, batch());
        let (second, _) = queue(&mut world, batch());

        world.run_system(expand).unwrap();
        let queued = world.resource_mut::<PendingCommandBuffer>().drain();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].command_id, first);

        world.run_system(expand).unwrap();
        let queued = world.resource_mut::<PendingCommandBuffer>().drain();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].command_id, second);
    }

    /// Verifies a batch that became wrong since the agent checked it, here because the OSC
    /// mapping it changes no longer exists, fails as a whole and queues nothing.
    #[test]
    fn invalid_batch_fails_and_queues_nothing() {
        let mut world = expansion_world();
        let changed = osc("/stop");
        let (command_id, _) = queue(
            &mut world,
            MappingBatchCommand::Upsert {
                midi: vec![note(PAD, 36)],
                osc: vec![changed],
                changes: BatchChanges {
                    midi: Vec::new(),
                    osc: vec![0],
                },
            },
        );
        world.run_system_once(expand_mapping_batches).unwrap();

        assert!(world.resource::<PendingCommandBuffer>().is_empty());
        assert!(!world.resource::<CommandTracker>().is_active(command_id));
        let result = world
            .resource_mut::<Messages<CommandResult>>()
            .drain()
            .find(|result| result.command_id == command_id)
            .expect("the batch reports a result");
        let CommandOutcome::Failed(error) = result.outcome else {
            panic!("expected a failure, got {:?}", result.outcome);
        };
        assert!(error.message.starts_with("osc[0]:"), "{}", error.message);
    }
}
