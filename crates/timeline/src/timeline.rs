// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::Duration;

use bevy_ecs::prelude::Resource;
use nightfall::prelude::*;
use nightfall_actions::{
    ActionReference, ActionRegistry, ActionSurface, InvocationError, desk_eval_action,
    is_client_action,
};
use nightfall_clips::{
    back_clip_action, go_clip_action, goto_clip_action, set_clip_speed_action, start_clip_action,
    stop_clip_action,
};
use nightfall_playback_planner::{
    PlannedPlaybackInterventionKind, TimelineEvalActionPlan, TimelinePlaybackActionKind,
    TimelinePlaybackActionPlan,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::transport::fire_cue_action;

/// Scroll behavior mode for timeline playback
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
#[typeshare::typeshare]
pub enum TimelineScrollMode {
    /// Do not auto-scroll during playback
    #[default]
    Free,
    /// Keep playhead centered in view
    Center,
    /// Scroll only when playhead approaches viewport edge
    Follow,
}

/// How a timeline becomes active for playback and trigger processing.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[typeshare::typeshare]
pub enum TimelineTriggerMode {
    /// Timeline starts only from an explicit timeline start command.
    Manual,
    /// Timeline follows start/stop events from its linked timecode.
    #[default]
    FollowTimecode,
}

/// How timeline-owned state is handled when seeking the linked timecode.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[typeshare::typeshare]
pub enum TimelineSeekBehavior {
    /// Move the playhead only and leave timeline-owned playback state untouched.
    MovePlayheadOnly,
    /// Rebuild timeline-owned state from the evaluated timeline plan at the seek target.
    #[default]
    ReconstructState,
}

/// How non-deterministic timeline actions are handled during seek reconstruction.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[typeshare::typeshare]
pub enum TimelineNondeterministicSeekBehavior {
    /// Ignore non-deterministic actions while reconstructing state.
    #[default]
    Ignore,
    /// Dispatch non-deterministic actions when seeking past them.
    Dispatch,
}

/// How timeline-owned state is handled when the linked timecode stops.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[typeshare::typeshare]
pub enum TimelineStopBehavior {
    /// Leave triggered actions and timeline-owned actions as-is.
    KeepState,
    /// Reset trigger state and release timeline-owned actions.
    #[default]
    ResetAndReleaseOwnedActions,
}

/// Timeline-level policy for playback lookahead.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
#[typeshare::typeshare]
pub enum TimelineLookaheadMode {
    /// Preserve source-local lookahead behavior without timeline-level preactivation.
    #[default]
    Inherit,
    /// Enable lookahead for all timeline-owned playback.
    Enabled,
    /// Disable lookahead for all timeline-owned playback.
    Disabled,
}

/// Source of beatgrid detection data
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
#[typeshare::typeshare]
pub enum BeatgridSource {
    /// Beatgrid generated automatically after audio changes
    #[default]
    Auto,
    /// Beatgrid generated from explicit user request
    Manual,
}

/// A detected beat marker on the timeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct BeatMarker {
    /// Beat position in timeline time.
    pub time: Duration,
    /// Zero-based beat index.
    pub beat_index: u32,
    /// Whether this marker is considered a downbeat (bar start).
    pub is_downbeat: bool,
    /// Optional per-marker confidence score in 0..1.
    pub confidence: Option<f32>,
}

/// Persisted beatgrid analysis data for a timeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct BeatgridData {
    /// Origin of the currently stored beatgrid.
    pub source: BeatgridSource,
    /// Fingerprint of the audio content used to generate this beatgrid.
    pub audio_fingerprint: String,
    /// Estimated tempo in beats per minute.
    pub bpm: f32,
    /// Beats per bar used for downbeat inference.
    pub beats_per_bar: u8,
    /// Beat and downbeat markers.
    pub markers: Vec<BeatMarker>,
    /// Overall confidence score in 0..1.
    pub confidence: f32,
}

