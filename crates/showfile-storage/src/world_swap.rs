// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! World swap requests that showfile commands queue for a host able to rebuild the world.
//!
//! Hosts that rebuild the world per show insert [`PendingWorldSwapRequest`] and drain it after
//! each frame, using the functions here to save the outgoing show, finish the command and tell
//! clients about the new world. Hosts without it load shows into the running world instead.

use bevy_ecs::prelude::*;
use nightfall_engine::prelude::{
    ClientEventSink, CommandError, CommandId, CommandOutcome, CommandResult,
    DISCRIMINATOR_NON_DROPPABLE, EngineClientMessage, ToastLevel, UiNotification,
    UiNotificationState, finish_command_in_world,
};
use uuid::Uuid;

/// One deferred world swap a showfile command requested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingWorldSwap {
    /// Starts a new show, optionally seeded with sample data.
    NewShowfile {
        /// Command that requested the swap.
        correlation_id: Uuid,
        /// Name of the new show, or the default show when absent.
        showfile_name: Option<String>,
        /// Whether the new show starts with sample data.
        include_sample_data: bool,
    },
    /// Loads a stored show folder.
    LoadShowfile {
        /// Command that requested the swap.
        correlation_id: Uuid,
        /// Name the loaded show runs under.
        showfile_name: Option<String>,
        /// Show folder, draft folder or revision to load from.
        source: std::path::PathBuf,
    },
    /// Closes the open show, leaving an empty world that waits for a show like a freshly started
    /// one, so clients return to the welcome screen.
    CloseShowfile {
        /// Command that requested the swap.
        correlation_id: Uuid,
    },
}

impl PendingWorldSwap {
    /// Return the command correlation ID that requested this swap.
    pub fn correlation_id(&self) -> Uuid {
        match self {
            Self::NewShowfile { correlation_id, .. } => *correlation_id,
            Self::LoadShowfile { correlation_id, .. } => *correlation_id,
            Self::CloseShowfile { correlation_id } => *correlation_id,
        }
    }

    /// Return a short description for logs and error messages.
    pub fn description(&self) -> &'static str {
        match self {
            Self::NewShowfile { .. } => "new showfile",
            Self::LoadShowfile { .. } => "showfile load",
            Self::CloseShowfile { .. } => "showfile close",
        }
    }
}

/// Deferred world swap requests produced by in-world systems.
#[derive(Resource, Debug, Clone, Default)]
pub struct PendingWorldSwapRequest {
    requests: Vec<PendingWorldSwap>,
}

impl PendingWorldSwapRequest {
    /// Queue a fresh-showfile world swap request for a command correlation id.
    pub fn request_new_showfile(
        &mut self,
        correlation_id: Uuid,
        showfile_name: Option<&str>,
        include_sample_data: bool,
    ) {
        self.requests.push(PendingWorldSwap::NewShowfile {
            correlation_id,
            showfile_name: showfile_name.map(str::to_string),
            include_sample_data,
        });
    }

    /// Queue a showfile world swap request for a command correlation id.
    pub fn request_load_showfile(
        &mut self,
        correlation_id: Uuid,
        showfile_name: Option<&str>,
        source: std::path::PathBuf,
    ) {
        self.requests.push(PendingWorldSwap::LoadShowfile {
            correlation_id,
            showfile_name: showfile_name.map(str::to_string),
            source,
        });
    }

    /// Queue a world swap that closes the open show for a command correlation id.
    pub fn request_close_showfile(&mut self, correlation_id: Uuid) {
        self.requests
            .push(PendingWorldSwap::CloseShowfile { correlation_id });
    }

    /// Drain queued world swap requests in FIFO order.
    pub fn take_requests(&mut self) -> Vec<PendingWorldSwap> {
        std::mem::take(&mut self.requests)
    }
}

