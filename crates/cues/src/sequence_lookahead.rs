// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Lookahead state shown by the sequence editor, kept up to date as definitions change.
//!
//! Finding out what a cue can preset means materializing it over all of its fixtures, which takes
//! milliseconds on a large show, and the engine thread that does it also renders DMX output. An
//! edit therefore materializes only the changed cues, and only in sequences that use lookahead.

use std::collections::HashMap;

use bevy_ecs::prelude::*;
use bevy_ecs::system::SystemParam;
use moonshine_kind::InstanceRef;
use nightfall::prelude::Group;
use nightfall_compositor::prelude::*;
use nightfall_engine::prelude::*;
use nightfall_fixtures::prelude::{FixtureDataProviderExt, Parameter};
use nightfall_selection_runtime::SpatialSelectionResolver;
use uuid::Uuid;

use crate::cue::{Cue, Sequence};
use crate::definition_changes::DefinitionCursor;
use crate::materialized_cue::MaterializedCue;
use crate::materialized_sequence::CueLookaheadProfile;
use crate::websocket::{SequenceLookaheadRowState, SequenceLookaheadStateMessage};

/// Every store the sequence lookahead state is derived from.
#[derive(SystemParam)]
pub struct SequenceLookaheadInputs<'w, 's> {
    sequences: Res<'w, DataProvider<Sequence>>,
    cues: Res<'w, DataProvider<Cue>>,
    groups: Res<'w, DataProvider<Group>>,
    fixtures: Res<'w, FixtureDataProviderExt>,
    parameters: Query<'w, 's, InstanceRef<'static, Parameter>>,
    selection_resolver: SpatialSelectionResolver<'w>,
}

/// Lookahead state of every sequence, with the per-cue results it was built from.
#[derive(Default)]
pub struct SequenceLookaheadStates {
    /// How far the state has followed the cue and sequence stores.
    cursor: DefinitionCursor,
    /// Lookahead profiles of the cues in sequences that use lookahead.
    profiles: HashMap<Uuid, CueLookaheadProfile>,
    /// Current state of every sequence.
    states: HashMap<Uuid, SequenceLookaheadStateMessage>,
}

impl SequenceLookaheadStates {
    /// Brings the state up to date with its inputs and returns whether any of it changed.
    ///
    /// A cue or sequence edit rebuilds the sequences it affects. Fixture and group changes can
    /// alter what any cue selects, so they rebuild every sequence.
    pub(crate) fn refresh(&mut self, inputs: &SequenceLookaheadInputs) -> bool {
        let changes = self.cursor.advance(&inputs.cues, &inputs.sequences);
        let selections_changed = inputs.fixtures.is_changed() || inputs.groups.is_changed();
        if !selections_changed && changes.is_empty() {
            return false;
        }

        self.profiles
            .retain(|cue_uid, _| !selections_changed && !changes.cues.contains(cue_uid));
        let stored_count = self.states.len();
        self.states
            .retain(|sequence_uid, _| inputs.sequences.get(*sequence_uid).is_ok());
        let mut updated = self.states.len() != stored_count;

        for entry in inputs.sequences.iter() {
            let sequence = entry.value();
            if !selections_changed && !changes.affect_sequence(sequence) {
                continue;
            }
            let state = self.sequence_state(sequence, inputs);
            let previous = self.states.get(&sequence.identifiers.uid);
            if previous != Some(&state) {
                self.states.insert(sequence.identifiers.uid, state);
                updated = true;
            }
        }
        updated
    }

    /// Returns the current state of every sequence, in no particular order.
    pub(crate) fn messages(&self) -> Vec<SequenceLookaheadStateMessage> {
        self.states.values().cloned().collect()
    }

    /// Builds the editor rows of one sequence, one per cue and cue part.
    fn sequence_state(
        &mut self,
        sequence: &Sequence,
        inputs: &SequenceLookaheadInputs,
    ) -> SequenceLookaheadStateMessage {
        let steps = sequence
            .steps
            .iter()
            .filter_map(|cue_uid| inputs.cues.get(cue_uid.0).ok())
            .map(|cue| (*cue).clone())
            .collect::<Vec<_>>();
        let sources = self.source_steps(sequence.wrap, &steps, inputs);
        let rows = steps
            .iter()
            .zip(sources)
            .flat_map(|(cue, sources)| {
                let source_cue_ids = sources
                    .into_iter()
                    .map(|index| steps[index].identifiers.id)
                    .collect();
                cue_rows(cue, source_cue_ids)
            })
            .collect();
        SequenceLookaheadStateMessage {
            sequence_uid: sequence.identifiers.uid,
            rows,
        }
    }

