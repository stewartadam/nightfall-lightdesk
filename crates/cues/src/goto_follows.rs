// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! What a saved Go to cue jump lands on after its sequence's cues are inserted or reordered.
//!
//! A saved jump names its cue, so by default it follows that cue wherever it moves. When the
//! desk prefers positions instead, storing a sequence in a new step order also points each
//! saved jump into that sequence at the cue now in its cue's old step, in the same undo step.

use std::collections::{HashMap, HashSet};

use bevy_app::App;
use bevy_ecs::prelude::*;
use nightfall_actions::{ActionRetargetPlanners, ActionRewrite};
use nightfall_clips::{Clip, Source, retarget_goto_cue};
use nightfall_engine::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::CueCommand;
use crate::cue::Sequence;

/// Cue behavior saved with the showfile.
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(default)]
pub struct CueSettings {
    /// What a saved Go to cue jump lands on after its sequence's cues are reordered.
    pub goto_follows: GotoCueFollows,
}

impl CueSettings {
    /// Section these settings are saved and sent under.
    pub const SECTION: SettingsSection<Self> = SettingsSection::new("cues");
}

/// What a saved Go to cue jump lands on after its sequence's cues are inserted or reordered.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[typeshare::typeshare]
pub enum GotoCueFollows {
    /// The jump keeps landing on the cue it was saved with, wherever that cue moves.
    #[default]
    Cue,
    /// The jump lands on whichever cue now sits in the step its cue held.
    Position,
}

/// Commands that change [`CueSettings`].
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
#[serde(deny_unknown_fields)]
pub enum CueSettingsCommand {
    /// Set what saved Go to cue jumps land on after their sequence's cues are reordered.
    SetGotoFollows(GotoCueFollows),
}

impl IngressCommand for CueSettingsCommand {}

/// Writes one cue settings change; these edits cannot fail.
fn apply(command: &CueSettingsCommand, settings: &mut CueSettings) -> Result<(), CommandError> {
    match command {
        CueSettingsCommand::SetGotoFollows(value) => settings.goto_follows = *value,
    }
    Ok(())
}

/// Returns, for each step whose cue changed between `before` and `after`, the cue that used
/// to sit there mapped to the cue that sits there now.
///
/// Steps past the end of the shorter order are left out, so a jump to a step that no longer
/// exists keeps its cue.
fn position_retargets(before: &[Uuid], after: &[Uuid]) -> HashMap<Uuid, Uuid> {
    before
        .iter()
        .zip(after)
        .filter(|(old, new)| old != new)
        .map(|(old, new)| (*old, *new))
        .collect()
}

/// Returns the commands that point saved jumps into `sequence` at the cue now in their cue's
/// old step, or nothing when the stored sequence's order is unchanged, no clip plays it, or
/// storing it will fail.
fn goto_retarget_commands(world: &mut World, sequence: &Sequence) -> Vec<DynEnginePayload> {
    let sequence_uid = sequence.identifiers.uid;
    let sequences = world.resource::<DataProvider<Sequence>>();
    if sequences.validate_add(sequence).is_err() {
        return Vec::new();
    }
    let Ok(before) = sequences
        .get(sequence_uid)
        .map(|stored| stored.steps.iter().map(|step| step.0).collect::<Vec<_>>())
    else {
        return Vec::new();
    };
    let after = sequence.steps.iter().map(|step| step.0).collect::<Vec<_>>();
    let cues = position_retargets(&before, &after);
    if cues.is_empty() {
        return Vec::new();
    }
    let clips = world
        .query::<&Clip>()
        .iter(world)
        .filter(|clip| matches!(clip.source, Some(Source::Sequence(uid)) if uid == sequence_uid))
        .map(|clip| clip.identifiers.uid)
        .collect::<HashSet<_>>();
    if clips.is_empty() {
        return Vec::new();
    }
    let rewrite = ActionRewrite::new(move |action| retarget_goto_cue(action, &clips, &cues));
    world
        .get_resource::<ActionRetargetPlanners>()
        .map(|planners| planners.plan(world, &rewrite))
        .unwrap_or_default()
}

/// Adds, to each pending sequence store that reorders an existing sequence, the commands that
/// point saved jumps into it at the cue now in their cue's old step, when the desk prefers
/// positions.
///
/// The added commands share the store's undo step and completion, so undo restores every
/// rewritten jump exactly as it was, whatever the setting is by then. Undo and redo replay
/// stored inverses rather than commands, so they never pass through here.
///
/// Each rewrite is planned from the show as it stands before this frame's commands apply, so
/// two reorders of one sequence in the same frame are both measured against its stored order.
fn expand_goto_retargets(world: &mut World) {
    if world.resource::<CueSettings>().goto_follows != GotoCueFollows::Position {
        return;
    }
    let envelopes = world.resource_mut::<PendingCommandBuffer>().drain();
    let mut expanded = Vec::with_capacity(envelopes.len());
    for envelope in envelopes {
        let commands = match envelope.payload.as_any().downcast_ref::<CueCommand>() {
            Some(CueCommand::StoreSequence(sequence)) => goto_retarget_commands(world, sequence),
            _ => Vec::new(),
        };
        let mut tracker = world.resource_mut::<CommandTracker>();
        if !commands.is_empty()
            && tracker.is_active(envelope.command_id)
            && let Err(error) =
                tracker.add_expected_completions(envelope.command_id, commands.len())
        {
            tracing::error!(%error, "goto_retarget_completion_join_failed");
            expanded.push(envelope);
            continue;
        }
        let (command_id, undo_id) = (envelope.command_id, envelope.undo_id);
        expanded.push(envelope);
        expanded.extend(
            commands
                .into_iter()
                .map(|command| PayloadEnvelope::with_context(command_id, undo_id, command)),
        );
    }
    let mut pending = world.resource_mut::<PendingCommandBuffer>();
    for envelope in expanded {
        pending.push(envelope);
    }
}