/// Saves the open show's draft before a world swap drops its world.
///
/// Opening, recovering or creating a show replaces the world, and the periodic autosave may
/// not have run since the last edit. Saving here, once per batch of swaps and after the
/// frame's systems have run, keeps every edit, as quit, shutdown and last-client disconnect
/// already do. A failed save does not stop the switch, so a broken drafts folder never traps
/// the operator in the current show. It is recorded in the outgoing world's draft save status,
/// which warns clients if the swap fails and that world stays, and returned so a swap that
/// succeeds can report it with [`publish_outgoing_draft_save_failure`].
pub fn save_outgoing_show_draft(world: &mut World) -> Option<String> {
    use bevy_ecs::system::RunSystemOnce;

    /// Saves the draft of the current show when it differs from its clean snapshot, and
    /// records the result in the draft save status.
    fn save_draft(
        mut draft: crate::OpenShowDraft,
        mut draft_save_status: ResMut<crate::DraftSaveStatus>,
    ) -> Result<crate::DraftSaveOutcome, String> {
        let result = draft.save_if_dirty();
        crate::record_draft_save_result(&mut draft_save_status, &result);
        result
    }

    match world.run_system_once(save_draft) {
        Ok(Ok(crate::DraftSaveOutcome::NoShowOpen)) => None,
        Ok(Ok(outcome)) => {
            tracing::debug!(
                ?outcome,
                "Saved the outgoing show's draft before a world swap"
            );
            None
        }
        Ok(Err(error)) => {
            tracing::warn!("Failed to save the outgoing show's draft before a world swap: {error}");
            Some(error)
        }
        Err(error) => {
            tracing::warn!("Could not run the draft save before a world swap: {error}");
            Some(error.to_string())
        }
    }
}

/// Tells clients directly, once the switch has happened, that the previous show's draft could
/// not be saved before it.
///
/// The outgoing world's draft save status was dropped with it and the incoming world starts
/// with a clean one, so without this toast the operator would never hear of the lost edits.
pub fn publish_outgoing_draft_save_failure(world: &World, error: &str) {
    let Some(client_events) = world.get_resource::<ClientEventSink>() else {
        tracing::warn!("Failed to report the draft save failure; client event sink was missing");
        return;
    };
    let toast = UiNotification::sticky_toast(
        ToastLevel::Error,
        format!(
            "Couldn't save the previous show's draft before switching, so its edits since \
             the last save were lost: {error}"
        ),
    );
    client_events.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &EngineClientMessage::UiNotification(&toast),
    );
}

/// Completes and directly sends success before the current world is replaced.
///
/// The lifecycle messages written here belong to the outgoing world, which is
/// dropped immediately after this callback without another client-output
/// tick. The direct send is therefore the only transport delivery, not a
/// duplicate of the queued `CommandReply`.
pub fn complete_and_publish_world_swap_success(world: &mut World, request: &PendingWorldSwap) {
    let result = CommandResult {
        command_id: CommandId::from(request.correlation_id()),
        outcome: CommandOutcome::succeeded(),
    };
    if let Err(error) = finish_command_in_world(world, result.command_id, result.outcome.clone()) {
        tracing::error!(command_id = %result.command_id, %error, "world_swap_success_completion_failed");
        return;
    }
    let Some(client_events) = world.get_resource::<ClientEventSink>() else {
        tracing::warn!(
            correlation_id = %request.correlation_id(),
            "Failed to publish world swap success; client event sink was missing"
        );
        return;
    };
    client_events.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &EngineClientMessage::CommandResult(&result),
    );
}

/// Fails the command behind a swap that could not build its world, leaving the current world
/// in place.
pub fn fail_world_swap(world: &mut World, request: &PendingWorldSwap, error: String) {
    tracing::error!(
        "Failed to stage/swap world for {}: {}",
        request.description(),
        error
    );
    let command_id = CommandId::from(request.correlation_id());
    if let Err(lifecycle_error) = finish_command_in_world(
        world,
        command_id,
        CommandOutcome::failed(CommandError::new("showfile.world_swap_failed", error)),
    ) {
        tracing::error!(%command_id, %lifecycle_error, "world_swap_failure_completion_failed");
    }
}

/// Queue a backend-confirmed current showfile change after a successful world swap.
pub fn queue_current_showfile_changed(world: &mut World) {
    let current_showfile = world
        .get_resource::<crate::CurrentShowfile>()
        .and_then(|showfile| showfile.name().map(str::to_string));
    let Some(mut pending_ui_notifications) = world.get_resource_mut::<UiNotificationState>() else {
        tracing::error!("Failed to get UiNotificationState resource for current showfile change");
        return;
    };

    pending_ui_notifications.push(UiNotification::current_showfile_changed(current_showfile));
}

/// Tells connected clients that the world behind their unchanged connection was replaced.
///
/// Clients answer with the same state requests they send after connecting, so
/// the new world publishes one resync per client instead of an unrequested one.
pub fn publish_world_replaced(world: &World) {
    let Some(client_events) = world.get_resource::<ClientEventSink>() else {
        tracing::warn!("Failed to publish world replacement; client event sink was missing");
        return;
    };
    client_events.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &EngineClientMessage::WorldReplaced,
    );
}