/// Transient beatgrid proposal returned by detector before apply/reject.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct BeatgridProposal {
    /// Request identifier for apply/reject.
    #[serde(with = "nightfall::serde_uuid_simple")]
    #[typeshare(serialized_as = "String")]
    pub request_id: Uuid,
    /// Origin of the proposal.
    pub source: BeatgridSource,
    /// Fingerprint of the analyzed audio.
    pub audio_fingerprint: String,
    /// Estimated tempo in beats per minute.
    pub bpm: f32,
    /// Beats per bar used for downbeat inference.
    pub beats_per_bar: u8,
    /// Proposed beat and downbeat markers.
    pub markers: Vec<BeatMarker>,
    /// Overall confidence score in 0..1.
    pub confidence: f32,
}

/// Notification emitted when a beatgrid detection request starts.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct BeatgridDetectionStarted {
    /// Timeline UID associated with the request.
    #[serde(with = "nightfall::serde_uuid_simple")]
    #[typeshare(serialized_as = "String")]
    pub timeline_uid: Uuid,
    /// Request identifier.
    #[serde(with = "nightfall::serde_uuid_simple")]
    #[typeshare(serialized_as = "String")]
    pub request_id: Uuid,
}

/// Notification emitted when beatgrid detection produced a proposal.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct BeatgridDetectionReady {
    /// Timeline UID associated with the request.
    #[serde(with = "nightfall::serde_uuid_simple")]
    #[typeshare(serialized_as = "String")]
    pub timeline_uid: Uuid,
    /// Proposed beatgrid data.
    pub proposal: BeatgridProposal,
}

/// Notification emitted when beatgrid detection fails.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct BeatgridDetectionFailed {
    /// Timeline UID associated with the request.
    #[serde(with = "nightfall::serde_uuid_simple")]
    #[typeshare(serialized_as = "String")]
    pub timeline_uid: Uuid,
    /// Request identifier.
    #[serde(with = "nightfall::serde_uuid_simple")]
    #[typeshare(serialized_as = "String")]
    pub request_id: Uuid,
    /// Error details.
    pub error: String,
}

/// A labelled point used for timeline navigation and timing references.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct TimelineMarker {
    /// Unique identifier for this marker.
    #[serde(with = "nightfall::serde_uuid_simple")]
    #[typeshare(serialized_as = "String")]
    pub uid: Uuid,
    /// User-facing marker label.
    pub label: String,
    /// Marker position in timeline time.
    pub time: Duration,
    /// Optional CSS color for timeline display.
    pub color: Option<String>,
}

/// A labelled time span used to describe show sections.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct TimelineRegion {
    /// Unique identifier for this region.
    #[serde(with = "nightfall::serde_uuid_simple")]
    #[typeshare(serialized_as = "String")]
    pub uid: Uuid,
    /// User-facing region label.
    pub label: String,
    /// Region start in timeline time.
    pub start: Duration,
    /// Region end in timeline time.
    pub end: Duration,
    /// Optional CSS color for timeline display.
    pub color: Option<String>,
}

/// Persisted loop range for a timeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct TimelineLoopRange {
    /// Loop start in timeline time.
    pub start: Duration,
    /// Loop end in timeline time.
    pub end: Duration,
    /// Whether UI-side loop behavior is enabled.
    pub enabled: bool,
}

/// Longest overshoot past a loop end that a loop wrap carries into the next pass. Anything
/// further is a jump rather than a late frame; the same bound tells an external timecode's
/// jumps from its jitter.
pub const LOOP_OVERSHOOT_LIMIT: Duration = nightfall_timecode::external::POSITION_JUMP_THRESHOLD;

