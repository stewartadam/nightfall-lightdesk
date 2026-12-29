// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Outgoing references held by authored objects, and the audit that checks them.
//!
//! Each object type reports what it references through [`ReferenceSource`]. [`audit_owner`]
//! checks every reference one object reports against a [`ReferenceLookup`] of live fixtures,
//! groups, Blueprints and output targets, producing one entry per reference and one issue per
//! missing target. A [`ReferenceBook`] keeps the audit of every object, so a change re-audits
//! only the objects it affects.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::RangeInclusive;

use nightfall::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::validation::{missing_element_runs, missing_id_runs};

mod book;
#[cfg(test)]
mod tests;

pub use book::{OwnerKey, ReferenceBook};

/// Object families whose references the audit checks.
#[typeshare::typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceDomain {
    /// Stored groups.
    Group,
    /// Cues.
    Cue,
    /// Sequences, through their setup and release cues.
    Sequence,
    /// Procedural FX.
    Fx,
    /// Step FX.
    StepFx,
    /// Stored FX modules.
    FxModule,
    /// Flows, through selection port defaults.
    Flow,
    /// Masters scoped to a fixture selection.
    Master,
    /// Output DMX routes.
    DmxRoute,
}

impl ReferenceDomain {
    /// Returns the lowercase noun used in dependent descriptions, such as `cue 1 (Look)`.
    fn noun(self) -> &'static str {
        match self {
            ReferenceDomain::Group => "group",
            ReferenceDomain::Cue => "cue",
            ReferenceDomain::Sequence => "sequence",
            ReferenceDomain::Fx => "FX",
            ReferenceDomain::StepFx => "step FX",
            ReferenceDomain::FxModule => "FX module",
            ReferenceDomain::Flow => "flow",
            ReferenceDomain::Master => "master",
            ReferenceDomain::DmxRoute => "output route",
        }
    }
}

/// Identity of the object that holds a reference.
#[typeshare::typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceOwner {
    /// Object family of the owner.
    pub domain: ReferenceDomain,
    /// Stable identity of the owner: its UUID, or `output-route-<index>` for DMX routes.
    pub uid: String,
    /// User-facing numeric ID of the owner.
    pub id: u32,
    /// User-facing label of the owner.
    pub label: String,
}

impl ReferenceOwner {
    /// Describes a showfile object in `domain` by its identifiers.
    pub fn object(domain: ReferenceDomain, identifiers: &Identifiers) -> Self {
        Self {
            domain,
            uid: identifiers.uid.simple().to_string(),
            id: identifiers.id,
            label: identifiers.label.clone(),
        }
    }

    /// Describes the output DMX route at `index` in the output route list.
    pub fn output_route(index: usize) -> Self {
        let display_index = index as u32 + 1;
        Self {
            domain: ReferenceDomain::DmxRoute,
            uid: format!("output-route-{index}"),
            id: display_index,
            label: format!("Output route {display_index}"),
        }
    }

    /// Returns the short description used in dependency lists and delete-guard errors.
    pub fn description(&self) -> String {
        if self.label.is_empty() || self.domain == ReferenceDomain::DmxRoute {
            format!("{} {}", self.domain.noun(), self.id)
        } else {
            format!("{} {} ({})", self.domain.noun(), self.id, self.label)
        }
    }
}

