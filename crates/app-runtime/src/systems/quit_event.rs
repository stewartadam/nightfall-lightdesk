// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Final draft save and the operator's decision. Only a successful save or an explicit
//! discard commits a normal exit. A fatal process shutdown is handled separately.

use std::sync::{Arc, mpsc};

use bevy_app::prelude::*;
use bevy_ecs::{prelude::*, system::SystemParam};
use nightfall_engine::prelude::*;
use uuid::Uuid;

use crate::showfiles::OpenShowDraft;
use crate::{OutputQuit, begin_output_shutdown, output_quit::OutputStatus};

/// Notifications for the desktop host, which can ask even with no connected web client.
pub enum DesktopQuitEvent {
    /// Show one prompt. Each failed write gets its own reply channel.
    SaveFailed {
        error: String,
        reply: mpsc::Sender<QuitDecision>,
    },
    /// Saving succeeded or the operator chose Discard. Teardown deadlines may start.
    Committed,
    /// The operator returned to the show. Withdraw any pending restart.
    Cancelled,
}

/// Nonblocking desktop handoff. Headless sessions publish the prompt to web clients instead.
#[derive(Clone, Resource)]
pub struct DesktopQuit(pub Arc<dyn Fn(DesktopQuitEvent) + Send + Sync>);

/// Lets a test substitute a blocked transport without opening devices or network connections.
#[derive(Resource)]
pub(crate) struct BeginQuit(pub Box<dyn Fn() -> OutputQuit + Send + Sync>);

/// The open show's quit attempt. A desktop answer never authorizes a later attempt,
/// and only the web prompt matching the most recent failed write can be answered.
#[derive(SystemParam)]
pub(crate) struct Quit<'w, 's> {
    draft: OpenShowDraft<'w, 's>,
    phase: ResMut<'w, FinalSave>,
    begin: Option<Res<'w, BeginQuit>>,
    attempt: Local<'s, Option<OutputQuit>>,
    last_status: Local<'s, Option<OutputStatus>>,
    desktop: Option<Res<'w, DesktopQuit>>,
    reply: Local<'s, Option<mpsc::Receiver<QuitDecision>>>,
    exit: MessageWriter<'w, AppExit>,
}

impl Quit<'_, '_> {
    /// Polls the native prompt without blocking input, treating a dropped prompt as Cancel.
    fn requested_action(&self) -> Option<QuitDecision> {
        if let Some(reply) = self.reply.as_ref() {
            return match reply.try_recv() {
                Ok(decision) => Some(decision),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(QuitDecision::Cancel),
            };
        }
        (self.attempt.is_none() && is_graceful_exit_requested()).then_some(QuitDecision::Retry)
    }

    /// Starts output shutdown before any disk work. Retries capture the world again, while
    /// Cancel keeps the failed-save warning and leaves the show's output settings untouched.
    fn apply(&mut self, decision: QuitDecision) -> Result<(), CommandError> {
        *self.reply = None;
        self.draft.saver.draft_save_status.quit_attempt = None;

        match decision {
            QuitDecision::Cancel => {
                cancel_graceful_exit();
                self.attempt.take().expect("pending quit").cancel();
                *self.phase = FinalSave::Cancelling;
                if let Some(desktop) = &self.desktop {
                    (desktop.0)(DesktopQuitEvent::Cancelled);
                }
                return Ok(());
            }
            QuitDecision::Retry => {
                if self.attempt.is_none() {
                    *self.phase = FinalSave::Deciding;
                    *self.attempt = Some(
                        self.begin
                            .as_ref()
                            .map_or_else(begin_output_shutdown, |begin| (begin.0)()),
                    );
                }
                // Finish any earlier background write, then capture and record a fresh draft.
                if let Err(error) = self.draft.save_if_dirty() {
                    tracing::warn!(%error, "Final draft save failed, keeping the show open for a decision");
                    if let Some(desktop) = &self.desktop {
                        let (reply, receiver) = mpsc::channel();
                        *self.reply = Some(receiver);
                        (desktop.0)(DesktopQuitEvent::SaveFailed {
                            error: error.clone(),
                            reply,
                        });
                    } else {
                        self.draft.saver.draft_save_status.quit_attempt =
                            Some(Uuid::new_v4().to_string());
                    }
                    return Err(CommandError::new("app.quit_draft_failed", error));
                }
            }
            QuitDecision::Discard => {}
        }

        if let Some(desktop) = &self.desktop {
            (desktop.0)(DesktopQuitEvent::Committed);
        }
        *self.phase = FinalSave::Committed;
        Ok(())
    }