impl TimelineLoopRange {
    /// Where playback at timeline `position` continues after wrapping this loop, or `None`
    /// while `position` is still before the loop end (or the range is empty).
    ///
    /// The time played past the end carries over into the next pass, so a loop keeps its
    /// length however late the frame that notices the wrap runs. Playback overshoots by at most
    /// a frame, so a position [`LOOP_OVERSHOOT_LIMIT`] or more past the end (or a whole loop
    /// past it) came from a seek or a newly enabled loop, and restarts at the loop start.
    pub fn wrap(&self, position: Duration) -> Option<Duration> {
        let length = self
            .end
            .checked_sub(self.start)
            .filter(|length| !length.is_zero())?;
        let overshoot = position.checked_sub(self.end)?;
        Some(if overshoot < length.min(LOOP_OVERSHOOT_LIMIT) {
            self.start + overshoot
        } else {
            self.start
        })
    }
}

#[cfg(test)]
mod loop_range_tests {
    use super::*;

    /// Builds an enabled loop range between two millisecond positions.
    fn loop_range(start_ms: u64, end_ms: u64) -> TimelineLoopRange {
        TimelineLoopRange {
            start: Duration::from_millis(start_ms),
            end: Duration::from_millis(end_ms),
            enabled: true,
        }
    }

    /// Verifies positions before the loop end do not wrap, and empty or inverted ranges
    /// never wrap.
    #[test]
    fn wrap_waits_for_the_loop_end() {
        assert_eq!(
            loop_range(2000, 4000).wrap(Duration::from_millis(3999)),
            None
        );
        assert_eq!(
            loop_range(2000, 2000).wrap(Duration::from_millis(5000)),
            None
        );
        assert_eq!(
            loop_range(4000, 2000).wrap(Duration::from_millis(5000)),
            None
        );
    }

    /// Verifies a wrap carries the time played past the loop end into the next pass, so a
    /// late frame does not shorten the loop.
    #[test]
    fn wrap_carries_overshoot_into_the_next_pass() {
        let range = loop_range(2000, 4000);
        assert_eq!(
            range.wrap(Duration::from_millis(4000)),
            Some(Duration::from_millis(2000))
        );
        assert_eq!(
            range.wrap(Duration::from_millis(4016)),
            Some(Duration::from_millis(2016))
        );
        assert_eq!(
            range.wrap(Duration::from_millis(4249)),
            Some(Duration::from_millis(2249))
        );
        assert_eq!(
            loop_range(2000, 2100).wrap(Duration::from_millis(2150)),
            Some(Duration::from_millis(2050))
        );
    }

    /// Verifies a position further past the end than a frame could overshoot (or a whole
    /// short loop past it), which only a seek or a newly enabled loop produces, restarts the
    /// loop at its start instead of landing mid-loop.
    #[test]
    fn wrap_restarts_after_a_jump_past_the_end() {
        let range = loop_range(2000, 4000);
        assert_eq!(
            range.wrap(Duration::from_millis(4250)),
            Some(Duration::from_millis(2000))
        );
        assert_eq!(
            range.wrap(Duration::from_millis(5500)),
            Some(Duration::from_millis(2000))
        );
        assert_eq!(
            loop_range(2000, 2100).wrap(Duration::from_millis(2200)),
            Some(Duration::from_millis(2000))
        );
        assert_eq!(
            range.wrap(Duration::from_secs(90)),
            Some(Duration::from_millis(2000))
        );
    }
}

/// Runtime state describing whether a timeline action can currently preactivate.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[typeshare::typeshare]
pub enum TimelineLookaheadActionStatusKind {
    /// The action is safe to preactivate but is not currently asserting lookahead.
    Ready,
    /// The action has at least one assertion in the active timeline lookahead layer.
    Asserted,
    /// An intervening timeline action asserts a fixture needed by this action.
    BlockedByInterveningFixtureAssertions,
}

/// Timeline action that prevents a future action from preactivating lookahead.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[typeshare::typeshare]
pub struct TimelineLookaheadActionBlocker {
    /// Timeline track that owns the blocking action.
    pub track_id: String,
    /// Blocking timeline action identifier.
    pub action_id: String,
}