/// One reference an object holds, as reported by [`ReferenceSource::visit_references`].
#[derive(Clone, Copy, Debug)]
pub enum HeldReference<'a> {
    /// A stored selection; every fixture and group it names is checked.
    Selection(&'a SpatialSelection),
    /// A stable group reference held outside a selection.
    Group(Uuid),
    /// A live Blueprint application.
    Blueprint(Uuid),
    /// An output transport target identifier.
    OutputTarget(&'a str),
}

/// Reports the references an authored object holds.
///
/// Implemented next to each object type, so a new reference-bearing field is reported where it
/// is declared and the audit, prune and group-ref stabilizing pick it up without changes.
pub trait ReferenceSource {
    /// Calls `visit` with the path and value of every reference this object holds.
    ///
    /// Selection paths name the selection itself (for example `instructions[0].selection`); the
    /// audit appends the path inside it.
    fn visit_references(&self, visit: &mut dyn FnMut(&str, HeldReference<'_>));

    /// Calls `visit` with every stored selection, for edits such as pruning or stabilizing.
    fn visit_selections_mut(&mut self, visit: &mut dyn FnMut(&mut SpatialSelection));
}

/// Checked target of one reference, as shown in the References panel.
#[typeshare::typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum ReferenceTarget {
    /// A fixture or fixture element by user-facing ID.
    Fixture {
        /// Fixture ID.
        fixture_id: u32,
        /// 1-based element index, or none for the whole fixture.
        element_index: Option<u32>,
    },
    /// A run of fixture IDs inside a fixture range, none of which is patched.
    FixtureRange {
        /// Lowest fixture ID of the run.
        start: u32,
        /// Highest fixture ID of the run.
        end: u32,
    },
    /// A run of element indexes that a patched fixture does not have.
    FixtureElements {
        /// Fixture ID.
        fixture_id: u32,
        /// Lowest 1-based element index of the run.
        start: u32,
        /// Highest 1-based element index of the run.
        end: u32,
    },
    /// A fixture UID that matches no patched fixture.
    FixtureUid {
        /// Fixture UID.
        #[serde(with = "nightfall::serde_uuid_simple")]
        #[typeshare(serialized_as = "String")]
        fixture_uid: Uuid,
    },
    /// A group by user-facing ID.
    Group {
        /// Group ID.
        group_id: u32,
    },
    /// A run of group IDs inside a group range, none of which is stored.
    GroupRange {
        /// Lowest group ID of the run.
        start: u32,
        /// Highest group ID of the run.
        end: u32,
    },
    /// A group UID that matches no stored group.
    GroupUid {
        /// Group UID.
        #[serde(with = "nightfall::serde_uuid_simple")]
        #[typeshare(serialized_as = "String")]
        group_uid: Uuid,
    },
    /// A group by label.
    GroupLabel {
        /// Group label.
        label: String,
    },
    /// A Blueprint by UID.
    Blueprint {
        /// Blueprint UID.
        #[serde(with = "nightfall::serde_uuid_simple")]
        #[typeshare(serialized_as = "String")]
        blueprint_uid: Uuid,
    },
    /// An output transport target by identifier.
    OutputTarget {
        /// Output transport target identifier.
        target: String,
    },
}

/// Whether a reference's target exists.
#[typeshare::typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceStatus {
    /// The target exists.
    Ok,
    /// The target does not exist.
    Missing,
}

/// Why a reference was reported as a health issue.
#[typeshare::typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReferenceIssueReason {
    /// A resolved fixture UID matches no patched fixture.
    MissingFixtureUid,
    /// A fixture ID matches no patched fixture.
    MissingFixtureId,
    /// A fixture exists but has no element at the referenced index.
    MissingFixtureElement,
    /// A group UID matches no stored group.
    MissingGroupUid,
    /// A group ID matches no stored group.
    MissingGroupId,
    /// A group label matches no stored group.
    MissingGroupLabel,
    /// A Blueprint UID matches no stored Blueprint.
    MissingBlueprintUid,
    /// An output transport target identifier matches no configured output.
    MissingOutputTarget,
}

/// One reference held by an object, with whether its target exists.
#[typeshare::typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceEntry {
    /// Object holding the reference.
    pub source: ReferenceOwner,
    /// Location of the reference inside the owner, such as `selection.source.Resolved[0]`.
    pub path: String,
    /// Target the reference names.
    pub target: ReferenceTarget,
    /// Whether the target exists.
    pub status: ReferenceStatus,
}

/// One reference whose target is missing.
#[typeshare::typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceIssue {
    /// Object holding the reference.
    pub source: ReferenceOwner,
    /// Location of the reference inside the owner.
    pub path: String,
    /// Missing target.
    pub target: ReferenceTarget,
    /// Why the reference is an issue.
    pub reason: ReferenceIssueReason,
    /// Whether pruning missing fixture references removes this reference.
    pub prunable: bool,
}

/// Counts across one reference audit.
#[typeshare::typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceSummary {
    /// Objects audited.
    pub object_count: u32,
    /// References found.
    pub reference_count: u32,
    /// References whose target is missing.
    pub issue_count: u32,
    /// Issues that pruning missing fixture references repairs.
    pub prunable_issue_count: u32,
    /// Objects with at least one issue.
    pub affected_object_count: u32,
}

/// Result of auditing the references of one object.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnerReferences {
    /// Object holding the references.
    pub owner: ReferenceOwner,
    /// Every reference the object holds, in traversal order.
    pub references: Vec<ReferenceEntry>,
    /// Every missing reference the object holds, in traversal order.
    pub issues: Vec<ReferenceIssue>,
    /// UIDs of the live groups the object references, other than itself.
    pub group_dependencies: BTreeSet<Uuid>,
    /// UIDs of the live Blueprints the object references.
    pub blueprint_dependencies: BTreeSet<Uuid>,
    /// Lookup entries the audit read; a change to any of them can change this result.
    pub lookups: HashSet<LookupKey>,
}

/// One entry of a [`ReferenceLookup`] that an audit can read.
///
/// The audit of an object records every entry it reads, and the lookup setters return the
/// entries they changed, so callers re-audit exactly the objects a target change affects.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LookupKey {
    /// Fixture by UID.
    FixtureUid(Uuid),
    /// Fixture by user-facing ID.
    FixtureId(u32),
    /// The set of fixture IDs in use, which range references read to find their gaps.
    FixtureIds,
    /// The set of group IDs in use, which range references read to find their gaps.
    GroupIds,
    /// Group by UID.
    GroupUid(Uuid),
    /// Group by user-facing ID.
    GroupId(u32),
    /// Group by label.
    GroupLabel(String),
    /// Blueprint by UID.
    Blueprint(Uuid),
    /// Output transport target by identifier.
    OutputTarget(String),
}

