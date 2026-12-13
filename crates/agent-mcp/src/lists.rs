// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Lists of the show's objects for agents, by the IDs operators use.
//!
//! Agents address objects by these IDs in action arguments and on the command line, so the
//! rows never carry UIDs.

use bevy_ecs::prelude::World;
use nightfall::prelude::{HasIdentifiers, Macro};
use nightfall_clips::{Clip, Source, clip_live_state};
use nightfall_controls::prelude::{FaderAssignment, Faders, Master, MasterKind};
use nightfall_cues::prelude::{Cue, Sequence, SequenceCueId};
use nightfall_engine::prelude::DataProvider;
use nightfall_timeline::prelude::Timeline;
use serde::Serialize;
use uuid::Uuid;

/// An object that agents need nothing more about than its ID and name.
#[derive(Debug, Serialize, PartialEq)]
pub struct ObjectRow {
    /// ID the operator knows the object by.
    pub id: u32,
    /// Name the user gave the object.
    pub name: String,
}

/// What a clip plays.
#[derive(Debug, Serialize, PartialEq)]
pub struct ClipSourceRow {
    /// Kind of object, such as "sequence".
    pub kind: &'static str,
    /// The sequence's ID, for clips that play one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u32>,
}

/// One clip and whether it is playing.
#[derive(Debug, Serialize, PartialEq)]
pub struct ClipRow {
    /// Clip ID.
    pub id: u32,
    /// Name the user gave the clip.
    pub name: String,
    /// What the clip plays, unless it is empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<ClipSourceRow>,
    /// Whether the clip is running.
    pub running: bool,
    /// Level the running clip plays at, in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_percent: Option<f32>,
}

/// One cue of a sequence.
#[derive(Debug, Serialize, PartialEq)]
pub struct CueRow {
    /// The cue's ID within its sequence, such as "1.5".
    pub id: SequenceCueId,
    /// One-based step of the cue in its sequence, which differs from its ID when cues
    /// are out of order.
    pub step: usize,
    /// Name the user gave the cue.
    pub name: String,
}

/// One sequence with its cues in playing order.
#[derive(Debug, Serialize, PartialEq)]
pub struct SequenceRow {
    /// Sequence ID.
    pub id: u32,
    /// Name the user gave the sequence.
    pub name: String,
    /// The sequence's cues, in the order they play.
    pub cues: Vec<CueRow>,
}

/// One master and its level.
#[derive(Debug, Serialize, PartialEq)]
pub struct MasterRow {
    /// Master ID.
    pub id: u32,
    /// Name the user gave the master.
    pub name: String,
    /// What the master scales: "intensity" or "speed".
    pub kind: &'static str,
    /// Level in percent; 100 leaves a speed master's playbacks at normal speed.
    pub level_percent: f32,
}

/// One fader and what it drives.
#[derive(Debug, Serialize, PartialEq)]
pub struct FaderRow {
    /// Fader ID.
    pub id: u32,
    /// ID of the clip the fader drives.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<u32>,
    /// ID of the master the fader drives.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub master: Option<u32>,
}

/// Lists clips by ID, with what they play and whether they are running.
pub fn clips(world: &World) -> Vec<ClipRow> {
    let Some(mut query) = world.try_query::<&Clip>() else {
        return Vec::new();
    };
    let mut rows: Vec<ClipRow> = query
        .iter(world)
        .map(|clip| {
            let id = clip.identifiers.id;
            let (level, running) = clip_live_state(world, id);
            ClipRow {
                id,
                name: clip.identifiers.label.clone(),
                source: clip
                    .source
                    .as_ref()
                    .map(|source| clip_source(world, source)),
                running,
                level_percent: running.then_some(level),
            }
        })
        .collect();
    rows.sort_by_key(|row| row.id);
    rows
}

/// Describes what a clip plays, with the ID of its sequence so agents can find their cues.
fn clip_source(world: &World, source: &Source) -> ClipSourceRow {
    let (kind, id) = match source {
        Source::Sequence(uid) => (
            "sequence",
            world
                .get_resource::<DataProvider<Sequence>>()
                .and_then(|sequences| sequences.get(*uid).ok().map(|it| it.identifiers.id)),
        ),
        Source::Fx(_) => ("fx", None),
        Source::Flow(_) => ("flow", None),
        Source::StepFx(_) => ("step fx", None),
        Source::FxModule(_) => ("fx module", None),
    };
    ClipSourceRow { kind, id }
}

/// Lists sequences by ID with their cues in playing order, or only sequence `id`.
pub fn sequences(world: &World, id: Option<u32>) -> Vec<SequenceRow> {
    let (Some(sequences), Some(cues)) = (
        world.get_resource::<DataProvider<Sequence>>(),
        world.get_resource::<DataProvider<Cue>>(),
    ) else {
        return Vec::new();
    };
    let mut rows: Vec<SequenceRow> = sequences
        .iter()
        .filter(|entry| id.is_none_or(|id| entry.identifiers.id == id))
        .map(|entry| {
            let sequence = entry.value();
            let cues = sequence
                .steps
                .iter()
                .enumerate()
                .filter_map(|(index, step)| {
                    let cue = cues.get(Uuid::from(*step)).ok()?;
                    Some(CueRow {
                        id: SequenceCueId {
                            sequence: sequence.identifiers.id,
                            cue: cue.identifiers.id,
                        },
                        step: index + 1,
                        name: cue.identifiers.label.clone(),
                    })
                })
                .collect();
            SequenceRow {
                id: sequence.identifiers.id,
                name: sequence.identifiers.label.clone(),
                cues,
            }
        })
        .collect();
    rows.sort_by_key(|row| row.id);
    rows
}

