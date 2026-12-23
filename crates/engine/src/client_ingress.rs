// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Dispatches transport-neutral client ingress into domain registrations.
//!
//! Client commands arrive already decoded by [`CommandSender`]. This module tracks them, refuses
//! what a read-only engine does not accept, and hands the rest to the domain that registered
//! their module. Updates still arrive as JSON, because they are small.

use std::collections::HashSet;

use async_channel::Receiver;
use bevy_ecs::prelude::*;

use crate::command_decoding::CommandPayload;
use crate::prelude::*;

/// Error code of a client command refused because the engine is read-only.
pub const READ_ONLY_COMMAND_ERROR: &str = "ingress.read_only";

/// Decides which client commands and updates the engine accepts while it is read-only.
///
/// A backup that mirrors another engine sets a read-only reason, so its clients can watch the
/// show but cannot change it. Commands and updates that only ask for state stay accepted; their
/// owning domains mark them with [`allow_command_while_read_only`] and
/// [`allow_update_while_read_only`].
#[derive(Resource, Debug, Default)]
pub struct ClientIngressGate {
    read_only_reason: Option<String>,
    query_commands: HashSet<(String, String)>,
    query_updates: HashSet<String>,
}

impl ClientIngressGate {
    /// Makes client ingress read-only with the reason clients see, or writable again with `None`.
    pub fn set_read_only(&mut self, reason: Option<String>) {
        self.read_only_reason = reason;
    }

    /// Returns why client ingress is read-only, or `None` while it accepts changes.
    pub fn read_only_reason(&self) -> Option<&str> {
        self.read_only_reason.as_deref()
    }

    /// Returns whether a client command is accepted, judged by its module and `type` tag.
    pub fn admits_command(&self, module: &str, command_type: &str) -> bool {
        if self.read_only_reason.is_none() {
            return true;
        }
        self.query_commands
            .contains(&(module.to_string(), command_type.to_string()))
    }

    /// Returns whether a client update from `module` is accepted.
    pub fn admits_update(&self, module: &str) -> bool {
        self.read_only_reason.is_none() || self.query_updates.contains(module)
    }
}

/// Marks a command that only reads state, so clients may still send it while the engine is
/// read-only.
pub fn allow_command_while_read_only(
    app: &mut bevy_app::App,
    module: &'static str,
    command_type: &'static str,
) {
    app.world_mut()
        .get_resource_or_init::<ClientIngressGate>()
        .query_commands
        .insert((module.to_string(), command_type.to_string()));
}

/// Marks an update that only subscribes to or requests state, so clients may still send it while
/// the engine is read-only.
pub fn allow_update_while_read_only(app: &mut bevy_app::App, module: &'static str) {
    app.world_mut()
        .get_resource_or_init::<ClientIngressGate>()
        .query_updates
        .insert(module.to_string());
}

/// Engine-side end of the channel that [`CommandSender`] queues client commands on.
#[derive(Resource)]
pub(crate) struct QueuedCommandReceiver(pub(crate) Receiver<QueuedCommand>);

/// Channel receiver for high-frequency updates that intentionally have no command lifecycle.
#[derive(Resource)]
pub struct UpdateJsonEnvelopeReceiver(pub Receiver<UpdateJsonEnvelope>);

/// Dispatches untracked updates through domain registrations without creating command state.
pub fn process_update_json_envelopes(world: &mut World) {
    let envelopes = {
        let Some(receiver) = world.get_resource_mut::<UpdateJsonEnvelopeReceiver>() else {
            return;
        };
        let mut envelopes = Vec::new();
        while let Ok(envelope) = receiver.0.try_recv() {
            envelopes.push(envelope);
        }
        envelopes
    };

    for envelope in envelopes {
        let module = envelope.module;
        let update = envelope.update;
        let sender = envelope.sender;
        let registered = world
            .resource::<UpdateDeserializerRegistry>()
            .contains(&module);
        if !registered {
            tracing::warn!(%module, "no_update_deserializer_registered");
            continue;
        }
        if world
            .get_resource::<ClientIngressGate>()
            .is_some_and(|gate| !gate.admits_update(&module))
        {
            tracing::trace!(%module, "read_only_update_dropped");
            continue;
        }
        let forwarded =
            crate::command_forwarding::forwards_update(world, &module).then(|| update.clone());
        let applied = world.resource_scope(|world, registry: Mut<UpdateDeserializerRegistry>| {
            let Some(deserializer) = registry.get(&module) else {
                return false;
            };
            match deserializer(world, update, sender) {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!(%module, %error, "update_deserialize_failed");
                    false
                }
            }
        });
        if applied && let Some(forwarded) = forwarded {
            crate::command_forwarding::record_forwarded_update(world, module, forwarded);
        }
    }
}