/// Fixture identity and size as the audit sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LookupFixture {
    id: u32,
    element_count: u32,
}

/// Group identity as the audit sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LookupGroup {
    id: u32,
    label: String,
}

/// Live targets references are checked against.
///
/// Built once and then kept current with the `set_*` methods, which report the entries each
/// change affected.
#[derive(Clone, Debug, Default)]
pub struct ReferenceLookup {
    fixtures_by_uid: HashMap<Uuid, LookupFixture>,
    fixtures_by_id: BTreeMap<u32, (Uuid, u32)>,
    groups_by_uid: HashMap<Uuid, LookupGroup>,
    group_uids_by_id: BTreeMap<u32, Uuid>,
    /// Groups sharing each label, by ID then UID; the lowest group ID wins.
    group_uids_by_label: HashMap<String, BTreeSet<(u32, Uuid)>>,
    blueprints: HashSet<Uuid>,
    output_targets: HashSet<String>,
}

impl ReferenceLookup {
    /// Registers a patched fixture.
    pub fn add_fixture(&mut self, uid: Uuid, id: u32, element_count: u32) {
        self.set_fixture(uid, Some((id, element_count)));
    }

    /// Registers a stored group.
    pub fn add_group(&mut self, uid: Uuid, id: u32, label: &str) {
        self.set_group(uid, Some((id, label)));
    }

    /// Registers a stored Blueprint.
    pub fn add_blueprint(&mut self, uid: Uuid) {
        self.set_blueprint(uid, true);
    }

    /// Registers an output transport target identifier that resolves to a configured output.
    pub fn add_output_target(&mut self, target: impl Into<String>) {
        self.output_targets.insert(target.into());
    }

    /// Sets the ID and element count of fixture `uid`, or removes it when `fixture` is none.
    ///
    /// Returns the entries whose answer changed; an empty list means audits are unaffected.
    pub fn set_fixture(&mut self, uid: Uuid, fixture: Option<(u32, u32)>) -> Vec<LookupKey> {
        let fixture = fixture.map(|(id, element_count)| LookupFixture { id, element_count });
        let previous = self.fixtures_by_uid.get(&uid).copied();
        if previous == fixture {
            return Vec::new();
        }
        let mut changed = vec![LookupKey::FixtureUid(uid)];
        if let Some(previous) = previous {
            self.fixtures_by_uid.remove(&uid);
            if self
                .fixtures_by_id
                .get(&previous.id)
                .is_some_and(|(owner, _)| *owner == uid)
            {
                self.fixtures_by_id.remove(&previous.id);
            }
            changed.push(LookupKey::FixtureId(previous.id));
        }
        if let Some(fixture) = fixture {
            self.fixtures_by_uid.insert(uid, fixture);
            self.fixtures_by_id
                .insert(fixture.id, (uid, fixture.element_count));
            if previous.is_none_or(|previous| previous.id != fixture.id) {
                changed.push(LookupKey::FixtureId(fixture.id));
            }
        }
        if previous.map(|previous| previous.id) != fixture.map(|fixture| fixture.id) {
            changed.push(LookupKey::FixtureIds);
        }
        changed
    }

    /// Sets the ID and label of group `uid`, or removes it when `group` is none.
    ///
    /// Returns the entries whose answer changed; an empty list means audits are unaffected.
    pub fn set_group(&mut self, uid: Uuid, group: Option<(u32, &str)>) -> Vec<LookupKey> {
        let previous = self.groups_by_uid.get(&uid);
        if previous.map(|group| (group.id, group.label.as_str())) == group {
            return Vec::new();
        }
        let previous_id = previous.map(|group| group.id);
        let mut changed = vec![LookupKey::GroupUid(uid)];
        if let Some(previous) = self.groups_by_uid.remove(&uid) {
            if self.group_uids_by_id.get(&previous.id) == Some(&uid) {
                self.group_uids_by_id.remove(&previous.id);
            }
            if let Some(uids) = self.group_uids_by_label.get_mut(&previous.label) {
                uids.remove(&(previous.id, uid));
                if uids.is_empty() {
                    self.group_uids_by_label.remove(&previous.label);
                }
            }
            changed.push(LookupKey::GroupId(previous.id));
            changed.push(LookupKey::GroupLabel(previous.label));
        }
        if let Some((id, label)) = group {
            self.groups_by_uid.insert(
                uid,
                LookupGroup {
                    id,
                    label: label.to_owned(),
                },
            );
            self.group_uids_by_id.insert(id, uid);
            self.group_uids_by_label
                .entry(label.to_owned())
                .or_default()
                .insert((id, uid));
            changed.push(LookupKey::GroupId(id));
            changed.push(LookupKey::GroupLabel(label.to_owned()));
        }
        if previous_id != group.map(|(id, _)| id) {
            changed.push(LookupKey::GroupIds);
        }
        changed
    }

