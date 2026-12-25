// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Runs draft and showfile writes on their own thread, so slow storage never holds up a frame.
//!
//! The engine thread takes the snapshot and later records the result. The write only reads the
//! draft's media, because systems can add and delete those files while it runs. Only one write
//! runs at a time. Anything that reads or replaces the same folders, or that moves the active show
//! folder, first waits for that write with [`ShowfileWrites::finish`].

use std::thread::JoinHandle;

use bevy_ecs::{prelude::*, system::SystemParam};
use nightfall_engine::prelude::*;

use super::{
    DraftSaveOutcome, DraftSaveStatus, ShowfileCleanSnapshotHash,
    draft::{DraftWrite, DraftWriteResult},
    draft_status::{clear_draft_save_failure, record_draft_save_result},
    feedback::{fail_showfile_command, succeed_showfile_command, write_showfile_saved_feedback},
    history,
    save::{SavedShowWrite, SavedShowfile},
};

/// The showfile write that is running, if any.
///
/// Dropping it waits for the write, so a world never leaves an unfinished one behind.
#[derive(Resource, Default)]
pub(crate) struct BackgroundShowfileWrite(Option<RunningWrite>);

impl BackgroundShowfileWrite {
    /// Returns whether a write has started whose result is not recorded yet.
    pub(crate) fn is_active(&self) -> bool {
        self.0.is_some()
    }

    /// Returns whether a write has ended and only its result is left to record.
    pub(super) fn has_ended(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|write| write.thread.is_finished())
    }
}

impl Drop for BackgroundShowfileWrite {
    /// Waits for a write whose result nobody will read anymore.
    fn drop(&mut self) {
        if let Some(write) = self.0.take() {
            let _ = write.thread.join();
        }
    }
}

/// A write on its own thread and the command that waits for it.
struct RunningWrite {
    thread: JoinHandle<WriteResult>,
    /// Command to answer when the write ends. Autosaves have none.
    command_id: Option<CommandId>,
}

/// Files to write, collected on the engine thread.
pub(super) enum ShowfileWrite {
    /// Update the open show's working draft.
    Draft(DraftWrite),
    /// Save the open show under its current name.
    SavedShow(SavedShowWrite),
}

/// What a finished [`ShowfileWrite`] returns to the engine thread.
enum WriteResult {
    Draft(DraftWriteResult),
    SavedShow(Result<SavedShowfile, String>),
}

impl ShowfileWrite {
    /// Writes the files and returns what the world needs to record.
    fn run(self) -> WriteResult {
        match self {
            Self::Draft(write) => WriteResult::Draft(write.write()),
            Self::SavedShow(write) => WriteResult::SavedShow(write.write()),
        }
    }
}

/// Starts showfile writes and records their results: the clean baseline, the draft save status,
/// and the answer to the command that asked.
#[derive(SystemParam)]
pub(crate) struct ShowfileWrites<'w, 's> {
    commands: Commands<'w, 's>,
    background: ResMut<'w, BackgroundShowfileWrite>,
    pub(super) clean_snapshot_hash: ResMut<'w, ShowfileCleanSnapshotHash>,
    draft_save_status: ResMut<'w, DraftSaveStatus>,
    pub(crate) responder: CommandResponder<'w>,
    pub(super) ui_notifications: MessageWriter<'w, UiNotification>,
}

impl ShowfileWrites<'_, '_> {
    /// Returns whether a write is still running or waiting to be recorded.
    pub(super) fn is_active(&self) -> bool {
        self.background.is_active()
    }

    /// Starts a write on its own thread, after waiting for one that is still running.
    ///
    /// When the thread can't start, the write fails like one that storage rejected.
    pub(super) fn start(&mut self, write: ShowfileWrite, command_id: Option<CommandId>) {
        self.finish();
        let is_draft = matches!(write, ShowfileWrite::Draft(_));
        let thread = std::thread::Builder::new()
            .name("showfile-write".into())
            .spawn(move || {
                crate::process_policy::apply_background_thread_policy();
                write.run()
            });
        match thread {
            Ok(thread) => self.background.0 = Some(RunningWrite { thread, command_id }),
            Err(error) => {
                let error = format!("Could not start saving the showfile: {error}");
                let result = if is_draft {
                    WriteResult::Draft(Err(error))
                } else {
                    WriteResult::SavedShow(Err(error))
                };
                self.record(result, command_id);
            }
        }
    }