    /// Keeps the same handle across ticks. Neither a timeout nor a stale completion permits exit.
    fn poll_commit(&mut self) {
        let status = self.attempt.as_mut().expect("committed quit").commit();
        if self.last_status.as_ref() == Some(&status) {
            return;
        }
        *self.last_status = Some(status);
        match status {
            OutputStatus::Stopping => {}
            OutputStatus::Stalled => {
                tracing::warn!("Output shutdown stalled, waiting for workers to stop")
            }
            OutputStatus::Failed | OutputStatus::Superseded => {
                tracing::error!(?status, "Output shutdown was not confirmed, holding exit");
            }
            OutputStatus::Closed => {
                self.exit.write(AppExit::Success);
            }
        }
    }
}

/// Coalesces concurrent quit requests into one save. A refused command gets its terminal
/// failure immediately so a client asking another instance to quit knows why it stayed open.
pub(crate) fn handle_events(
    mut quit: Quit,
    mut events: MessageReader<CommandEnvelope<EngineCommand>>,
    mut callers: Local<Vec<CommandId>>,
) {
    if is_process_shutdown_requested() {
        return;
    }
    let mut action = quit.requested_action();
    for event in events.read() {
        match &event.command {
            EngineCommand::Quit if quit.attempt.is_none() => {
                action = Some(QuitDecision::Retry);
                callers.push(event.command_id);
            }
            EngineCommand::ResolveQuit { attempt, decision }
                if action.is_none()
                    && quit.draft.saver.draft_save_status.quit_attempt.as_ref()
                        == Some(attempt) =>
            {
                action = Some(*decision);
                callers.push(event.command_id);
            }
            EngineCommand::Quit | EngineCommand::ResolveQuit { .. } => {
                if let Err(error) = quit.draft.saver.responder.fail(
                    event.command_id,
                    CommandError::new(
                        "app.quit_pending",
                        "This request cannot change the current quit decision.",
                    ),
                ) {
                    tracing::error!(%error, "Could not report the refused request, leaving quit unchanged");
                }
            }
            _ => {}
        }
    }
    let mut result = action.map_or(Ok(()), |action| quit.apply(action));
    if *quit.phase == FinalSave::Committed {
        quit.poll_commit();
        match *quit.last_status {
            Some(OutputStatus::Closed) => {}
            Some(OutputStatus::Failed | OutputStatus::Superseded) => {
                result = Err(CommandError::new(
                    "app.output_shutdown_failed",
                    "Output shutdown could not be confirmed. Nightfall is still open.",
                ));
            }
            _ => return,
        }
    }
    let responder = &mut quit.draft.saver.responder;
    for id in callers.drain(..) {
        let completion = match &result {
            Ok(()) => responder.succeed(id),
            Err(error) => responder.fail(id, error.clone()),
        };
        if let Err(error) = completion {
            tracing::error!(%error, "Could not report the quit result to the caller");
        }
    }
}

/// Prevents a simultaneous show switch from dropping the only copy of the operator's edits.
pub(crate) fn refuse_swaps_during_quit(
    shutdown: Res<FinalSave>,
    mut pending: ResMut<crate::PendingWorldSwapRequest>,
    mut responder: CommandResponder,
) {
    if shutdown.active() {
        for request in pending.take_requests() {
            if let Err(error) = responder.fail(
                request.correlation_id().into(),
                CommandError::new(
                    "app.quit_pending",
                    "Cancel quitting before switching shows.",
                ),
            ) {
                tracing::error!(%error, "Could not report a refused show switch, keeping the current show");
            }
        }
    }
}