/// Runtime lookahead status for a single timeline action.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[typeshare::typeshare]
pub struct TimelineLookaheadActionStatus {
    /// Timeline definition UID that owns the action.
    #[serde(with = "nightfall::serde_uuid_simple")]
    #[typeshare(serialized_as = "String")]
    pub timeline_uid: Uuid,
    /// Timeline track that owns the action.
    pub track_id: String,
    /// Timeline action identifier.
    pub action_id: String,
    /// Current lookahead status.
    pub kind: TimelineLookaheadActionStatusKind,
    /// Intervening timeline actions that currently block this action's lookahead.
    pub blocking_actions: Vec<TimelineLookaheadActionBlocker>,
}

/// Runtime lookahead statuses for timeline actions.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct TimelineLookaheadActionStatuses {
    /// Current action statuses.
    pub statuses: Vec<TimelineLookaheadActionStatus>,
}

/// Sequence cue a timeline navigation action (Go, Back, or jump) leaves its clip on.
///
/// Resolved by replaying the timeline in position order, so it follows the action when it moves.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[typeshare::typeshare]
pub struct TimelinePlannedCue {
    /// Timeline definition UID that owns the action.
    #[serde(with = "nightfall::serde_uuid_simple")]
    #[typeshare(serialized_as = "String")]
    pub timeline_uid: Uuid,
    /// Timeline track that owns the action.
    pub track_id: String,
    /// Timeline action identifier.
    pub action_id: String,
    /// Sequence played by the action's clip.
    #[serde(with = "nightfall::serde_uuid_simple")]
    #[typeshare(serialized_as = "String")]
    pub sequence_uid: Uuid,
    /// Cue the sequence is on after the action runs, or `None` for an empty sequence.
    #[serde(default, with = "nightfall::serde_option_uuid_simple")]
    #[typeshare(serialized_as = "Option<String>")]
    pub cue_uid: Option<Uuid>,
}

/// Resolved sequence cues for every timeline navigation action, across all timelines.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct TimelinePlannedCuesByAction {
    /// Planned cue of every Go, Back, and jump action.
    pub cues: Vec<TimelinePlannedCue>,
}

/// A selected timeline object that can be edited by shared timeline commands.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
pub enum TimelineSelection {
    /// A timeline action.
    Action {
        /// Track identifier containing the action.
        track_id: String,
        /// Action identifier.
        action_id: String,
    },
    /// A marker point.
    Marker {
        /// Marker UID.
        #[serde(with = "nightfall::serde_uuid_simple")]
        #[typeshare(serialized_as = "String")]
        marker_uid: Uuid,
    },
    /// A region body, preserving duration while moving.
    RegionBody {
        /// Region UID.
        #[serde(with = "nightfall::serde_uuid_simple")]
        #[typeshare(serialized_as = "String")]
        region_uid: Uuid,
    },
    /// A region start handle.
    RegionStart {
        /// Region UID.
        #[serde(with = "nightfall::serde_uuid_simple")]
        #[typeshare(serialized_as = "String")]
        region_uid: Uuid,
    },
    /// A region end handle.
    RegionEnd {
        /// Region UID.
        #[serde(with = "nightfall::serde_uuid_simple")]
        #[typeshare(serialized_as = "String")]
        region_uid: Uuid,
    },
}

