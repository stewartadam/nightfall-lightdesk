// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use nightfall::engine::{EngineIngressMeta, EngineOperation, EnginePayload, IngressCommand};
use nightfall::prelude::IdExpr;
use nightfall_engine::object_crud::ObjectCrud;
use nightfall_instances::InstanceOptions;
use nightfall_playback_planner::PlaybackReconstructionTiming;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Clip, ClipOptions, ClipSourceRef, Source};

/// Identifies the cue a goto lands on in a clip's sequence.
///
/// Operators and saved actions name a cue, which keeps a goto on the same cue when its
/// sequence is reordered. Only engine-internal replays, which mirror another playback's
/// state, address a step by its position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
pub enum GotoCue {
    /// The cue with this persistent UID, wherever it sits in the sequence.
    Uid(#[typeshare(serialized_as = "String")] Uuid),
    /// The cue with this number in the clip's sequence.
    Number(u32),
    /// The step at this one-based position in the sequence.
    Position(u32),
}

impl std::fmt::Display for GotoCue {
    /// Formats the target as an operator would read it, such as `Cue 5` or `Position 2`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Uid(uid) => write!(f, "Cue {}", uid.simple()),
            Self::Number(number) => write!(f, "Cue {number}"),
            Self::Position(position) => write!(f, "Position {position}"),
        }
    }
}

/// Commands for clip assignment, persistence, and runtime control.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
#[serde(deny_unknown_fields)]
pub enum ClipCommand {
    /// Assigns a resolved source to a clip.
    AssignSource {
        /// ID of the clip.
        clip_id: u32,
        /// Resolved source to assign.
        source: Source,
    },
    /// Resolves a source by numeric object ID and assigns it to a clip.
    AssignSourceById {
        /// ID of the clip.
        clip_id: u32,
        /// Source object to resolve and assign.
        source: ClipSourceRef,
    },
    /// Clears the source assignment from a clip.
    ClearSource(u32),
    /// Updates clip-local options.
    UpdateClipOptions {
        /// ID of the clip.
        clip_id: u32,
        /// Options to persist on the clip.
        options: ClipOptions,
    },
    /// Starts a clip and materializes its playback.
    StartClip(IdExpr),
    /// Starts a clip from a reconstruction timing seed.
    StartClipAtTiming {
        /// ID of the clip.
        clip_id: IdExpr,
        /// Source-local timing used to seed the materialized instance.
        timing: PlaybackReconstructionTiming,
        /// Optional playback behavior overrides supplied by the caller.
        #[serde(default)]
        instance_options: Option<InstanceOptions>,
    },
    /// Stops a clip and releases its attached playback.
    StopClip(IdExpr),
    /// Stops a clip from a release reconstruction timing seed.
    StopClipAtTiming {
        /// ID of the clip.
        clip_id: IdExpr,
        /// Playback-local timing used to anchor release.
        timing: PlaybackReconstructionTiming,
    },
    /// Advances attached playback, starting it first when necessary.
    GoClip(IdExpr),
    /// Moves attached playback backward.
    BackClip(IdExpr),
    /// Fires every live launch waiting for the next beat or bar now.
    LaunchArmed,
    /// Sets the speed multiplier for attached playback.
    SetSpeed {
        /// ID of the clip.
        clip_id: IdExpr,
        /// Playback clock speed multiplier.
        speed: f32,
    },
    /// Jumps sequence playback to a cue.
    GotoClip {
        /// ID of the clip.
        clip_id: IdExpr,
        /// Cue to jump to in the clip's sequence.
        cue: GotoCue,
        /// Optional source-local timing used to seed the entered transition.
        timing: Option<PlaybackReconstructionTiming>,
    },
    /// Renders sequence playback at a planner-derived source-local position.
    RenderClipAt {
        /// ID of the clip.
        clip_id: IdExpr,
        /// One-based cue position.
        position: u32,
        /// Source-local timing used to seed the active cue and playback clock.
        timing: PlaybackReconstructionTiming,
        /// Optional playback behavior overrides supplied by the caller.
        #[serde(default)]
        instance_options: Option<InstanceOptions>,
    },
    /// Stores a clip record.
    StoreClip(Clip),
    /// Renames a clip's console-facing ID.
    RenameClip {
        /// Existing clip ID.
        id: u32,
        /// Replacement clip ID.
        new_id: u32,
    },
    /// Deletes a clip by console-facing ID.
    DeleteClip(u32),
}

impl EnginePayload for ClipCommand {}

impl EngineIngressMeta for ClipCommand {
    const COMMAND_MODULE: &'static str = "ClipCommand";
}

impl IngressCommand for ClipCommand {}

