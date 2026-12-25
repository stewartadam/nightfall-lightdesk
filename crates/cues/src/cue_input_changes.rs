// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Finds the materialized cues that a change to stored show data makes out of date.
//!
//! Materializing a cue resolves its selections and values against the patch, groups, Blueprints
//! and color paths. [`CueInputChangeReader`] collects the [`ObjectChanged`] messages of all of
//! them, and [`CueInputChanges::affect`] checks them against the references a cue holds.

use std::collections::HashSet;

use bevy_ecs::prelude::*;
use bevy_ecs::system::SystemParam;
use nightfall::prelude::*;
use nightfall_engine::prelude::*;
use nightfall_fixtures::prelude::{Fixture, FixtureDataProviderExt};
use nightfall_selection::ChangedSelectionTargets;
use uuid::Uuid;

use crate::cue::Cue;
use crate::materialized_cue::MaterializedCue;

/// Reads the changes to every kind of object that materialized cues are built from.
#[derive(SystemParam)]
pub struct CueInputChangeReader<'w, 's> {
    cues: MessageReader<'w, 's, ObjectChanged<Cue>>,
    blueprints: MessageReader<'w, 's, ObjectChanged<Blueprint>>,
    color_paths: MessageReader<'w, 's, ObjectChanged<ColorPath>>,
    groups: MessageReader<'w, 's, ObjectChanged<Group>>,
    fixtures: MessageReader<'w, 's, ObjectChanged<Fixture>>,
    stored_color_paths: Option<Res<'w, DataProvider<ColorPath>>>,
    stored_groups: Res<'w, DataProvider<Group>>,
    patch: Res<'w, FixtureDataProviderExt>,
    /// Parameter index revision of the patch at the last read.
    patch_revision: Local<'s, Option<u64>>,
}

impl CueInputChangeReader<'_, '_> {
    /// Returns what changed since the last read, or none when nothing did.
    pub(crate) fn read(&mut self) -> Option<CueInputChanges> {
        let color_paths = uids(&mut self.color_paths);
        let color_path_ids = self
            .stored_color_paths
            .iter()
            .flat_map(|stored| color_paths.iter().filter_map(|uid| stored.get(*uid).ok()))
            .map(|path| ColorPathId(path.identifiers.id))
            .collect();

        // A renamed fixture is reported as changed too. Only a change of its parameters alters
        // what a cue that names it by UID materializes to.
        let revision = self.patch.parameter_index().revision();
        let patch_changed = self.patch_revision.replace(revision) != Some(revision);
        let fixtures = uids(&mut self.fixtures);
        let mut selections = ChangedSelectionTargets {
            fixture_ids: !fixtures.is_empty(),
            fixtures: if patch_changed {
                fixtures
            } else {
                HashSet::new()
            },
            groups: uids(&mut self.groups),
        };
        if !selections.is_empty() {
            let groups = self.stored_groups.iter().collect::<Vec<_>>();
            let groups = groups
                .iter()
                .map(|group| (*group.key(), &group.selection))
                .collect::<Vec<_>>();
            selections.include_dependent_groups(&groups);
        }

        let changes = CueInputChanges {
            cues: uids(&mut self.cues),
            blueprints: uids(&mut self.blueprints),
            color_paths,
            color_path_ids,
            selections,
        };
        (!changes.is_empty()).then_some(changes)
    }
}

/// Drains the UIDs of the changed objects of one type.
fn uids<T: Send + Sync + 'static>(changes: &mut MessageReader<ObjectChanged<T>>) -> HashSet<Uuid> {
    changes.read().map(|change| change.uid).collect()
}

/// Objects that changed since a [`CueInputChangeReader`] last read.
#[derive(Debug)]
pub(crate) struct CueInputChanges {
    /// Changed cue definitions.
    pub(crate) cues: HashSet<Uuid>,
    blueprints: HashSet<Uuid>,
    color_paths: HashSet<Uuid>,
    /// IDs the changed color paths have now, which cues refer to them by.
    color_path_ids: HashSet<ColorPathId>,
    selections: ChangedSelectionTargets,
}

