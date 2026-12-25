// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Decides which stored selections a fixture or group change can resolve differently.

use std::collections::HashSet;

use nightfall::prelude::*;
use uuid::Uuid;

/// Fixtures and groups that changed, for finding the selections that use them.
///
/// References by UID match exactly. A reference by ID, range or label can gain or lose any
/// target, so it counts as affected by every change of its kind.
#[derive(Clone, Debug, Default)]
pub struct ChangedSelectionTargets {
    /// Fixtures whose elements or parameters changed.
    pub fixtures: HashSet<Uuid>,
    /// Whether any fixture may have gained, lost or changed its ID.
    pub fixture_ids: bool,
    /// Groups that changed, or whose own selection is affected by a change.
    pub groups: HashSet<Uuid>,
}

impl ChangedSelectionTargets {
    /// Returns whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.fixtures.is_empty() && !self.fixture_ids && self.groups.is_empty()
    }

    /// Adds every group whose selection is affected, directly or through other groups.
    ///
    /// `groups` lists the UID and selection of each stored group.
    pub fn include_dependent_groups(&mut self, groups: &[(Uuid, &SpatialSelection)]) {
        if self.is_empty() {
            return;
        }
        loop {
            let dependents = groups
                .iter()
                .filter(|(uid, selection)| !self.groups.contains(uid) && self.affect(selection))
                .map(|(uid, _)| *uid)
                .collect::<Vec<_>>();
            if dependents.is_empty() {
                return;
            }
            self.groups.extend(dependents);
        }
    }

    /// Returns whether the selection may resolve differently after the changes.
    pub fn affect(&self, selection: &SpatialSelection) -> bool {
        self.affect_expr(&selection.source)
            || selection.union.iter().any(|branch| self.affect(branch))
    }

    /// Returns whether an expression, or one nested in it, names a changed target.
    fn affect_expr(&self, expr: &SelectionExpr) -> bool {
        match expr {
            SelectionExpr::Resolved(fixtures) => {
                !self.fixtures.is_empty()
                    && fixtures
                        .iter()
                        .any(|fixture| self.fixtures.contains(&fixture.fixture_uid))
            }
            SelectionExpr::Fixture(_)
            | SelectionExpr::FixtureRange { .. }
            | SelectionExpr::FixtureMap { .. } => self.fixture_ids,
            SelectionExpr::Group(group) => self.affect_group(group),
            SelectionExpr::Add { lhs, rhs } | SelectionExpr::Sub { lhs, rhs } => {
                self.affect_expr(lhs) || self.affect_expr(rhs)
            }
            SelectionExpr::Span(inner) => self.affect_expr(inner),
            SelectionExpr::Spatial(selection) => self.affect(selection),
        }
    }

    /// Returns whether a group reference names a changed group.
    fn affect_group(&self, group: &GroupRefExpr) -> bool {
        match group {
            GroupRefExpr::ByUid { uid } => self.groups.contains(uid),
            GroupRefExpr::ById(_) | GroupRefExpr::ByLabel(_) | GroupRefExpr::RangeById { .. } => {
                !self.groups.is_empty()
            }
            // These markers never bind to a group.
            GroupRefExpr::MissingById(_)
            | GroupRefExpr::MissingByLabel(_)
            | GroupRefExpr::MissingRangeById { .. } => false,
            GroupRefExpr::Add { lhs, rhs } | GroupRefExpr::Sub { lhs, rhs } => {
                self.affect_group(lhs) || self.affect_group(rhs)
            }
            GroupRefExpr::Span(inner) => self.affect_group(inner),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a selection of one group by UID.
    fn group(uid: u128) -> SpatialSelection {
        SelectionExpr::Group(GroupRefExpr::ByUid {
            uid: Uuid::from_u128(uid),
        })
        .into()
    }

    /// Builds a selection of one resolved fixture.
    fn fixture(uid: u128) -> SpatialSelection {
        SelectionExpr::Resolved(vec![FixtureRef {
            fixture_uid: Uuid::from_u128(uid),
            index: None,
        }])
        .into()
    }

    /// A fixture change reaches selections of that fixture and of groups that hold it, however
    /// deeply the groups nest, and leaves other selections alone.
    #[test]
    fn fixture_changes_reach_selections_through_nested_groups() {
        let mut changed = ChangedSelectionTargets {
            fixtures: HashSet::from([Uuid::from_u128(1)]),
            ..Default::default()
        };
        let (holds, nests, other) = (fixture(1), group(10), fixture(2));
        changed.include_dependent_groups(&[
            (Uuid::from_u128(11), &nests),
            (Uuid::from_u128(10), &holds),
            (Uuid::from_u128(12), &other),
        ]);

        assert!(changed.affect(&fixture(1)));
        assert!(changed.affect(&group(10)));
        assert!(changed.affect(&group(11)));
        assert!(!changed.affect(&group(12)));
        assert!(!changed.affect(&fixture(2)));
    }

    /// References by ID count as affected by any change of their kind, since any target may have
    /// taken or left the ID.
    #[test]
    fn id_references_follow_every_change_of_their_kind() {
        let by_group_id: SpatialSelection = SelectionExpr::Group(GroupRefExpr::ById(3)).into();
        let by_fixture_id: SpatialSelection = SelectionExpr::Fixture(UnresolvedFixtureRef {
            fixture_id: 3,
            element_index: None,
        })
        .into();
        let groups = ChangedSelectionTargets {
            groups: HashSet::from([Uuid::from_u128(9)]),
            ..Default::default()
        };
        let fixtures = ChangedSelectionTargets {
            fixture_ids: true,
            ..Default::default()
        };

        assert!(groups.affect(&by_group_id));
        assert!(!groups.affect(&by_fixture_id));
        assert!(fixtures.affect(&by_fixture_id));
        assert!(!fixtures.affect(&by_group_id));
    }
}