    /// Sets whether Blueprint `uid` exists.
    ///
    /// Returns the entries whose answer changed; an empty list means audits are unaffected.
    pub fn set_blueprint(&mut self, uid: Uuid, exists: bool) -> Vec<LookupKey> {
        let changed = if exists {
            self.blueprints.insert(uid)
        } else {
            self.blueprints.remove(&uid)
        };
        if changed {
            vec![LookupKey::Blueprint(uid)]
        } else {
            Vec::new()
        }
    }

    /// Replaces the output transport target identifiers that resolve to a configured output.
    ///
    /// Returns the entries whose answer changed; an empty list means audits are unaffected.
    pub fn set_output_targets(&mut self, targets: HashSet<String>) -> Vec<LookupKey> {
        let changed = self
            .output_targets
            .symmetric_difference(&targets)
            .map(|target| LookupKey::OutputTarget(target.clone()))
            .collect();
        self.output_targets = targets;
        changed
    }

    /// Returns whether a resolved fixture reference names a live fixture and element.
    pub fn fixture_ref_exists(&self, fixture_ref: &FixtureRef) -> bool {
        self.fixtures_by_uid
            .get(&fixture_ref.fixture_uid)
            .is_some_and(|fixture| {
                fixture_ref
                    .index
                    .is_none_or(|index| element_exists(index, fixture.element_count))
            })
    }
}

/// Returns whether 1-based `index` names an element of a fixture with `element_count` elements.
fn element_exists(index: u32, element_count: u32) -> bool {
    index >= 1 && index <= element_count
}

/// Checks every reference `source` holds against `lookup`, attributing them to `owner`.
pub fn audit_owner(
    lookup: &ReferenceLookup,
    owner: ReferenceOwner,
    source: &dyn ReferenceSource,
) -> OwnerReferences {
    let mut audit = OwnerAudit {
        lookup,
        report: OwnerReferences {
            owner,
            references: Vec::new(),
            issues: Vec::new(),
            group_dependencies: BTreeSet::new(),
            blueprint_dependencies: BTreeSet::new(),
            lookups: HashSet::new(),
        },
    };
    source.visit_references(&mut |path, reference| audit.reference(path, reference));
    audit.report
}

/// Audit state for the references of one owner.
struct OwnerAudit<'r> {
    lookup: &'r ReferenceLookup,
    report: OwnerReferences,
}