impl CueInputChanges {
    /// Returns whether nothing changed.
    fn is_empty(&self) -> bool {
        self.cues.is_empty()
            && self.blueprints.is_empty()
            && self.color_paths.is_empty()
            && self.selections.is_empty()
    }

    /// Returns whether any group changed what it selects, or may have.
    pub(crate) fn include_groups(&self) -> bool {
        !self.selections.groups.is_empty()
    }

    /// Returns whether an object the cue refers to changed, so materializing it again can give
    /// other values. A change to the cue's own definition is in [`Self::cues`] instead.
    pub(crate) fn affect(&self, mcue: &MaterializedCue) -> bool {
        let cue = &mcue.cue;
        cue.instructions
            .iter()
            .chain(cue.parts.iter().flat_map(|part| &part.instructions))
            .any(|instruction| self.affect_instruction(instruction))
            || self.affect_used_color_paths(mcue)
    }

    /// Returns whether an object that one instruction names changed.
    fn affect_instruction(&self, instruction: &BoundAssertionSet) -> bool {
        let assertions = &instruction.assertions;
        self.blueprints
            .iter()
            .any(|uid| assertions.references_blueprint(*uid))
            || assertions
                .color_path_id
                .is_some_and(|id| self.color_path_ids.contains(&id))
            || self.selections.affect(&instruction.selection)
    }

    /// Returns whether a color path the cue was materialized with changed. That includes paths
    /// it took from fixture defaults, and paths that were deleted or have another ID now.
    fn affect_used_color_paths(&self, mcue: &MaterializedCue) -> bool {
        if self.color_paths.is_empty() {
            return false;
        }
        let part_paths = mcue.part_layers.iter().flat_map(|part| {
            let vectors = part.color_path_groups.iter().map(|group| &group.path);
            vectors.chain(
                part.color_path_scalar_groups
                    .iter()
                    .map(|group| &group.path),
            )
        });
        mcue.color_path_groups
            .iter()
            .map(|group| &group.path)
            .chain(
                mcue.color_path_scalar_groups
                    .iter()
                    .map(|group| &group.path),
            )
            .chain(part_paths)
            .any(|path| self.color_paths.contains(&path.identifiers.uid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a materialized cue with one instruction.
    fn cue(instruction: BoundAssertionSet) -> MaterializedCue {
        MaterializedCue {
            cue: Cue {
                instructions: vec![instruction],
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// Builds changes in which nothing changed.
    fn no_changes() -> CueInputChanges {
        CueInputChanges {
            cues: HashSet::new(),
            blueprints: HashSet::new(),
            color_paths: HashSet::new(),
            color_path_ids: HashSet::new(),
            selections: ChangedSelectionTargets::default(),
        }
    }

    /// A color path edit reaches only the cues that name that path.
    #[test]
    fn color_path_changes_affect_cues_that_name_the_path() {
        let changes = CueInputChanges {
            color_paths: HashSet::from([Uuid::from_u128(1)]),
            color_path_ids: HashSet::from([ColorPathId(4)]),
            ..no_changes()
        };
        let using = |id| {
            cue(BoundAssertionSet {
                assertions: AssertionSet {
                    color_path_id: Some(ColorPathId(id)),
                    ..Default::default()
                },
                ..Default::default()
            })
        };

        assert!(changes.affect(&using(4)));
        assert!(!changes.affect(&using(5)));
    }

    /// A group edit reaches only the cues that select that group.
    #[test]
    fn group_changes_affect_cues_that_select_the_group() {
        let changes = CueInputChanges {
            selections: ChangedSelectionTargets {
                groups: HashSet::from([Uuid::from_u128(1)]),
                ..Default::default()
            },
            ..no_changes()
        };
        let selecting = |uid| {
            cue(BoundAssertionSet {
                selection: SelectionExpr::Group(GroupRefExpr::ByUid {
                    uid: Uuid::from_u128(uid),
                })
                .into(),
                ..Default::default()
            })
        };

        assert!(changes.affect(&selecting(1)));
        assert!(!changes.affect(&selecting(2)));
    }
}