    /// Records the running write if it has ended, without waiting for it.
    fn poll(&mut self) {
        if self.background.has_ended() {
            self.finish();
        }
    }

    /// Waits for the running write, if any, and records its result.
    ///
    /// This holds up the frame, so only call it before work that can't overlap a write.
    pub(super) fn finish(&mut self) {
        let Some(write) = self.background.0.take() else {
            return;
        };
        match write.thread.join() {
            Ok(result) => self.record(result, write.command_id),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    /// Records the result of either kind of write.
    fn record(&mut self, result: WriteResult, command_id: Option<CommandId>) {
        match result {
            WriteResult::Draft(result) => {
                let result = self.record_draft(result);
                if let Some(command_id) = command_id {
                    self.answer_draft_command(command_id, result);
                }
            }
            WriteResult::SavedShow(result) => {
                let result = self.record_saved_show(result);
                if let Some(command_id) = command_id {
                    self.answer_save_command(command_id, result);
                }
            }
        }
    }

    /// Keeps the clean baseline a draft write returned and updates the status clients follow.
    pub(super) fn record_draft(
        &mut self,
        result: DraftWriteResult,
    ) -> Result<DraftSaveOutcome, String> {
        let result = result.map(|(outcome, baseline)| {
            self.clean_snapshot_hash.set_if_neq(baseline);
            outcome
        });
        record_draft_save_result(&mut self.draft_save_status, &result);
        match &result {
            Ok(outcome) => tracing::debug!(?outcome, "Finished a showfile draft save"),
            Err(error) => tracing::warn!("Failed to save showfile draft: {error}"),
        }
        result
    }

    /// Makes a saved show the clean baseline and points the draft at the files the save stored.
    /// The save also rewrote the draft, so an earlier draft save failure no longer applies.
    pub(super) fn record_saved_show(
        &mut self,
        result: Result<SavedShowfile, String>,
    ) -> Result<(), String> {
        let saved =
            result.inspect_err(|error| tracing::error!("Failed to save showfile: {error}"))?;
        *self.clean_snapshot_hash = saved.baseline;
        clear_draft_save_failure(&mut self.draft_save_status);
        match history::bind_saved(&saved.draft_dir, saved.stored_media) {
            Ok(removed) => refresh_fixture_files(&mut self.commands, &removed),
            Err(error) => tracing::warn!("Show saved with local draft media: {error}"),
        }
        Ok(())
    }

    /// Answers a command that asked to save the draft.
    pub(super) fn answer_draft_command(
        &mut self,
        command_id: CommandId,
        result: Result<DraftSaveOutcome, String>,
    ) {
        match result {
            Ok(DraftSaveOutcome::NoShowOpen) => fail_showfile_command(
                &mut self.responder,
                command_id,
                "Open a show before saving its draft.".to_string(),
            ),
            Ok(_) => succeed_showfile_command(&mut self.responder, command_id),
            Err(error) => fail_showfile_command(&mut self.responder, command_id, error),
        }
    }

    /// Answers a command that asked to save the show, with a toast when it worked.
    pub(super) fn answer_save_command(
        &mut self,
        command_id: CommandId,
        result: Result<(), String>,
    ) {
        match result {
            Ok(()) => write_showfile_saved_feedback(
                command_id,
                &mut self.responder,
                &mut self.ui_notifications,
            ),
            Err(error) => fail_showfile_command(&mut self.responder, command_id, error),
        }
    }
}

/// Has the fixture library look up the show's fixture files again after a save moved them out
/// of the draft, since it remembers the path of each file it loaded.
fn refresh_fixture_files(commands: &mut Commands, removed: &[String]) {
    #[cfg(feature = "fixture-library")]
    if let Some(name) = removed.iter().find(|name| name.starts_with("fixtures/")) {
        use nightfall_fixture_library::watcher::FixtureLibraryEvent;
        let path = std::path::PathBuf::from(name);
        commands.queue(move |world: &mut World| {
            if let Some(mut events) = world.get_resource_mut::<Messages<FixtureLibraryEvent>>() {
                events.write(FixtureLibraryEvent::FileRemoved { path });
            }
        });
    }
    #[cfg(not(feature = "fixture-library"))]
    let _ = (commands, removed);
}

/// Records the result of a showfile write in the first frame after it ends.
pub(crate) fn record_finished_showfile_write(mut writes: ShowfileWrites) {
    writes.poll();
}