impl OwnerAudit<'_> {
    /// Returns the ID and element count of the fixture with `uid`, recording the read.
    fn fixture_by_uid(&mut self, uid: Uuid) -> Option<LookupFixture> {
        self.report.lookups.insert(LookupKey::FixtureUid(uid));
        self.lookup.fixtures_by_uid.get(&uid).copied()
    }

    /// Returns the element count of the fixture with user-facing `fixture_id`, recording the read.
    fn fixture_elements(&mut self, fixture_id: u32) -> Option<u32> {
        self.report.lookups.insert(LookupKey::FixtureId(fixture_id));
        self.lookup
            .fixtures_by_id
            .get(&fixture_id)
            .map(|(_, element_count)| *element_count)
    }

    /// Returns the user-facing ID of the group with `uid`, recording the read.
    fn group_id_by_uid(&mut self, uid: Uuid) -> Option<u32> {
        self.report.lookups.insert(LookupKey::GroupUid(uid));
        self.lookup.groups_by_uid.get(&uid).map(|group| group.id)
    }

    /// Returns the UID of the group with user-facing `group_id`, recording the read.
    fn group_uid_by_id(&mut self, group_id: u32) -> Option<Uuid> {
        self.report.lookups.insert(LookupKey::GroupId(group_id));
        self.lookup.group_uids_by_id.get(&group_id).copied()
    }

    /// Returns the UID of the lowest-ID group labelled `label`, recording the read.
    fn group_uid_by_label(&mut self, label: &str) -> Option<Uuid> {
        self.report
            .lookups
            .insert(LookupKey::GroupLabel(label.to_owned()));
        self.lookup
            .group_uids_by_label
            .get(label)
            .and_then(|uids| uids.first())
            .map(|(_, uid)| *uid)
    }

    /// Checks one reported reference.
    fn reference(&mut self, path: &str, reference: HeldReference<'_>) {
        match reference {
            HeldReference::Selection(selection) => self.selection(selection, path),
            HeldReference::Group(uid) => self.group(&GroupRefExpr::ByUid { uid }, path),
            HeldReference::Blueprint(blueprint_uid) => {
                self.report
                    .lookups
                    .insert(LookupKey::Blueprint(blueprint_uid));
                let exists = self.lookup.blueprints.contains(&blueprint_uid);
                let target = ReferenceTarget::Blueprint { blueprint_uid };
                self.record(
                    path,
                    target,
                    exists,
                    ReferenceIssueReason::MissingBlueprintUid,
                );
                if exists {
                    self.report.blueprint_dependencies.insert(blueprint_uid);
                }
            }
            HeldReference::OutputTarget(target) => {
                self.report
                    .lookups
                    .insert(LookupKey::OutputTarget(target.to_owned()));
                let exists = self.lookup.output_targets.contains(target);
                let target = ReferenceTarget::OutputTarget {
                    target: target.to_owned(),
                };
                self.record(
                    path,
                    target,
                    exists,
                    ReferenceIssueReason::MissingOutputTarget,
                );
            }
        }
    }

    /// Records one reference, and an issue that pruning cannot repair when its target is missing.
    fn record(
        &mut self,
        path: &str,
        target: ReferenceTarget,
        exists: bool,
        reason: ReferenceIssueReason,
    ) {
        self.entry(path, target.clone(), exists);
        if !exists {
            self.issue(path, target, reason, false);
        }
    }

    /// Records one reference row.
    fn entry(&mut self, path: &str, target: ReferenceTarget, exists: bool) {
        self.report.references.push(ReferenceEntry {
            source: self.report.owner.clone(),
            path: path.to_owned(),
            target,
            status: if exists {
                ReferenceStatus::Ok
            } else {
                ReferenceStatus::Missing
            },
        });
    }

    /// Records one health issue row.
    fn issue(
        &mut self,
        path: &str,
        target: ReferenceTarget,
        reason: ReferenceIssueReason,
        prunable: bool,
    ) {
        self.report.issues.push(ReferenceIssue {
            source: self.report.owner.clone(),
            path: path.to_owned(),
            target,
            reason,
            prunable,
        });
    }

    /// Audits a spatial selection and every union branch it composes; `path` names the selection.
    fn selection(&mut self, selection: &SpatialSelection, path: &str) {
        self.expr(&selection.source, &format!("{path}.source"));
        for (index, branch) in selection.union.iter().enumerate() {
            self.selection(branch, &format!("{path}.union[{index}]"));
        }
    }

    /// Audits one selection expression and every expression nested in it.
    fn expr(&mut self, expr: &SelectionExpr, path: &str) {
        match expr {
            SelectionExpr::Resolved(fixture_refs) => {
                for (index, fixture_ref) in fixture_refs.iter().enumerate() {
                    self.resolved_fixture(fixture_ref, &format!("{path}.Resolved[{index}]"));
                }
            }
            SelectionExpr::Fixture(fixture_ref) => {
                self.fixture_target(fixture_ref.fixture_id, fixture_ref.element_index, path);
            }
            SelectionExpr::FixtureRange { start, end } => self.fixture_range(start, end, path),
            SelectionExpr::FixtureMap { fixtures, elements } => {
                self.fixture_map(fixtures, elements, path);
            }
            SelectionExpr::Group(group_ref) => self.group(group_ref, path),
            SelectionExpr::Add { lhs, rhs } => {
                self.expr(lhs, &format!("{path}.Add.lhs"));
                self.expr(rhs, &format!("{path}.Add.rhs"));
            }
            SelectionExpr::Sub { lhs, rhs } => {
                self.expr(lhs, &format!("{path}.Sub.lhs"));
                self.expr(rhs, &format!("{path}.Sub.rhs"));
            }
            SelectionExpr::Span(inner) => self.expr(inner, &format!("{path}.Span")),
            SelectionExpr::Spatial(selection) => {
                self.selection(selection, &format!("{path}.Spatial"));
            }
        }
    }

    /// Audits one resolved fixture reference, which pruning removes when its target is missing.
    fn resolved_fixture(&mut self, fixture_ref: &FixtureRef, path: &str) {
        let Some(fixture) = self.fixture_by_uid(fixture_ref.fixture_uid) else {
            let target = ReferenceTarget::FixtureUid {
                fixture_uid: fixture_ref.fixture_uid,
            };
            self.entry(path, target.clone(), false);
            self.issue(path, target, ReferenceIssueReason::MissingFixtureUid, true);
            return;
        };
        let target = ReferenceTarget::Fixture {
            fixture_id: fixture.id,
            element_index: fixture_ref.index,
        };
        let element_missing = fixture_ref
            .index
            .is_some_and(|index| !element_exists(index, fixture.element_count));
        self.entry(path, target.clone(), !element_missing);
        if element_missing {
            self.issue(
                path,
                target,
                ReferenceIssueReason::MissingFixtureElement,
                true,
            );
        }
    }

    /// Audits one fixture or fixture element named by user-facing ID.
    fn fixture_target(&mut self, fixture_id: u32, element_index: Option<u32>, path: &str) {
        let target = ReferenceTarget::Fixture {
            fixture_id,
            element_index,
        };
        let Some(element_count) = self.fixture_elements(fixture_id) else {
            self.entry(path, target, false);
            let fixture = ReferenceTarget::Fixture {
                fixture_id,
                element_index: None,
            };
            self.issue(path, fixture, ReferenceIssueReason::MissingFixtureId, false);
            return;
        };
        let element_missing =
            element_index.is_some_and(|index| !element_exists(index, element_count));
        self.entry(path, target.clone(), !element_missing);
        if element_missing {
            self.issue(
                path,
                target,
                ReferenceIssueReason::MissingFixtureElement,
                false,
            );
        }
    }

    /// Audits a fixture range: each patched fixture in it, and each run of IDs no fixture uses.
    ///
    /// Element endpoints follow the same rules as selection resolution. Only patched fixtures
    /// and the gaps between them are visited, so a range far wider than the rig stays cheap.
    fn fixture_range(
        &mut self,
        start: &UnresolvedFixtureRef,
        end: &UnresolvedFixtureRef,
        path: &str,
    ) {
        let reverse = start > end;
        let (lower, upper) = if reverse { (end, start) } else { (start, end) };
        let whole_fixtures = lower.element_index.is_none() && upper.element_index.is_none();
        for item in self.fixture_range_items(lower.fixture_id..=upper.fixture_id, reverse) {
            let fixture_id = match item {
                RangeItem::Present(fixture_id) => fixture_id,
                RangeItem::Missing(run) => {
                    self.missing_fixtures(run, path);
                    continue;
                }
            };
            if whole_fixtures {
                self.fixture_target(fixture_id, None, path);
                continue;
            }
            let element_count = self.fixture_elements(fixture_id).unwrap_or_default();
            let element_start = if fixture_id == lower.fixture_id {
                lower.element_index.unwrap_or(1)
            } else {
                1
            };
            let element_end = if fixture_id == upper.fixture_id {
                upper.element_index.unwrap_or(element_count)
            } else {
                element_count
            };
            if element_start <= element_end {
                self.fixture_element_range(
                    fixture_id,
                    element_count,
                    element_start..=element_end,
                    reverse,
                    path,
                );
                continue;
            }
            if fixture_id == lower.fixture_id && lower.element_index.is_some() {
                self.fixture_target(fixture_id, lower.element_index, path);
            }
            if fixture_id == upper.fixture_id
                && upper.element_index.is_some()
                && upper.element_index != lower.element_index
            {
                self.fixture_target(fixture_id, upper.element_index, path);
            }
        }
    }

    /// Audits a fixture map: the selected elements of each patched fixture in the fixture range,
    /// and each run of fixture IDs no fixture uses.
    fn fixture_map(
        &mut self,
        fixtures: &FixtureRangeExpr,
        elements: &ElementSelectorExpr,
        path: &str,
    ) {
        let (element_start, element_end, reverse_elements) = match elements {
            ElementSelectorExpr::Single(index) => (*index, *index, false),
            ElementSelectorExpr::Range { start, end } if start <= end => (*start, *end, false),
            ElementSelectorExpr::Range { start, end } => (*end, *start, true),
        };
        let reverse = fixtures.start > fixtures.end;
        let range = fixtures.start.min(fixtures.end)..=fixtures.start.max(fixtures.end);
        for item in self.fixture_range_items(range, reverse) {
            match item {
                RangeItem::Present(fixture_id) => {
                    let element_count = self.fixture_elements(fixture_id).unwrap_or_default();
                    self.fixture_element_range(
                        fixture_id,
                        element_count,
                        element_start..=element_end,
                        reverse_elements,
                        path,
                    );
                }
                RangeItem::Missing(run) => self.missing_fixtures(run, path),
            }
        }
    }

    /// Returns the patched fixtures inside `range` and the runs of IDs between them, in
    /// traversal order, recording which fixture IDs the audit read (see [`range_lookups`]).
    fn fixture_range_items(&mut self, range: RangeInclusive<u32>, reverse: bool) -> Vec<RangeItem> {
        self.report.lookups.extend(range_lookups(
            range.clone(),
            LookupKey::FixtureId,
            LookupKey::FixtureIds,
        ));
        let present = self
            .lookup
            .fixtures_by_id
            .range(range.clone())
            .map(|(fixture_id, _)| *fixture_id)
            .collect::<Vec<_>>();
        range_items(range, present, reverse)
    }

    /// Audits `elements` of one patched fixture: a row for each element it has, and one row
    /// for each run of indexes it lacks.
    fn fixture_element_range(
        &mut self,
        fixture_id: u32,
        element_count: u32,
        elements: RangeInclusive<u32>,
        reverse: bool,
        path: &str,
    ) {
        let mut missing = missing_element_runs(elements.clone(), element_count)
            .into_iter()
            .peekable();
        let below = missing.next_if(|run| *run.start() == 0);
        let above = missing.next();
        let valid = (*elements.start()).max(1)..=(*elements.end()).min(element_count);
        let mut items = below
            .into_iter()
            .map(RangeItem::Missing)
            .chain(valid.map(RangeItem::Present))
            .chain(above.map(RangeItem::Missing))
            .collect::<Vec<_>>();
        if reverse {
            items.reverse();
        }
        for item in items {
            match item {
                RangeItem::Present(element_index) => {
                    self.fixture_target(fixture_id, Some(element_index), path);
                }
                RangeItem::Missing(run) if run.start() == run.end() => {
                    self.fixture_target(fixture_id, Some(*run.start()), path);
                }
                RangeItem::Missing(run) => {
                    let target = ReferenceTarget::FixtureElements {
                        fixture_id,
                        start: *run.start(),
                        end: *run.end(),
                    };
                    self.record(
                        path,
                        target,
                        false,
                        ReferenceIssueReason::MissingFixtureElement,
                    );
                }
            }
        }
    }

    /// Audits a run of fixture IDs that no patched fixture uses, as one row.
    fn missing_fixtures(&mut self, run: RangeInclusive<u32>, path: &str) {
        if run.start() == run.end() {
            self.fixture_target(*run.start(), None, path);
            return;
        }
        let target = ReferenceTarget::FixtureRange {
            start: *run.start(),
            end: *run.end(),
        };
        self.record(path, target, false, ReferenceIssueReason::MissingFixtureId);
    }

    /// Audits a group range: each stored group in it, and each run of IDs no group uses.
    fn group_range(&mut self, start: u32, end: u32, path: &str) {
        let range = start.min(end)..=start.max(end);
        self.report.lookups.extend(range_lookups(
            range.clone(),
            LookupKey::GroupId,
            LookupKey::GroupIds,
        ));
        let present = self
            .lookup
            .group_uids_by_id
            .range(range.clone())
            .map(|(group_id, _)| *group_id)
            .collect::<Vec<_>>();
        for item in range_items(range, present, start > end) {
            match item {
                RangeItem::Present(group_id) => self.group_by_id(group_id, path),
                RangeItem::Missing(run) => self.missing_groups(run, path),
            }
        }
    }

    /// Audits a run of group IDs that no stored group uses, as one row.
    fn missing_groups(&mut self, run: RangeInclusive<u32>, path: &str) {
        let target = if run.start() == run.end() {
            ReferenceTarget::Group {
                group_id: *run.start(),
            }
        } else {
            ReferenceTarget::GroupRange {
                start: *run.start(),
                end: *run.end(),
            }
        };
        self.record(path, target, false, ReferenceIssueReason::MissingGroupId);
    }

    /// Audits one group reference expression and every expression nested in it.
    fn group(&mut self, group_ref: &GroupRefExpr, path: &str) {
        match group_ref {
            GroupRefExpr::ByUid { uid } => match self.group_id_by_uid(*uid) {
                Some(group_id) => self.live_group(*uid, group_id, path),
                None => {
                    let target = ReferenceTarget::GroupUid { group_uid: *uid };
                    self.record(path, target, false, ReferenceIssueReason::MissingGroupUid);
                }
            },
            GroupRefExpr::ById(group_id) => self.group_by_id(*group_id, path),
            GroupRefExpr::RangeById { start, end } => self.group_range(*start, *end, path),
            GroupRefExpr::MissingRangeById { start, end } => {
                self.missing_groups(*start..=*end, path);
            }
            GroupRefExpr::ByLabel(label) => match self.group_uid_by_label(label) {
                Some(uid) => {
                    let target = ReferenceTarget::GroupLabel {
                        label: label.clone(),
                    };
                    self.entry(path, target, true);
                    self.add_group_dependent(uid);
                }
                None => {
                    let target = ReferenceTarget::GroupLabel {
                        label: label.clone(),
                    };
                    self.record(path, target, false, ReferenceIssueReason::MissingGroupLabel);
                }
            },
            GroupRefExpr::MissingById(group_id) => {
                let target = ReferenceTarget::Group {
                    group_id: *group_id,
                };
                self.record(path, target, false, ReferenceIssueReason::MissingGroupId);
            }
            GroupRefExpr::MissingByLabel(label) => {
                let target = ReferenceTarget::GroupLabel {
                    label: label.clone(),
                };
                self.record(path, target, false, ReferenceIssueReason::MissingGroupLabel);
            }
            GroupRefExpr::Add { lhs, rhs } | GroupRefExpr::Sub { lhs, rhs } => {
                self.group(lhs, path);
                self.group(rhs, path);
            }
            GroupRefExpr::Span(inner) => self.group(inner, path),
        }
    }

    /// Audits one group named by user-facing ID.
    fn group_by_id(&mut self, group_id: u32, path: &str) {
        match self.group_uid_by_id(group_id) {
            Some(uid) => self.live_group(uid, group_id, path),
            None => {
                let target = ReferenceTarget::Group { group_id };
                self.record(path, target, false, ReferenceIssueReason::MissingGroupId);
            }
        }
    }

    /// Records a reference to a live group and the owner as one of its dependents.
    fn live_group(&mut self, uid: Uuid, group_id: u32, path: &str) {
        self.entry(path, ReferenceTarget::Group { group_id }, true);
        self.add_group_dependent(uid);
    }

    /// Records the owner as a dependent of the group, unless the owner is that group.
    fn add_group_dependent(&mut self, uid: Uuid) {
        let owner = &self.report.owner;
        if owner.domain == ReferenceDomain::Group && owner.uid == uid.simple().to_string() {
            return;
        }
        self.report.group_dependencies.insert(uid);
    }
}

