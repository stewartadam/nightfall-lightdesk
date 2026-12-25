// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Decodes client command JSON into typed commands, on whichever thread submits them.
//!
//! Decoding a large command, such as a patch of a whole rig, can take longer than an engine
//! frame. A domain's decoder therefore never sees the [`World`]: it turns JSON into a
//! [`SubmitCommand`] that holds the typed command, and the engine thread only runs that step.
//! [`CommandSender`] decodes on the submitting thread, so transports need no knowledge of the
//! commands they carry.

use std::{
    collections::HashMap,
    sync::{Arc, PoisonError, RwLock},
};

use bevy_ecs::prelude::*;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::prelude::*;

/// Hands one decoded command to its domain. Runs on the engine thread after the command was
/// admitted by the [`CommandTracker`].
pub type SubmitCommand = Box<dyn FnOnce(&mut World, CommandId, UndoId) + Send>;

/// Decodes one module's command JSON, or explains why it is malformed.
type CommandDecoder = Arc<dyn Fn(&Value) -> Result<SubmitCommand, String> + Send + Sync>;

/// Command decoders by module name, such as `CueCommand`.
///
/// Clones share one table, so a [`CommandSender`] held by a transport also sees modules that
/// plugins register after the transport started.
#[derive(Resource, Clone, Default)]
pub struct CommandDecoderRegistry {
    decoders: Arc<RwLock<HashMap<String, CommandDecoder>>>,
}

impl CommandDecoderRegistry {
    /// Registers `T` under its command module. `submit` receives the decoded command on the
    /// engine thread.
    pub fn register<T>(&self, submit: fn(&mut World, CommandId, UndoId, T))
    where
        T: EngineIngressMeta + DeserializeOwned + Send + 'static,
    {
        self.register_decoder(T::COMMAND_MODULE, move |json| {
            let command = decode_client_command::<T>(json)?;
            Ok(Box::new(move |world, command_id, undo_id| {
                submit(world, command_id, undo_id, command)
            }))
        });
    }

    /// Registers a decoder under an explicit module name.
    pub(crate) fn register_decoder(
        &self,
        module: &str,
        decoder: impl Fn(&Value) -> Result<SubmitCommand, String> + Send + Sync + 'static,
    ) {
        tracing::trace!(module, "Registering command decoder");
        self.decoders
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(module.to_string(), Arc::new(decoder));
    }

    /// Decodes a command of `module`, or returns `None` when no such module is registered.
    pub fn decode(&self, module: &str, command: &Value) -> Option<Result<SubmitCommand, String>> {
        // The lock is released before decoding, so a large command never holds up another
        // client's.
        let decoder = self
            .decoders
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(module)
            .cloned()?;
        let decoded = decoder(command);
        if let Err(error) = &decoded {
            tracing::error!(module, %error, "command_decode_failed");
            tracing::debug!("Command JSON that failed: {command}");
        }
        Some(decoded)
    }
}

/// Command content on its way from a transport to the engine.
pub(crate) enum CommandPayload {
    /// Decoded by the submitting thread, or refused with the reason the client sees.
    Decoded(Result<SubmitCommand, String>),
    /// Submitted before the module was registered, as when a client reconnects while plugins
    /// are still being built. The engine decodes it on arrival.
    Undecoded(Value),
}

/// A client command queued for the engine.
pub struct QueuedCommand {
    /// Identity used to track the command through its terminal result.
    pub(crate) command_id: CommandId,
    /// Undo group owned by this command.
    pub(crate) undo_id: UndoId,
    /// Command module, such as `CueCommand`.
    pub(crate) module: String,
    /// The command's `type` tag, which the [`ClientIngressGate`] judges, or empty without one.
    pub(crate) command_type: String,
    /// The command itself.
    pub(crate) payload: CommandPayload,
    /// Where the command's feedback goes.
    pub(crate) reply_target: ReplyTarget,
    /// Surface that accepted the command.
    pub(crate) origin: CommandOrigin,
}

impl QueuedCommand {
    /// Decodes a submitted envelope as far as the registered modules allow.
    pub(crate) fn decode(envelope: CommandJsonEnvelope, decoders: &CommandDecoderRegistry) -> Self {
        let undo_id = envelope.effective_undo_id();
        let command_type = envelope
            .command
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let payload = match decoders.decode(&envelope.module, &envelope.command) {
            Some(decoded) => CommandPayload::Decoded(decoded),
            None => CommandPayload::Undecoded(envelope.command),
        };
        Self {
            command_id: envelope.command_id,
            undo_id,
            module: envelope.module,
            command_type,
            payload,
            reply_target: envelope.reply_target,
            origin: envelope.origin,
        }
    }
}

/// Decodes a client payload into `T`, naming the command module in the error
/// so a malformed payload reports which domain rejected it.
pub fn decode_client_command<T: EngineIngressMeta + DeserializeOwned>(
    json: &Value,
) -> Result<T, String> {
    T::deserialize(json).map_err(|error| format!("Failed to parse {}: {error}", T::COMMAND_MODULE))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds an envelope for `module` as a transport would.
    fn envelope(module: &str, command: Value) -> CommandJsonEnvelope {
        CommandJsonEnvelope {
            command_id: CommandId::new(),
            undo_id: None,
            module: module.to_string(),
            command,
            reply_target: ReplyTarget::ClientBroadcast,
            origin: CommandOrigin::WebUi,
        }
    }

    /// Accepts a decoded command without doing anything with it.
    fn ignore(_world: &mut World, _command_id: CommandId, _undo_id: UndoId, _: EngineCommand) {}

    /// A sender decodes on the submitting thread, including modules registered after the
    /// sender was made, so the engine receives no JSON.
    #[test]
    fn sender_decodes_before_queueing() {
        let decoders = CommandDecoderRegistry::default();
        let (tx, rx) = async_channel::unbounded();
        let sender = CommandSender::new(tx, FrameWaker::default(), decoders.clone());
        decoders.register::<EngineCommand>(ignore);

        let command = serde_json::to_value(EngineCommand::SetFps(30)).unwrap();
        std::thread::spawn(move || {
            sender
                .try_send(envelope(EngineCommand::COMMAND_MODULE, command))
                .unwrap();
        })
        .join()
        .unwrap();

        let queued = rx.try_recv().unwrap();
        assert_eq!(queued.command_type, "SetFps");
        assert!(matches!(queued.payload, CommandPayload::Decoded(Ok(_))));
    }

    /// A module no plugin registered yet keeps its JSON for the engine to decode.
    #[test]
    fn unregistered_module_stays_undecoded() {
        let json = serde_json::json!({ "type": "Later" });
        let queued = QueuedCommand::decode(
            envelope("LaterCommand", json.clone()),
            &CommandDecoderRegistry::default(),
        );
        assert!(matches!(queued.payload, CommandPayload::Undecoded(kept) if kept == json));
    }

    /// Verifies a malformed payload is rejected with the command module named.
    #[test]
    fn malformed_payload_names_the_command_module() {
        let error =
            decode_client_command::<EngineCommand>(&serde_json::json!({ "type": "NoSuchCommand" }))
                .unwrap_err();
        assert!(
            error.starts_with(&format!(
                "Failed to parse {}:",
                EngineCommand::COMMAND_MODULE
            )),
            "{error}"
        );
    }
}
