// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Registration helpers that lower actions onto the existing command and update paths.
//!
//! Actions are bindable entry points, not a separate execution mechanism. Discrete actions
//! become tracked, undoable ingress commands; continuous actions become untracked update
//! messages. Domains describe the mapping from typed arguments to their own command or
//! update types and never mutate the world from an action invoker directly.

use bevy_app::{App, Update};
use bevy_ecs::prelude::{Message, World};
use bevy_ecs::schedule::{IntoScheduleConfigs, SystemCondition};
use nightfall::prelude::HasIdentifiers;
use nightfall_engine::prelude::{
    CommandId, CommandOrigin, CommandTracker, DataProvider, IngressCommand, PayloadEnvelope,
    PendingCommandBuffer, ReplyTarget, UndoId,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::descriptor::{ActionDescriptor, ActionInputKind, ActionObjectKind};
use crate::feedback::ActionFeedback;
use crate::invocation::{ActionInput, ActionInvocation, InvocationDispatch, InvocationError};
use crate::registry::ActionRegistry;
use crate::targets::{ActionTargetTracking, ActionTargets, mark_action_targets_changed};

/// Submits one ingress command on behalf of an action invocation.
///
/// The command is registered with the command tracker under an automation origin and
/// queued through the pending command buffer, so it receives the same undo capture,
/// lifecycle tracking, and result reporting as commands sent by the Web UI.
pub fn submit_command<C>(
    world: &mut World,
    invocation: &ActionInvocation,
    command: C,
) -> Result<CommandId, InvocationError>
where
    C: IngressCommand + Clone + 'static,
{
    let command_id = CommandId::new();
    submit_tracked(
        world,
        invocation,
        command_id,
        UndoId::from(command_id),
        command,
    )
}

/// Submits one ingress command on behalf of an action invocation inside an existing undo step.
///
/// Behaves like [`submit_command`], but records the command under `undo_id`, so an action that
/// lowers to several commands can pass the same ID to each and have them undo together.
pub fn submit_command_in_undo_step<C>(
    world: &mut World,
    invocation: &ActionInvocation,
    undo_id: UndoId,
    command: C,
) -> Result<CommandId, InvocationError>
where
    C: IngressCommand + Clone + 'static,
{
    submit_tracked(world, invocation, CommandId::new(), undo_id, command)
}

/// Registers `command` with the command tracker under an automation origin and queues it.
fn submit_tracked<C>(
    world: &mut World,
    invocation: &ActionInvocation,
    command_id: CommandId,
    undo_id: UndoId,
    command: C,
) -> Result<CommandId, InvocationError>
where
    C: IngressCommand + Clone + 'static,
{
    world
        .get_resource_mut::<CommandTracker>()
        .ok_or_else(|| {
            InvocationError::new(
                "action.command_tracker_unavailable",
                "Command tracking is unavailable",
            )
        })?
        .register_context(
            command_id,
            undo_id,
            CommandOrigin::Automation {
                surface: invocation.surface.label().to_string(),
                source: invocation.source.clone(),
                hold_id: invocation.hold_id.map(|id| id.0),
            },
            ReplyTarget::ClientBroadcast,
        )
        .map_err(|error| {
            InvocationError::new(
                "action.command_registration_failed",
                format!("Unable to register command: {error}"),
            )
        })?;
    world
        .get_resource_mut::<PendingCommandBuffer>()
        .ok_or_else(|| {
            InvocationError::new(
                "action.command_queue_unavailable",
                "Command queue is unavailable",
            )
        })?
        .push(PayloadEnvelope::with_context(
            command_id,
            undo_id,
            Box::new(command),
        ));
    Ok(command_id)
}

/// App-level registration helpers used by domain plugins to expose bindable actions.
///
/// Every helper initializes the [`ActionRegistry`] on first use, so domain plugins do not
/// depend on plugin ordering relative to [`crate::ActionsPlugin`].
pub trait ActionAppExt {
    /// Registers an action with a custom invoker.
    ///
    /// Reserve this for actions that orchestrate around the command path, and route any
    /// discrete work through [`submit_command`].
    fn register_action<A, F>(&mut self, descriptor: ActionDescriptor, invoker: F) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        F: Fn(&mut World, A, &ActionInvocation) -> Result<InvocationDispatch, InvocationError>
            + Send
            + Sync
            + 'static;

    /// Registers a trigger action that lowers its arguments to one tracked ingress command.
    ///
    /// # Panics
    ///
    /// Panics when the descriptor does not declare trigger input.
    fn register_command_action<A, C, F>(
        &mut self,
        descriptor: ActionDescriptor,
        lower: F,
    ) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        C: IngressCommand + Clone + 'static,
        F: Fn(&World, A) -> Result<C, InvocationError> + Send + Sync + 'static;

    /// Registers a momentary action that lowers each press and release to one tracked command.
    ///
    /// `lower` receives `true` for the press edge and `false` for the release edge, so a
    /// held control such as a fader button or MIDI pad drives one command per edge.
    ///
    /// # Panics
    ///
    /// Panics when the descriptor does not declare momentary input.
    fn register_momentary_command_action<A, C, F>(
        &mut self,
        descriptor: ActionDescriptor,
        lower: F,
    ) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        C: IngressCommand + Clone + 'static,
        F: Fn(&World, A, bool) -> Result<C, InvocationError> + Send + Sync + 'static;

    /// Registers how to read an absolute action's current normalized level, enabling Flash.
    ///
    /// # Panics
    ///
    /// Panics when the action is not registered yet or is not absolute.
    fn register_flash_level<A, F>(&mut self, action_id: &str, reader: F) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        F: Fn(&World, A) -> Result<Option<f32>, InvocationError> + Send + Sync + 'static;

    /// Registers how to read the live state of an action's target for controls bound to it.
    ///
    /// # Panics
    ///
    /// Panics when the action is not registered yet.
    fn register_action_feedback<A, F>(&mut self, action_id: &str, reader: F) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        F: Fn(&World, A) -> Result<ActionFeedback, InvocationError> + Send + Sync + 'static;

    /// Registers an absolute action that lowers each normalized value to an untracked update.
    ///
    /// Continuous hardware input is live performance state, so updates bypass undo capture.
    ///
    /// # Panics
    ///
    /// Panics when the descriptor does not declare absolute input.
    fn register_update_action<A, U, F>(
        &mut self,
        descriptor: ActionDescriptor,
        lower: F,
    ) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        U: Message,
        F: Fn(&World, A, f32) -> Result<U, InvocationError> + Send + Sync + 'static;

    /// Registers a deterministic capability for an already registered action.
    fn register_action_capability<A, C, F>(
        &mut self,
        action_id: &str,
        name: &'static str,
        capability: F,
    ) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        C: Send + Sync + 'static,
        F: Fn(A) -> Result<C, InvocationError> + Send + Sync + 'static;

    /// Registers the read-only validator for arguments addressing one object kind.
    ///
    /// See [`ActionRegistry::register_target_validator`]. Pair it with
    /// [`Self::invalidate_action_targets_when`] so binding diagnostics follow the state the
    /// validator reads.
    fn register_action_target_validator<T, F>(
        &mut self,
        kind: ActionObjectKind,
        validator: F,
    ) -> &mut Self
    where
        T: DeserializeOwned + 'static,
        F: Fn(&World, T) -> Result<(), InvocationError> + Send + Sync + 'static;

    /// Registers how one object kind translates between operator-facing IDs and stored UIDs.
    ///
    /// See [`ActionRegistry::register_identifier_translation`].
    fn register_identifier_translation<I>(
        &mut self,
        kind: ActionObjectKind,
        resolve_uid: impl Fn(&World, I) -> Option<Uuid> + Send + Sync + 'static,
        resolve_id: impl Fn(&World, Uuid) -> Option<I> + Send + Sync + 'static,
    ) -> &mut Self
    where
        I: Serialize + DeserializeOwned + 'static;

    /// Registers the identifier translation of an object kind whose objects live in a
    /// [`DataProvider`], which already looks objects up by ID and by UID.
    fn register_dataprovider_identifier_translation<T>(
        &mut self,
        kind: ActionObjectKind,
    ) -> &mut Self
    where
        T: HasIdentifiers + Send + Sync + 'static;

    /// Marks [`ActionTargets`] changed on frames where `condition` holds.
    ///
    /// Domains pass a cheap change-detection condition over the state their target
    /// validators read, such as `resource_exists_and_changed::<DataProvider<Master>>`, so
    /// binding diagnostics are recomputed only when targets may have appeared or vanished.
    fn invalidate_action_targets_when<M>(
        &mut self,
        condition: impl SystemCondition<M> + 'static,
    ) -> &mut Self;
}

impl ActionAppExt for App {
    fn register_action_target_validator<T, F>(
        &mut self,
        kind: ActionObjectKind,
        validator: F,
    ) -> &mut Self
    where
        T: DeserializeOwned + 'static,
        F: Fn(&World, T) -> Result<(), InvocationError> + Send + Sync + 'static,
    {
        self.init_resource::<ActionRegistry>();
        self.world_mut()
            .resource_mut::<ActionRegistry>()
            .register_target_validator::<T, F>(kind, validator);
        self
    }

    fn register_identifier_translation<I>(
        &mut self,
        kind: ActionObjectKind,
        resolve_uid: impl Fn(&World, I) -> Option<Uuid> + Send + Sync + 'static,
        resolve_id: impl Fn(&World, Uuid) -> Option<I> + Send + Sync + 'static,
    ) -> &mut Self
    where
        I: Serialize + DeserializeOwned + 'static,
    {
        self.init_resource::<ActionRegistry>();
        self.world_mut()
            .resource_mut::<ActionRegistry>()
            .register_identifier_translation(kind, resolve_uid, resolve_id);
        self
    }

    fn register_dataprovider_identifier_translation<T>(
        &mut self,
        kind: ActionObjectKind,
    ) -> &mut Self
    where
        T: HasIdentifiers + Send + Sync + 'static,
    {
        self.register_identifier_translation(
            kind,
            |world, id: u32| {
                let objects = world.get_resource::<DataProvider<T>>()?;
                objects
                    .from_id(id)
                    .ok()
                    .map(|object| object.identifiers().uid)
            },
            |world, uid| {
                let objects = world.get_resource::<DataProvider<T>>()?;
                objects.get(uid).ok().map(|object| object.identifiers().id)
            },
        )
    }

    fn invalidate_action_targets_when<M>(
        &mut self,
        condition: impl SystemCondition<M> + 'static,
    ) -> &mut Self {
        self.init_resource::<ActionTargets>();
        self.add_systems(
            Update,
            mark_action_targets_changed
                .run_if(condition)
                .in_set(ActionTargetTracking),
        )
    }

    fn register_action<A, F>(&mut self, descriptor: ActionDescriptor, invoker: F) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        F: Fn(&mut World, A, &ActionInvocation) -> Result<InvocationDispatch, InvocationError>
            + Send
            + Sync
            + 'static,
    {
        self.init_resource::<ActionRegistry>();
        self.world_mut()
            .resource_mut::<ActionRegistry>()
            .register(descriptor, invoker);
        self
    }

    fn register_command_action<A, C, F>(
        &mut self,
        descriptor: ActionDescriptor,
        lower: F,
    ) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        C: IngressCommand + Clone + 'static,
        F: Fn(&World, A) -> Result<C, InvocationError> + Send + Sync + 'static,
    {
        assert_eq!(
            descriptor.input,
            ActionInputKind::Trigger,
            "command action '{}' must declare trigger input",
            descriptor.id.as_str()
        );
        self.register_action::<A, _>(descriptor, move |world, arguments, invocation| {
            let command = lower(world, arguments)?;
            let command_id = submit_command(world, invocation, command)?;
            Ok(InvocationDispatch::Submitted { command_id })
        })
    }

    fn register_momentary_command_action<A, C, F>(
        &mut self,
        descriptor: ActionDescriptor,
        lower: F,
    ) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        C: IngressCommand + Clone + 'static,
        F: Fn(&World, A, bool) -> Result<C, InvocationError> + Send + Sync + 'static,
    {
        assert_eq!(
            descriptor.input,
            ActionInputKind::Momentary,
            "momentary command action '{}' must declare momentary input",
            descriptor.id.as_str()
        );
        self.register_action::<A, _>(descriptor, move |world, arguments, invocation| {
            let pressed = match invocation.input {
                ActionInput::Press => true,
                ActionInput::Release => false,
                input => {
                    return Err(InvocationError::new(
                        "action.input_mismatch",
                        format!("Momentary actions cannot consume {input:?} input"),
                    ));
                }
            };
            let command = lower(world, arguments, pressed)?;
            let command_id = submit_command(world, invocation, command)?;
            Ok(InvocationDispatch::Submitted { command_id })
        })
    }

    fn register_flash_level<A, F>(&mut self, action_id: &str, reader: F) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        F: Fn(&World, A) -> Result<Option<f32>, InvocationError> + Send + Sync + 'static,
    {
        self.init_resource::<ActionRegistry>();
        self.world_mut()
            .resource_mut::<ActionRegistry>()
            .register_flash_level::<A, F>(action_id, reader);
        self
    }

    fn register_action_feedback<A, F>(&mut self, action_id: &str, reader: F) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        F: Fn(&World, A) -> Result<ActionFeedback, InvocationError> + Send + Sync + 'static,
    {
        self.init_resource::<ActionRegistry>();
        self.world_mut()
            .resource_mut::<ActionRegistry>()
            .register_feedback::<A, F>(action_id, reader);
        self
    }

    fn register_update_action<A, U, F>(
        &mut self,
        descriptor: ActionDescriptor,
        lower: F,
    ) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        U: Message,
        F: Fn(&World, A, f32) -> Result<U, InvocationError> + Send + Sync + 'static,
    {
        assert_eq!(
            descriptor.input,
            ActionInputKind::Absolute,
            "update action '{}' must declare absolute input",
            descriptor.id.as_str()
        );
        self.register_action::<A, _>(descriptor, move |world, arguments, invocation| {
            let value = invocation.scalar_value().ok_or_else(|| {
                InvocationError::new(
                    "action.scalar_required",
                    "Absolute actions require a scalar input value",
                )
            })?;
            let update = lower(world, arguments, value)?;
            if world
                .get_resource::<bevy_ecs::message::Messages<U>>()
                .is_none()
            {
                return Err(InvocationError::new(
                    "action.update_unavailable",
                    format!(
                        "Update dispatch for '{}' is unavailable",
                        invocation.action.id.as_str()
                    ),
                ));
            }
            world.write_message(update);
            Ok(InvocationDispatch::succeeded())
        })
    }

    fn register_action_capability<A, C, F>(
        &mut self,
        action_id: &str,
        name: &'static str,
        capability: F,
    ) -> &mut Self
    where
        A: DeserializeOwned + 'static,
        C: Send + Sync + 'static,
        F: Fn(A) -> Result<C, InvocationError> + Send + Sync + 'static,
    {
        self.init_resource::<ActionRegistry>();
        self.world_mut()
            .resource_mut::<ActionRegistry>()
            .register_capability::<A, C, F>(action_id, name, capability);
        self
    }
}