/// Registers the cue settings section, its command and the jump retargeting expansion.
pub(crate) fn register(app: &mut App) {
    app.register_settings_section(CueSettings::SECTION);
    app.add_settings_command(apply);
    app.add_systems(
        ApplyCommands,
        expand_goto_retargets
            .after(DeskEventSet::EvalExpansion)
            .in_set(PendingCommandExpansion),
    );
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use nightfall::prelude::Identifiers;
    use nightfall_actions::ActionReference;
    use nightfall_clips::goto_clip_action;

    use super::*;

    /// UID of the sequence the test world stores.
    const SEQUENCE: Uuid = Uuid::from_u128(100);
    /// UID of the clip that plays the stored sequence.
    const CLIP: Uuid = Uuid::from_u128(200);

    /// Builds a sequence holding `steps` in order.
    fn sequence(steps: &[Uuid]) -> Sequence {
        Sequence {
            identifiers: Identifiers {
                id: 1,
                uid: SEQUENCE,
                label: "Main".to_string(),
            },
            steps: steps.iter().copied().map(Into::into).collect(),
            ..Default::default()
        }
    }

    /// Builds a world storing `steps` as the sequence a clip plays, with one store holding
    /// `actions`, and returns it with the store's rewritten references as planned.
    fn world_with_store(
        steps: &[Uuid],
        actions: Vec<ActionReference>,
    ) -> (World, Arc<Mutex<Vec<ActionReference>>>) {
        let mut world = World::new();
        let mut sequences = DataProvider::<Sequence>::default();
        sequences.add(sequence(steps)).unwrap();
        world.insert_resource(sequences);
        world.spawn(Clip {
            identifiers: Identifiers {
                id: 1,
                uid: CLIP,
                label: "Main".to_string(),
            },
            source: Some(Source::Sequence(SEQUENCE)),
            ..Default::default()
        });
        let planned = Arc::new(Mutex::new(Vec::new()));
        let mut planners = ActionRetargetPlanners::default();
        let recorded = planned.clone();
        planners.register(move |_world, rewrite| {
            let mut recorded = recorded.lock().unwrap();
            actions
                .iter()
                .filter_map(|action| rewrite.rewritten(action))
                .map(|action| {
                    recorded.push(action);
                    Box::new(CueSettingsCommand::SetGotoFollows(GotoCueFollows::Cue))
                        as DynEnginePayload
                })
                .collect()
        });
        world.insert_resource(planners);
        (world, planned)
    }

    /// Verifies swapping two steps maps each cue to the other and leaves unmoved steps alone.
    #[test]
    fn swapped_steps_map_to_each_other() {
        let [a, b, c] = [1, 2, 3].map(Uuid::from_u128);
        let retargets = position_retargets(&[a, b, c], &[b, a, c]);
        assert_eq!(retargets, HashMap::from([(a, b), (b, a)]));
    }

    /// Verifies inserting a cue maps each cue at or after the insertion to the cue that now
    /// holds its step.
    #[test]
    fn inserted_step_shifts_later_cues() {
        let [a, b, c, new] = [1, 2, 3, 4].map(Uuid::from_u128);
        let retargets = position_retargets(&[a, b, c], &[a, new, b, c]);
        assert_eq!(retargets, HashMap::from([(b, new), (c, b)]));
    }

    /// Verifies storing a reordered sequence plans a rewrite of each saved jump of its clip to
    /// the cue now in its old step, and leaves other clips' jumps and unmoved cues alone.
    #[test]
    fn reorder_plans_jumps_to_the_cue_in_their_step() {
        let [a, b, c] = [1, 2, 3].map(Uuid::from_u128);
        let other_clip = Uuid::from_u128(999);
        let (mut world, planned) = world_with_store(
            &[a, b, c],
            vec![
                goto_clip_action(CLIP, a),
                goto_clip_action(CLIP, c),
                goto_clip_action(other_clip, a),
            ],
        );

        let commands = goto_retarget_commands(&mut world, &sequence(&[b, a, c]));

        assert_eq!(commands.len(), 1);
        assert_eq!(*planned.lock().unwrap(), vec![goto_clip_action(CLIP, b)]);
    }

    /// Verifies storing a sequence in its current order, or a sequence not stored yet, plans
    /// nothing.
    #[test]
    fn unchanged_or_new_sequence_plans_nothing() {
        let [a, b] = [1, 2].map(Uuid::from_u128);
        let (mut world, planned) = world_with_store(&[a, b], vec![goto_clip_action(CLIP, a)]);

        assert!(goto_retarget_commands(&mut world, &sequence(&[a, b])).is_empty());
        let mut new_sequence = sequence(&[b, a]);
        new_sequence.identifiers.uid = Uuid::from_u128(101);
        assert!(goto_retarget_commands(&mut world, &new_sequence).is_empty());
        assert!(planned.lock().unwrap().is_empty());
    }
}
