// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Commit pending bytes away from the frame loop. Submit the ordinary undoable domain
//! command only when the destination still exists in the same mounted show.

use bevy_ecs::system::SystemParam;
use nightfall_boards::prelude::BoardCommand;
use serde::Deserialize;
use tokio::sync::oneshot;

use super::*;
use crate::showfiles::feedback::fail_showfile_command;

/// One-use authorization returned by the generic media upload.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct MediaTicket {
    pub asset_id: String,
    pub upload_id: String,
}

/// Resolve targets by stable UID so an edit cannot land on a reused numeric ID.
#[derive(Clone, Debug, Serialize, Deserialize, EnginePayload)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data", deny_unknown_fields)]
pub enum MediaCommand {
    AttachBoardImage {
        #[serde(with = "nightfall::serde_uuid_simple")]
        #[typeshare(serialized_as = "String")]
        board_uid: Uuid,
        #[serde(with = "nightfall::serde_uuid_simple")]
        #[typeshare(serialized_as = "String")]
        element_uid: Uuid,
        ticket: MediaTicket,
    },
    AttachTimelineAudio {
        #[serde(with = "nightfall::serde_uuid_simple")]
        #[typeshare(serialized_as = "String")]
        timeline_uid: Uuid,
        ticket: MediaTicket,
    },
}

impl IngressCommand for MediaCommand {}

/// Only the resulting board or timeline mutation belongs in undo history.
pub(super) fn install(app: &mut App) {
    register_client_command::<MediaCommand>(app, Undo::Skipped);
    app.add_systems(ApplyCommands, handle.in_set(EventHandling));
}

impl MediaCommand {
    /// Reject a ticket intended for another representation before writing the manifest.
    fn name(&self, filename: &str) -> Result<String, String> {
        match self {
            Self::AttachBoardImage { ticket, .. } => {
                board_image_path(&format!("{}.{filename}", ticket.asset_id))
                    .ok_or_else(|| "Expected a board image".into())
            }
            Self::AttachTimelineAudio { timeline_uid, .. } => {
                timeline_audio_relative_path(*timeline_uid, filename)
            }
        }
    }

    /// Consume a matching upload once. A pending file is never a publicly readable asset.
    pub(super) fn attach(&self, view: &View) -> Result<String, String> {
        let ticket = match self {
            Self::AttachBoardImage { ticket, .. } | Self::AttachTimelineAudio { ticket, .. } => {
                ticket
            }
        };
        let mut guard = view.storage.lock().expect("media files lock");
        let files = guard.as_mut().ok_or("Show is unavailable")?;
        let key = Uuid::parse_str(&ticket.upload_id).map_err(|_| "Invalid upload ticket")?;
        let upload = files
            .uploads
            .remove(&key)
            .ok_or("Upload expired or belongs to another show")?;
        if upload.expires <= Instant::now() || upload.pending.digest() != ticket.asset_id {
            return Err("Invalid or expired upload".into());
        }
        let name = self.name(&upload.filename)?;
        files.mount.attach(&name, upload.pending).map_err(|e| {
            tracing::warn!(%e,"Could not store media, edit cancelled");
            "Could not store media".to_string()
        })?;
        Ok(name)
    }
}

struct Waiting {
    event: CommandEnvelope<MediaCommand>,
    view: Arc<View>,
    result: oneshot::Receiver<Result<String, String>>,
}

#[derive(SystemParam)]
struct Targets<'w> {
    boards: Res<'w, DataProvider<Board>>,
    timelines: Res<'w, DataProvider<Timeline>>,
}

impl Targets<'_> {
    /// A deleted target cannot consume disk space by submitting unused uploads.
    fn exists(&self, command: &MediaCommand) -> bool {
        match command {
            MediaCommand::AttachBoardImage {
                board_uid,
                element_uid,
                ..
            } => self
                .boards
                .get(*board_uid)
                .is_ok_and(|b| b.element(*element_uid).is_some()),
            MediaCommand::AttachTimelineAudio { timeline_uid, .. } => {
                self.timelines.get(*timeline_uid).is_ok()
            }
        }
    }

    /// Re-read current element settings after the upload, keeping edits made during the write.
    fn submit(
        &self,
        event: &CommandEnvelope<MediaCommand>,
        name: String,
        commands: &mut Commands,
    ) -> Result<(), String> {
        let id = event.command_id;
        let undo = event.undo_id;
        match &event.command {
            MediaCommand::AttachBoardImage {
                board_uid,
                element_uid,
                ..
            } => {
                let board = self
                    .boards
                    .get(*board_uid)
                    .map_err(|_| "Board no longer exists")?;
                let mut element = board
                    .element(*element_uid)
                    .cloned()
                    .ok_or("Button no longer exists")?;
                element.image = Some(
                    name.strip_prefix("board-images/")
                        .ok_or("Invalid board image")?
                        .into(),
                );
                let edit = BoardCommand::StoreBoardElement {
                    board_id: board.identifiers.id,
                    element,
                };
                commands.queue(move |world: &mut World| {
                    submit_client_command(world, id, undo, edit, Undo::Captured)
                });
            }
            MediaCommand::AttachTimelineAudio { timeline_uid, .. } => {
                let timeline = self
                    .timelines
                    .get(*timeline_uid)
                    .map_err(|_| "Timeline no longer exists")?;
                let edit = TimelineCommand::EditTimeline {
                    timeline_id: timeline.identifiers.id,
                    edit: TimelineEdit::UpdateSettings {
                        settings: vec![TimelineSetting::AudioPath(name)],
                    },
                };
                commands.queue(move |world: &mut World| {
                    submit_client_command(world, id, undo, edit, Undo::Captured)
                });
            }
        }
        Ok(())
    }
}

/// Bound concurrent attachments and report failures to the client that requested the edit.
fn handle(
    mut events: MessageReader<CommandEnvelope<MediaCommand>>,
    hub: Res<MediaHub>,
    targets: Targets,
    mut responder: CommandResponder,
    mut commands: Commands,
    mut waiting: Local<Vec<Waiting>>,
) {
    waiting.retain_mut(|job| {
        let result = match job.result.try_recv() {
            Err(oneshot::error::TryRecvError::Empty) => return true,
            Err(_) => Err("Media worker stopped".into()),
            Ok(_) if !hub.current(&job.view) => Err("Show changed during attachment".into()),
            Ok(result) => result.and_then(|name| targets.submit(&job.event, name, &mut commands)),
        };
        if let Err(message) = result {
            fail_showfile_command(&mut responder, job.event.command_id, message);
        }
        false
    });
    for event in events.read() {
        if !targets.exists(&event.command) {
            fail_showfile_command(
                &mut responder,
                event.command_id,
                "Media target no longer exists".into(),
            );
            continue;
        }
        let Some(view) = hub.view().filter(|_| waiting.len() < 16) else {
            fail_showfile_command(
                &mut responder,
                event.command_id,
                "Media storage is busy".into(),
            );
            continue;
        };
        let (sender, result) = oneshot::channel();
        waiting.push(Waiting {
            event: event.clone(),
            view: view.clone(),
            result,
        });
        let command = event.command.clone();
        let hub = hub.clone();
        IoTaskPool::get()
            .spawn(async move {
                if hub.current(&view) {
                    let _ = sender.send(command.attach(&view));
                }
            })
            .detach();
    }
}