/// Admits queued client commands and hands each decoded command to its domain.
///
/// Commands are lifecycle-tracked before anything else can fail, so unknown modules, malformed
/// payloads and read-only refusals all answer the client with a correlated failure instead of
/// being dropped.
pub fn process_queued_commands(world: &mut World) {
    let commands: Vec<QueuedCommand> = {
        let Some(receiver) = world.get_resource::<QueuedCommandReceiver>() else {
            return;
        };
        std::iter::from_fn(|| receiver.0.try_recv().ok()).collect()
    };
    if commands.is_empty() {
        return;
    }
    tracing::trace!(count = commands.len(), "commands_received");

    for command in commands {
        let QueuedCommand {
            command_id,
            undo_id,
            module,
            command_type,
            payload,
            reply_target,
            origin,
        } = command;

        let registration = world.resource_mut::<CommandTracker>().register_context(
            command_id,
            undo_id,
            origin,
            reply_target,
        );
        if let Err(error) = registration {
            tracing::warn!(
                command_id = %command_id,
                module = %module,
                error = %error,
                "duplicate_command_rejected"
            );
            continue;
        }

        let read_only_refusal = world
            .get_resource::<ClientIngressGate>()
            .filter(|gate| !gate.admits_command(&module, &command_type))
            .and_then(|gate| gate.read_only_reason().map(str::to_string));
        if let Some(reason) = read_only_refusal {
            tracing::debug!(
                command_id = %command_id,
                module = %module,
                %command_type,
                "read_only_command_refused"
            );
            finish_command_in_world(
                world,
                command_id,
                CommandOutcome::failed(CommandError::new(READ_ONLY_COMMAND_ERROR, reason)),
            )
            .expect("newly registered read-only command should finish once");
            continue;
        }

        let decoded = match payload {
            CommandPayload::Decoded(decoded) => Some(decoded),
            CommandPayload::Undecoded(command) => world
                .resource::<CommandDecoderRegistry>()
                .decode(&module, &command),
        };
        match decoded {
            Some(Ok(submit)) => {
                submit(world, command_id, undo_id);
                tracing::trace!(%command_id, %undo_id, %module, "command_dispatched");
            }
            Some(Err(error)) => {
                finish_command_in_world(
                    world,
                    command_id,
                    CommandOutcome::failed(CommandError::new(
                        "ingress.invalid_command_payload",
                        format!("Unable to deserialize {module} command: {error}"),
                    )),
                )
                .expect("newly registered invalid command should finish once");
            }
            None => {
                tracing::warn!(%command_id, %module, "no_decoder_registered");
                finish_command_in_world(
                    world,
                    command_id,
                    CommandOutcome::failed(CommandError::new(
                        "ingress.unknown_command_module",
                        format!("No command handler is registered for module {module}"),
                    )),
                )
                .expect("newly registered unroutable command should finish once");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Creates a world containing only the resources required by inbound dispatch tests.
    fn inbound_world() -> (World, CommandSender) {
        let mut world = World::new();
        let decoders = CommandDecoderRegistry::default();
        world.insert_resource(decoders.clone());
        world.init_resource::<CommandTracker>();
        world.init_resource::<Messages<CommandResult>>();
        world.init_resource::<Messages<CommandReply>>();
        world.init_resource::<Messages<FinishedCommand>>();
        let (sender, receiver) = async_channel::unbounded();
        world.insert_resource(QueuedCommandReceiver(receiver));
        let sender = CommandSender::new(sender, FrameWaker::default(), decoders);
        (world, sender)
    }

    /// Verifies update ingress dispatches without registering a command lifecycle and hands the
    /// domain the session that sent the update.
    #[test]
    fn update_ingress_dispatches_without_command_tracking() {
        let mut world = World::new();
        world.init_resource::<UpdateDeserializerRegistry>();
        world.init_resource::<CommandTracker>();
        world.init_resource::<Messages<TestUpdate>>();
        world.resource_mut::<UpdateDeserializerRegistry>().register(
            "TestUpdate",
            |world, value, sender| {
                let value =
                    serde_json::from_value::<u32>(value).map_err(|error| error.to_string())?;
                world.write_message(TestUpdate(value, sender));
                Ok(())
            },
        );
        let (sender, receiver) = async_channel::unbounded();
        world.insert_resource(UpdateJsonEnvelopeReceiver(receiver));
        sender
            .try_send(UpdateJsonEnvelope {
                module: "TestUpdate".to_string(),
                update: serde_json::json!(42),
                sender: Audience::Client(ClientId(9)),
            })
            .unwrap();

        process_update_json_envelopes(&mut world);

        assert_eq!(world.resource::<CommandTracker>().active_count(), 0);
        let updates = world
            .resource_mut::<Messages<TestUpdate>>()
            .drain()
            .collect::<Vec<_>>();
        assert_eq!(updates, vec![TestUpdate(42, Audience::Client(ClientId(9)))]);
    }

    /// Focused update message proving domain deserializer dispatch and sender identity.
    #[derive(Clone, Debug, Message, PartialEq, Eq)]
    struct TestUpdate(u32, Audience);

    /// Creates an inbound command envelope with a deterministic module and identity.
    fn envelope(module: &str, command: serde_json::Value) -> CommandJsonEnvelope {
        CommandJsonEnvelope {
            command_id: CommandId::new(),
            undo_id: None,
            module: module.to_string(),
            command,
            reply_target: ReplyTarget::ClientBroadcast,
            origin: CommandOrigin::WebUi,
        }
    }

    /// Drains terminal results written during one inbound processing pass.
    fn drain_results(world: &mut World) -> Vec<CommandResult> {
        world
            .resource_mut::<Messages<CommandResult>>()
            .drain()
            .collect()
    }

    /// Verifies that an unknown module returns a correlated failure and remains tracked for forwarding.
    #[test]
    fn unknown_module_returns_failure() {
        let (mut world, sender) = inbound_world();
        let envelope = envelope("MissingCommand", serde_json::json!({}));
        let command_id = envelope.command_id;
        sender.try_send(envelope).unwrap();

        process_queued_commands(&mut world);

        assert!(!world.resource::<CommandTracker>().is_active(command_id));
        let results = drain_results(&mut world);
        assert_eq!(results.len(), 1);
        assert!(matches!(
            &results[0].outcome,
            CommandOutcome::Failed(error) if error.code == "ingress.unknown_command_module"
        ));
    }

    /// Verifies that domain deserialization failures return a correlated terminal failure.
    #[test]
    fn deserializer_failure_returns_failure() {
        let (mut world, sender) = inbound_world();
        world
            .resource::<CommandDecoderRegistry>()
            .register_decoder("BrokenCommand", |_json| Err("invalid shape".to_string()));
        let envelope = envelope("BrokenCommand", serde_json::json!({ "bad": true }));
        let command_id = envelope.command_id;
        sender.try_send(envelope).unwrap();

        process_queued_commands(&mut world);

        let results = drain_results(&mut world);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].command_id, command_id);
        assert!(matches!(
            &results[0].outcome,
            CommandOutcome::Failed(error) if error.message.contains("invalid shape")
        ));
    }

    /// Verifies a command queued before its module was registered is decoded when the engine
    /// receives it, so a client that reconnects during startup is still answered.
    #[test]
    fn command_queued_before_registration_is_decoded_on_arrival() {
        let (mut world, sender) = inbound_world();
        world.init_resource::<Messages<TestUpdate>>();
        sender
            .try_send(envelope("LateCommand", serde_json::json!(7)))
            .unwrap();
        world
            .resource::<CommandDecoderRegistry>()
            .register_decoder("LateCommand", |json| {
                let value = json.as_u64().unwrap_or_default() as u32;
                Ok(Box::new(move |world, _, _| {
                    world.write_message(TestUpdate(value, Audience::All));
                }))
            });

        process_queued_commands(&mut world);

        assert!(drain_results(&mut world).is_empty());
        let submitted = world
            .resource_mut::<Messages<TestUpdate>>()
            .drain()
            .map(|update| update.0)
            .collect::<Vec<_>>();
        assert_eq!(submitted, vec![7]);
    }

    /// Verifies that duplicate command identity is not dispatched or given a second result.
    #[test]
    fn duplicate_command_identity_is_rejected() {
        let (mut world, sender) = inbound_world();
        world
            .resource::<CommandDecoderRegistry>()
            .register_decoder("ValidCommand", |_json| Ok(Box::new(|_, _, _| {})));
        let envelope = envelope("ValidCommand", serde_json::json!({}));
        sender.try_send(envelope.clone()).unwrap();
        sender.try_send(envelope).unwrap();

        process_queued_commands(&mut world);

        assert!(drain_results(&mut world).is_empty());
        assert_eq!(world.resource::<CommandTracker>().active_count(), 1);
    }

    /// Verifies a read-only engine refuses changes with the gate's reason before any domain sees
    /// them, still dispatches commands marked as queries, and accepts everything once writable.
    #[test]
    fn read_only_gate_refuses_changes_and_admits_queries() {
        let (mut world, sender) = inbound_world();
        world.init_resource::<Messages<TestUpdate>>();
        world
            .resource::<CommandDecoderRegistry>()
            .register_decoder("ShowCommand", |json| {
                let value = json["data"].as_u64().unwrap_or_default() as u32;
                Ok(Box::new(move |world, _, _| {
                    world.write_message(TestUpdate(value, Audience::All));
                }))
            });
        let mut gate = ClientIngressGate::default();
        gate.query_commands
            .insert(("ShowCommand".to_string(), "Read".to_string()));
        gate.set_read_only(Some("Tracking the primary".to_string()));
        world.insert_resource(gate);

        let change = envelope(
            "ShowCommand",
            serde_json::json!({ "type": "Change", "data": 1 }),
        );
        let change_id = change.command_id;
        sender.try_send(change).unwrap();
        sender
            .try_send(envelope(
                "ShowCommand",
                serde_json::json!({ "type": "Read", "data": 2 }),
            ))
            .unwrap();
        process_queued_commands(&mut world);

        let results = drain_results(&mut world);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].command_id, change_id);
        assert!(matches!(
            &results[0].outcome,
            CommandOutcome::Failed(error)
                if error.code == READ_ONLY_COMMAND_ERROR && error.message == "Tracking the primary"
        ));
        let dispatched = world
            .resource_mut::<Messages<TestUpdate>>()
            .drain()
            .map(|update| update.0)
            .collect::<Vec<_>>();
        assert_eq!(dispatched, vec![2]);

        world
            .resource_mut::<ClientIngressGate>()
            .set_read_only(None);
        sender
            .try_send(envelope(
                "ShowCommand",
                serde_json::json!({ "type": "Change", "data": 3 }),
            ))
            .unwrap();
        process_queued_commands(&mut world);
        let dispatched = world
            .resource_mut::<Messages<TestUpdate>>()
            .drain()
            .map(|update| update.0)
            .collect::<Vec<_>>();
        assert_eq!(dispatched, vec![3]);
    }

    /// Verifies a read-only engine drops updates that change state but still dispatches updates
    /// marked as requests for state.
    #[test]
    fn read_only_gate_drops_changing_updates() {
        let mut world = World::new();
        world.init_resource::<UpdateDeserializerRegistry>();
        world.init_resource::<Messages<TestUpdate>>();
        for module in ["FaderMove", "Subscribe"] {
            world.resource_mut::<UpdateDeserializerRegistry>().register(
                module,
                |world, value, sender| {
                    let value =
                        serde_json::from_value::<u32>(value).map_err(|error| error.to_string())?;
                    world.write_message(TestUpdate(value, sender));
                    Ok(())
                },
            );
        }
        let mut gate = ClientIngressGate::default();
        gate.query_updates.insert("Subscribe".to_string());
        gate.set_read_only(Some("Tracking the primary".to_string()));
        world.insert_resource(gate);
        let (sender, receiver) = async_channel::unbounded();
        world.insert_resource(UpdateJsonEnvelopeReceiver(receiver));
        for (module, value) in [("FaderMove", 1), ("Subscribe", 2)] {
            sender
                .try_send(UpdateJsonEnvelope {
                    module: module.to_string(),
                    update: serde_json::json!(value),
                    sender: Audience::All,
                })
                .unwrap();
        }

        process_update_json_envelopes(&mut world);

        let dispatched = world
            .resource_mut::<Messages<TestUpdate>>()
            .drain()
            .map(|update| update.0)
            .collect::<Vec<_>>();
        assert_eq!(dispatched, vec![2]);
    }
}