    /// Returns, for each step, the later steps it can preset values for.
    ///
    /// Materializes the cues without a stored profile, unless no step uses lookahead.
    fn source_steps(
        &mut self,
        wrap: bool,
        steps: &[Cue],
        inputs: &SequenceLookaheadInputs,
    ) -> Vec<Vec<usize>> {
        if !steps.iter().any(uses_lookahead) {
            return vec![Vec::new(); steps.len()];
        }
        for cue in steps {
            self.profiles.entry(cue.identifiers.uid).or_insert_with(|| {
                let materialized = MaterializedCue::materialize(
                    cue,
                    &inputs.fixtures,
                    &inputs.parameters,
                    &inputs.selection_resolver,
                );
                CueLookaheadProfile::from_cue(&materialized, &inputs.fixtures, &inputs.parameters)
            });
        }
        let profiles = steps
            .iter()
            .map(|cue| &self.profiles[&cue.identifiers.uid])
            .collect::<Vec<_>>();
        lookahead_source_steps(&profiles, wrap)
    }
}

/// Returns whether the cue or one of its parts opts in to lookahead.
fn uses_lookahead(cue: &Cue) -> bool {
    cue.lookahead == Some(true) || cue.parts.iter().any(|part| part.lookahead_inheriting(cue))
}

/// Builds the row of a cue, followed by the rows of its body and its parts.
fn cue_rows(cue: &Cue, source_cue_ids: Vec<u32>) -> Vec<SequenceLookaheadRowState> {
    let cue_uid = cue.identifiers.uid;
    let cue_row = SequenceLookaheadRowState {
        cue_uid,
        part_id: None,
        lookahead_enabled: cue.lookahead == Some(true)
            || cue.parts.iter().any(|part| part.lookahead == Some(true)),
        source_cue_ids,
    };
    let body_row = SequenceLookaheadRowState {
        cue_uid,
        part_id: Some(0),
        lookahead_enabled: cue.lookahead == Some(true),
        source_cue_ids: Vec::new(),
    };
    let part_rows = cue.parts.iter().map(|part| SequenceLookaheadRowState {
        cue_uid,
        part_id: Some(part.identifiers.id),
        lookahead_enabled: part.lookahead_inheriting(cue),
        source_cue_ids: Vec::new(),
    });
    [cue_row, body_row].into_iter().chain(part_rows).collect()
}

/// Returns, for each step, the later steps whose lookahead values can apply while it plays,
/// nearest first. In a wrapping sequence the steps before it count as later ones too.
///
/// A step can preset a parameter back to the nearest earlier step that lights the fixture or
/// presets the same parameter itself. So each step is visited once to find how far back it
/// reaches, instead of searching forward from every step.
fn lookahead_source_steps(profiles: &[&CueLookaheadProfile], wrap: bool) -> Vec<Vec<usize>> {
    let count = profiles.len();
    let mut last_preset: HashMap<ParameterRef, usize> = HashMap::new();
    let mut last_lit: HashMap<Uuid, usize> = HashMap::new();
    let mut reaches = vec![0; count];
    // A wrapping sequence is walked twice, so the second pass sees the steps before the wrap.
    for position in 0..if wrap { 2 * count } else { count } {
        let step = position % count;
        let furthest = position.min(count - 1);
        reaches[step] = profiles[step]
            .sources
            .iter()
            .map(|(parameter, fixture)| {
                last_preset
                    .get(parameter)
                    .max(last_lit.get(fixture))
                    .map_or(furthest, |blocker| (position - blocker).min(furthest))
            })
            .max()
            .unwrap_or(0);
        for (parameter, _) in &profiles[step].sources {
            last_preset.insert(*parameter, position);
        }
        for fixture in &profiles[step].lit_fixtures {
            last_lit.insert(*fixture, position);
        }
    }

    (0..count)
        .map(|step| {
            (1..count)
                .filter(|distance| wrap || step + distance < count)
                .map(|distance| (distance, (step + distance) % count))
                .filter(|(distance, source)| *distance <= reaches[*source])
                .map(|(_, source)| source)
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests;