/// Widest range whose audit records one lookup per ID. Wider ranges record the coarse
/// "IDs in use" key instead, which re-audits them whenever any ID is added or removed.
const PER_ID_RANGE_LOOKUP_LIMIT: u32 = 4096;

/// Returns the lookup keys an audit of `range` reads: one `per_id` key per ID for ranges up to
/// [`PER_ID_RANGE_LOOKUP_LIMIT`] wide, so narrow ranges re-audit only when an ID inside them
/// changes, or the single `all_ids` key for wider ranges, so the key count stays bounded.
fn range_lookups(
    range: RangeInclusive<u32>,
    per_id: impl Fn(u32) -> LookupKey,
    all_ids: LookupKey,
) -> Vec<LookupKey> {
    if range.end() - range.start() < PER_ID_RANGE_LOOKUP_LIMIT {
        range.map(per_id).collect()
    } else {
        vec![all_ids]
    }
}

/// One step of a range walk: an ID that exists, or a run of IDs that do not.
enum RangeItem {
    /// An ID with a live target.
    Present(u32),
    /// A run of consecutive IDs without one.
    Missing(RangeInclusive<u32>),
}

/// Merges the ascending `present` IDs of `range` with the runs between them, in traversal
/// order (descending when `reverse`).
fn range_items(range: RangeInclusive<u32>, present: Vec<u32>, reverse: bool) -> Vec<RangeItem> {
    let mut items = missing_id_runs(range, &present)
        .into_iter()
        .map(|run| (*run.start(), RangeItem::Missing(run)))
        .chain(present.into_iter().map(|id| (id, RangeItem::Present(id))))
        .collect::<Vec<_>>();
    items.sort_by_key(|(id, _)| *id);
    if reverse {
        items.reverse();
    }
    items.into_iter().map(|(_, item)| item).collect()
}