/// A Timeline connects audio playback with timecode and provides
/// a way to trigger events based on timecode position
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct Timeline {
    /// Identifiers for the timeline
    pub identifiers: Identifiers,
    /// The ID of the timecode this timeline is associated with
    #[serde(with = "nightfall::serde_uuid_simple")]
    #[typeshare(serialized_as = "String")]
    pub timecode_uid: Uuid,
    /// The time offset in the timecode where the audio should start
    pub timecode_start: Duration,
    /// Path to the audio file
    pub audio_path: String,
    /// Whether audio playback should follow this timeline.
    #[serde(default = "default_audio_enabled")]
    pub audio_enabled: bool,
    /// Optional end duration (if not set, will play until the audio file ends)
    pub end_time: Option<Duration>,
    /// How this timeline becomes active.
    #[serde(default)]
    pub trigger_mode: TimelineTriggerMode,
    /// How seek commands affect timeline-owned state.
    #[serde(default)]
    pub seek_behavior: TimelineSeekBehavior,
    /// How seek reconstruction handles timeline actions that cannot be materialized deterministically.
    #[serde(default)]
    pub nondeterministic_seek_behavior: TimelineNondeterministicSeekBehavior,
    /// How stop commands affect timeline-owned state.
    #[serde(default)]
    pub stop_behavior: TimelineStopBehavior,
    /// How timeline-owned playback should apply lookahead.
    #[serde(default)]
    pub lookahead: TimelineLookaheadMode,
    /// Tracks containing actions and parameters that respond to timecode
    pub tracks: Vec<Track>,
    /// Labelled marker points for navigation and timing references.
    #[serde(default)]
    pub markers: Vec<TimelineMarker>,
    /// Labelled region spans for show structure.
    #[serde(default)]
    pub regions: Vec<TimelineRegion>,
    /// Persisted loop range shared by all panels viewing this timeline.
    #[serde(default)]
    pub loop_range: Option<TimelineLoopRange>,
    /// BPM when using beat grid
    pub bpm: f32,
    /// Beats per bar when using beat grid
    pub beats_per_bar: u8,
    /// Whether beat grid mode is enabled
    #[serde(default)]
    pub use_beat_grid: bool,
    /// Persisted detected beatgrid data.
    #[serde(default)]
    pub beatgrid: Option<BeatgridData>,
    /// UI scroll behavior mode for timeline playback
    #[serde(default)]
    pub scroll_mode: TimelineScrollMode,
}

fn default_audio_enabled() -> bool {
    true
}

impl Timeline {
    /// Returns how many beats this timeline plays per second at its BPM, or one when the BPM
    /// is unset.
    pub fn beats_per_second(&self) -> f64 {
        let bpm = f64::from(self.bpm);
        if bpm.is_finite() && bpm > 0.0 {
            bpm / 60.0
        } else {
            1.0
        }
    }
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            identifiers: Identifiers::default(),
            timecode_uid: Uuid::new_v4(),
            timecode_start: Duration::ZERO,
            audio_path: String::new(),
            audio_enabled: true,
            end_time: None,
            trigger_mode: TimelineTriggerMode::FollowTimecode,
            seek_behavior: TimelineSeekBehavior::ReconstructState,
            nondeterministic_seek_behavior: TimelineNondeterministicSeekBehavior::Ignore,
            stop_behavior: TimelineStopBehavior::ResetAndReleaseOwnedActions,
            lookahead: TimelineLookaheadMode::Inherit,
            tracks: Vec::new(),
            markers: Vec::new(),
            regions: Vec::new(),
            loop_range: None,
            bpm: 120.0,
            beats_per_bar: 4,
            use_beat_grid: false,
            beatgrid: None,
            scroll_mode: TimelineScrollMode::Free,
        }
    }
}

impl HasIdentifiers for Timeline {
    fn identifiers(&self) -> &Identifiers {
        &self.identifiers
    }
}

/// A Track contains actions positioned along a timeline
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct Track {
    /// Unique identifier for this track
    pub id: String,
    /// Display name of the track
    pub label: String,
    /// Whether the track is muted
    pub muted: bool,
    /// Whether the track is soloed
    pub solo: bool,
    /// The list of actions on this track
    pub actions: Vec<Action>,
    /// Optional parameters that can be adjusted over time
    pub automation_lanes: Vec<AutomationLane>,
}

/// An action positioned on a track that triggers an action when timecode reaches its position
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct Action {
    /// Unique identifier for this action
    pub id: String,
    /// Display name of the action
    pub label: String,
    /// Position in milliseconds from the start of the timeline
    pub position: Duration,
    /// Duration in milliseconds
    pub duration: Duration,
    /// Bindable action invoked when timecode reaches the action.
    pub action: ActionReference,
}