/// Concrete runtime actions applied to clip playback state.
#[derive(Debug, Clone)]
pub enum ClipOperation {
    /// Starts a clip and creates or refreshes attached playback.
    Start(IdExpr),
    /// Starts a clip from a reconstruction timing seed.
    StartAtTiming {
        /// Clip selection to start.
        clip_id: IdExpr,
        /// Source-local timing used to seed playback.
        timing: PlaybackReconstructionTiming,
        /// Optional playback behavior supplied by the caller.
        instance_options: Option<InstanceOptions>,
    },
    /// Stops a clip and releases its attached playback.
    Stop(IdExpr),
    /// Stops a clip from a release reconstruction timing seed.
    StopAtTiming {
        /// Clip selection to stop.
        clip_id: IdExpr,
        /// Source-local timing used to anchor release.
        timing: PlaybackReconstructionTiming,
    },
    /// Advances a clip's attached playback.
    Go(IdExpr),
    /// Moves a clip's attached playback backward.
    Back(IdExpr),
    /// Sets the speed multiplier for attached playback.
    SetSpeed {
        /// Clip selection whose playback speed should change.
        clip_id: IdExpr,
        /// Playback clock speed multiplier.
        speed: f32,
    },
    /// Jumps sequence playback to a cue.
    Goto {
        /// Clip selection whose sequence should move.
        clip_id: IdExpr,
        /// Cue to jump to in each clip's sequence.
        cue: GotoCue,
        /// Optional source-local transition timing.
        timing: Option<PlaybackReconstructionTiming>,
    },
    /// Renders sequence playback at a planner-derived position.
    RenderAt {
        /// Clip selection whose sequence should render.
        clip_id: IdExpr,
        /// One-based cue position.
        position: u32,
        /// Source-local reconstruction timing.
        timing: PlaybackReconstructionTiming,
        /// Optional playback behavior supplied by the caller.
        instance_options: Option<InstanceOptions>,
    },
}

impl EnginePayload for ClipOperation {}

impl EngineIngressMeta for ClipOperation {
    const COMMAND_MODULE: &'static str = "ClipOperation";
}

impl EngineOperation for ClipOperation {}

/// Converts a user-facing clip command into concrete runtime work when applicable.
pub fn clip_action_from_command(command: &ClipCommand) -> Option<ClipOperation> {
    match command {
        ClipCommand::StartClip(clip_id) => Some(ClipOperation::Start(clip_id.clone())),
        ClipCommand::StartClipAtTiming {
            clip_id,
            timing,
            instance_options,
        } => Some(ClipOperation::StartAtTiming {
            clip_id: clip_id.clone(),
            timing: *timing,
            instance_options: *instance_options,
        }),
        ClipCommand::StopClip(clip_id) => Some(ClipOperation::Stop(clip_id.clone())),
        ClipCommand::StopClipAtTiming { clip_id, timing } => Some(ClipOperation::StopAtTiming {
            clip_id: clip_id.clone(),
            timing: *timing,
        }),
        ClipCommand::GoClip(clip_id) => Some(ClipOperation::Go(clip_id.clone())),
        ClipCommand::BackClip(clip_id) => Some(ClipOperation::Back(clip_id.clone())),
        ClipCommand::SetSpeed { clip_id, speed } => Some(ClipOperation::SetSpeed {
            clip_id: clip_id.clone(),
            speed: *speed,
        }),
        ClipCommand::GotoClip {
            clip_id,
            cue,
            timing,
        } => Some(ClipOperation::Goto {
            clip_id: clip_id.clone(),
            cue: *cue,
            timing: *timing,
        }),
        ClipCommand::RenderClipAt {
            clip_id,
            position,
            timing,
            instance_options,
        } => Some(ClipOperation::RenderAt {
            clip_id: clip_id.clone(),
            position: *position,
            timing: *timing,
            instance_options: *instance_options,
        }),
        ClipCommand::LaunchArmed
        | ClipCommand::AssignSource { .. }
        | ClipCommand::AssignSourceById { .. }
        | ClipCommand::ClearSource(_)
        | ClipCommand::UpdateClipOptions { .. }
        | ClipCommand::StoreClip(_)
        | ClipCommand::RenameClip { .. }
        | ClipCommand::DeleteClip(_) => None,
    }
}

impl ObjectCrud<ClipCommand> for Clip {
    /// Returns the stable object kind used in clip CRUD diagnostics.
    fn type_name() -> &'static str {
        "clip"
    }

    /// Extracts a persistent clip from a store command.
    fn extract_store(command: &ClipCommand) -> Option<Self> {
        match command {
            ClipCommand::StoreClip(clip) => Some(clip.clone()),
            _ => None,
        }
    }

    /// Extracts existing and replacement IDs from a rename command.
    fn extract_rename(command: &ClipCommand) -> Option<(u32, u32)> {
        match command {
            ClipCommand::RenameClip { id, new_id } => Some((*id, *new_id)),
            _ => None,
        }
    }

    /// Extracts the target ID from a delete command.
    fn extract_delete(command: &ClipCommand) -> Option<u32> {
        match command {
            ClipCommand::DeleteClip(id) => Some(*id),
            _ => None,
        }
    }

    /// Replaces the clip's console-facing numeric ID.
    fn set_id(&mut self, new_id: u32) {
        self.identifiers.id = new_id;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies moving clip payloads does not change their engine routing names.
    #[test]
    fn preserves_clip_engine_module_names() {
        assert_eq!(ClipCommand::COMMAND_MODULE, "ClipCommand");
        assert_eq!(ClipOperation::COMMAND_MODULE, "ClipOperation");
    }
}