/// Orders issues by owner domain, owner ID, path and target.
pub(crate) fn compare_issues(left: &ReferenceIssue, right: &ReferenceIssue) -> Ordering {
    left.source
        .domain
        .cmp(&right.source.domain)
        .then_with(|| left.source.id.cmp(&right.source.id))
        .then_with(|| left.path.cmp(&right.path))
        .then_with(|| left.target.cmp(&right.target))
}

/// Removes resolved fixture references whose fixture or element is missing from `selection`,
/// including nested expressions and union branches. Returns how many references were removed.
pub fn prune_missing_fixture_refs(
    selection: &mut SpatialSelection,
    lookup: &ReferenceLookup,
) -> usize {
    let mut pruned = prune_expr(&mut selection.source, lookup);
    for branch in &mut selection.union {
        pruned += prune_missing_fixture_refs(branch, lookup);
    }
    pruned
}

/// Removes missing resolved fixture references from one expression and its children.
fn prune_expr(expr: &mut SelectionExpr, lookup: &ReferenceLookup) -> usize {
    match expr {
        SelectionExpr::Resolved(fixture_refs) => {
            let before = fixture_refs.len();
            fixture_refs.retain(|fixture_ref| lookup.fixture_ref_exists(fixture_ref));
            before - fixture_refs.len()
        }
        SelectionExpr::Add { lhs, rhs } | SelectionExpr::Sub { lhs, rhs } => {
            prune_expr(lhs, lookup) + prune_expr(rhs, lookup)
        }
        SelectionExpr::Span(inner) => prune_expr(inner, lookup),
        SelectionExpr::Spatial(selection) => prune_missing_fixture_refs(selection, lookup),
        SelectionExpr::Fixture(_)
        | SelectionExpr::FixtureRange { .. }
        | SelectionExpr::FixtureMap { .. }
        | SelectionExpr::Group(_) => 0,
    }
}

/// Reports the stored selection of a group.
impl ReferenceSource for Group {
    fn visit_references(&self, visit: &mut dyn FnMut(&str, HeldReference<'_>)) {
        visit("selection", HeldReference::Selection(&self.selection));
    }

    fn visit_selections_mut(&mut self, visit: &mut dyn FnMut(&mut SpatialSelection)) {
        visit(&mut self.selection);
    }
}