impl Action {
    /// Resolves the timeline meaning of this action through its domain capabilities.
    pub fn kind(&self, registry: Option<&ActionRegistry>) -> ActionKind {
        ActionKind::resolve(&self.action, registry)
    }
}

/// Timeline meaning of an action, resolved from its reference through domain capabilities.
///
/// Persisted timelines store only [`ActionReference`]s. Domains describe how the timeline
/// plans and replays their actions by registering [`TimelinePlaybackActionPlan`] or
/// [`TimelineEvalActionPlan`] capabilities; actions without either run live as registered
/// invocations and are skipped when seeking.
#[derive(Debug, Clone, PartialEq)]
pub enum ActionKind {
    /// Play a cue as a transient timeline-owned playback lasting the action's duration.
    FireCue(Uuid),
    /// Start a clip.
    StartClip(Uuid),
    /// Stop a clip.
    StopClip(Uuid),
    /// Advance a sequence on a clip.
    AdvanceSequence(Uuid),
    /// Go back in a sequence on a clip.
    BackSequence(Uuid),
    /// Set the speed multiplier for a clip's active playback.
    SetClipSpeed {
        /// The unique ID of the clip to control.
        uid: Uuid,
        /// Playback clock speed multiplier.
        speed: f32,
    },
    /// Jump a clip's sequence to a cue, wherever the cue sits in the sequence.
    JumpToCue {
        /// The unique ID of the clip whose sequence jumps.
        uid: Uuid,
        /// The unique ID of the cue to jump to.
        cue: Uuid,
    },
    /// Evaluate desk command text and track the playbacks it starts.
    DeskEval(String),
    /// Invoke a registered action live, without deterministic seek reconstruction.
    RegisteredAction(ActionReference),
}

impl ActionKind {
    /// Resolves a stored action reference to its timeline meaning.
    ///
    /// Without a registry, or for actions that expose no timeline capability, the action is
    /// invoked live as a registered action.
    ///
    /// A capability that fails to decode the stored arguments is logged and the action falls
    /// back to live invocation, which reports the same failure when it fires. Command ingress
    /// rejects such actions, so this only happens for timelines loaded from older showfiles.
    pub fn resolve(action: &ActionReference, registry: Option<&ActionRegistry>) -> Self {
        let Some(registry) = registry else {
            return Self::RegisteredAction(action.clone());
        };
        match Self::resolve_planned(action, registry) {
            Ok(Some(kind)) => kind,
            Ok(None) => Self::RegisteredAction(action.clone()),
            Err(error) => {
                warn_invalid_plan_once(action, &error);
                Self::RegisteredAction(action.clone())
            }
        }
    }

    /// Resolves a stored reference through the timeline planning capabilities.
    ///
    /// Returns `Ok(None)` for actions without a timeline capability, and the capability's
    /// failure when the stored arguments cannot be planned.
    fn resolve_planned(
        action: &ActionReference,
        registry: &ActionRegistry,
    ) -> Result<Option<Self>, InvocationError> {
        if is_client_action(&action.id) {
            return Ok(None);
        }
        if let Some(plan) = registry.resolve_capability::<TimelinePlaybackActionPlan>(action)? {
            let uid = plan.owner_uid;
            return Ok(Some(match plan.kind {
                TimelinePlaybackActionKind::Start => Self::StartClip(uid),
                TimelinePlaybackActionKind::Stop => Self::StopClip(uid),
                TimelinePlaybackActionKind::FireCue => Self::FireCue(uid),
                TimelinePlaybackActionKind::SetSpeed(speed) => Self::SetClipSpeed { uid, speed },
                TimelinePlaybackActionKind::GotoCue(cue) => Self::JumpToCue { uid, cue },
                TimelinePlaybackActionKind::Intervene(intervention) => match intervention {
                    PlannedPlaybackInterventionKind::SequenceGo => Self::AdvanceSequence(uid),
                    PlannedPlaybackInterventionKind::SequenceBack => Self::BackSequence(uid),
                    PlannedPlaybackInterventionKind::SequenceGotoCue(position) => {
                        return Err(InvocationError::new(
                            "timeline.goto_position_unplannable",
                            format!(
                                "Actions jump to a cue, not to position {position}; \
                                 use TimelinePlaybackActionKind::GotoCue"
                            ),
                        ));
                    }
                    PlannedPlaybackInterventionKind::Stop => Self::StopClip(uid),
                },
            }));
        }
        Ok(registry
            .resolve_capability::<TimelineEvalActionPlan>(action)?
            .map(|eval| Self::DeskEval(eval.command)))
    }