/// Lists masters by ID with their levels.
pub fn masters(world: &World) -> Vec<MasterRow> {
    let Some(masters) = world.get_resource::<DataProvider<Master>>() else {
        return Vec::new();
    };
    let mut rows: Vec<MasterRow> = masters
        .iter()
        .map(|master| MasterRow {
            id: master.identifiers.id,
            name: master.identifiers.label.clone(),
            kind: match master.kind {
                MasterKind::InhibitiveIntensity => "intensity",
                MasterKind::PlaybackSpeed => "speed",
            },
            level_percent: master.level_percent,
        })
        .collect();
    rows.sort_by_key(|row| row.id);
    rows
}

/// Lists every fader with the clip or master it drives.
pub fn faders(world: &World) -> Vec<FaderRow> {
    let Some(faders) = world.get_resource::<Faders>() else {
        return Vec::new();
    };
    (1..)
        .zip(faders.fader_configs())
        .map(|(id, fader)| {
            let (clip, master) = match fader.assignment {
                Some(FaderAssignment::Clip(clip)) => (Some(clip), None),
                Some(FaderAssignment::Master(master)) => (None, Some(master)),
                None => (None, None),
            };
            FaderRow { id, clip, master }
        })
        .collect()
}

/// Lists macros by ID.
pub fn macros(world: &World) -> Vec<ObjectRow> {
    stored_objects::<Macro>(world)
}

/// Lists timelines by ID.
pub fn timelines(world: &World) -> Vec<ObjectRow> {
    stored_objects::<Timeline>(world)
}

/// Lists the IDs and names of the objects in a data provider, by ID.
fn stored_objects<T>(world: &World) -> Vec<ObjectRow>
where
    T: HasIdentifiers + Send + Sync + 'static,
{
    let Some(objects) = world.get_resource::<DataProvider<T>>() else {
        return Vec::new();
    };
    let mut rows: Vec<ObjectRow> = objects
        .iter()
        .map(|object| ObjectRow {
            id: object.identifiers().id,
            name: object.identifiers().label.clone(),
        })
        .collect();
    rows.sort_by_key(|row| row.id);
    rows
}

#[cfg(test)]
mod tests {
    use nightfall::prelude::Identifiers;

    use super::*;

    /// Builds identifiers with a fresh UID.
    fn identifiers(id: u32, label: &str) -> Identifiers {
        Identifiers {
            id,
            label: label.into(),
            ..Default::default()
        }
    }

    /// Verifies cues read as sequence and cue ID, in playing order with their step,
    /// so two sequences' cue 5 stay distinct and an out-of-order cue shows where it plays.
    #[test]
    fn cue_ids_name_their_sequence() {
        let mut cues = DataProvider::<Cue>::default();
        let mut sequences = DataProvider::<Sequence>::default();
        for (id, cue_ids) in [(2, vec![5]), (1, vec![5, 3])] {
            let steps = cue_ids
                .into_iter()
                .map(|cue_id| {
                    let cue = Cue {
                        identifiers: identifiers(cue_id, "Look"),
                        ..Default::default()
                    };
                    let uid = cue.identifiers.uid;
                    cues.add(cue).expect("cue should be stored");
                    uid.into()
                })
                .collect();
            sequences
                .add(Sequence {
                    identifiers: identifiers(id, "Song"),
                    steps,
                    ..Default::default()
                })
                .expect("sequence should be stored");
        }
        let mut world = World::new();
        world.insert_resource(cues);
        world.insert_resource(sequences);

        let listed = super::sequences(&world, None);
        assert_eq!(listed.iter().map(|it| it.id).collect::<Vec<_>>(), [1, 2]);
        let first: Vec<_> = listed[0]
            .cues
            .iter()
            .map(|cue| (cue.id.to_string(), cue.step))
            .collect();
        assert_eq!(first, [("1.5".to_owned(), 1), ("1.3".to_owned(), 2)]);
        let second = super::sequences(&world, Some(2));
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].cues[0].id.to_string(), "2.5");
    }

    /// Verifies clips list by ID with the ID of the sequence they play.
    #[test]
    fn clips_name_the_sequence_they_play() {
        let sequence = Sequence {
            identifiers: identifiers(4, "Song"),
            ..Default::default()
        };
        let source = Source::Sequence(sequence.identifiers.uid);
        let mut sequences = DataProvider::<Sequence>::default();
        sequences.add(sequence).expect("sequence should be stored");
        let mut world = World::new();
        world.insert_resource(sequences);
        world.spawn(Clip {
            identifiers: identifiers(9, "Empty"),
            ..Default::default()
        });
        world.spawn(Clip {
            identifiers: identifiers(2, "Main"),
            source: Some(source),
            ..Default::default()
        });

        let listed = clips(&world);
        assert_eq!(listed[0].id, 2);
        assert_eq!(
            listed[0].source,
            Some(ClipSourceRow {
                kind: "sequence",
                id: Some(4),
            })
        );
        assert!(!listed[0].running);
        assert_eq!(listed[1].id, 9);
        assert_eq!(listed[1].source, None);
    }
}