    /// Returns the persisted action reference that resolves to this timeline meaning.
    pub fn to_reference(&self) -> ActionReference {
        match self {
            Self::FireCue(uid) => fire_cue_action(*uid),
            Self::StartClip(uid) => start_clip_action(*uid),
            Self::StopClip(uid) => stop_clip_action(*uid),
            Self::AdvanceSequence(uid) => go_clip_action(*uid),
            Self::BackSequence(uid) => back_clip_action(*uid),
            Self::SetClipSpeed { uid, speed } => set_clip_speed_action(*uid, *speed),
            Self::JumpToCue { uid, cue } => goto_clip_action(*uid, *cue),
            Self::DeskEval(command) => desk_eval_action(command.clone()),
            Self::RegisteredAction(action) => action.clone(),
        }
    }
}

/// Stored references whose timeline plan failed, already reported in the log.
static REPORTED_INVALID_PLANS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Logs a warning the first time a stored reference fails timeline planning.
///
/// Timeline playback resolves actions every frame, so each distinct reference is reported
/// once per process instead of flooding the log.
fn warn_invalid_plan_once(action: &ActionReference, error: &InvocationError) {
    let key = format!("{}:{}", action.id.as_str(), action.arguments);
    let first = REPORTED_INVALID_PLANS
        .lock()
        .map(|mut reported| reported.insert(key))
        .unwrap_or(true);
    if first {
        tracing::warn!(
            action_id = action.id.as_str(),
            code = %error.code,
            message = %error.message,
            "timeline_action_plan_invalid; running it as a live action without seek support"
        );
    }
}

/// Validates an action reference before a timeline command stores it.
///
/// The action must be registered and allowed on the timeline surface, its arguments must fit
/// its parameters, and any timeline planning capability must accept them. Missing targets
/// are not rejected: timelines may reference clips or cues that are created later.
pub fn validate_timeline_action(
    registry: &ActionRegistry,
    action: &ActionReference,
) -> Result<(), InvocationError> {
    registry.validate_reference(action, ActionSurface::Timeline)?;
    ActionKind::resolve_planned(action, registry).map(drop)
}

/// A parameter that can be adjusted over time with a curve of control points
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct AutomationLane {
    /// Unique identifier for this automation lane
    pub id: String,
    /// Display name of the parameter
    pub name: String,
    /// CSS color for display in the UI
    pub color: String,
    /// Control points that define the parameter curve
    pub points: Vec<AutomationPoint>,
    /// The type of parameter and what it controls
    pub parameter_type: ParameterType,
}

/// A point on a parameter curve
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct AutomationPoint {
    /// Time position in milliseconds
    pub position: Duration,
    /// Parameter value (normalized 0-1)
    pub value: f32,
}

/// The type of parameter and what it controls
#[derive(Debug, Clone, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
pub enum ParameterType {
    /// Controls a global variable
    GlobalVariable(String),
    /// Controls a clip's playback speed
    #[serde(serialize_with = "nightfall::serde_uuid_simple::serialize")]
    ClipSpeed(Uuid),
}

/// Runtime playback, recording, and cursor state for a timeline.
/// Note: We intentionally don't store current_time here to avoid unnecessary change detection.
/// Current time is derived from the associated timecode when needed.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TimelineState {
    /// The ID of the timeline
    pub timeline_id: u32,
    /// Whether the timeline is currently active
    pub is_active: bool,
}
