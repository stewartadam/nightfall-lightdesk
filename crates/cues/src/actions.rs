// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The cue object kind that action arguments address, and how bindings check it.

use bevy_app::App;
use bevy_ecs::prelude::World;
use bevy_ecs::schedule::common_conditions::resource_exists_and_changed;
use nightfall_actions::{ActionAppExt, ActionObjectKind, InvocationError};
use nightfall_engine::prelude::DataProvider;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::cue::{Cue, Sequence};
use crate::data_provider_ext::CueDataProviderExt;

/// Object kind of cue arguments, stored as the cue's persistent UID string.
pub const CUE_OBJECT_KIND: ActionObjectKind = ActionObjectKind::new("cue");

/// Operator-facing ID of a cue: its sequence's ID and its own, written `sequence.cue`, such as
/// `1.5`.
///
/// Cue IDs are only unique within their sequence, so a cue alone needs both. It serializes as
/// text, since a decimal number would read cue 10 as cue 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct SequenceCueId {
    /// ID of the sequence holding the cue.
    pub sequence: u32,
    /// ID of the cue within the sequence.
    pub cue: u32,
}

impl std::fmt::Display for SequenceCueId {
    /// Writes the ID as operators type it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.sequence, self.cue)
    }
}

impl From<SequenceCueId> for String {
    /// Writes the ID as operators type it.
    fn from(id: SequenceCueId) -> Self {
        id.to_string()
    }
}

impl TryFrom<String> for SequenceCueId {
    type Error = String;

    /// Reads an ID written as `sequence.cue`.
    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.split_once('.')
            .and_then(|(sequence, cue)| {
                Some(Self {
                    sequence: sequence.parse().ok()?,
                    cue: cue.parse().ok()?,
                })
            })
            .ok_or_else(|| format!("\"{text}\" is not written as sequence.cue, such as \"1.5\""))
    }
}

/// Finds the UID of the cue with an operator-facing ID.
fn resolve_cue_uid(world: &World, id: SequenceCueId) -> Option<Uuid> {
    world
        .get_resource::<DataProvider<Cue>>()?
        .cue_by_sequence_id(
            world.get_resource::<DataProvider<Sequence>>()?,
            id.sequence,
            id.cue,
        )
        .ok()
        .map(|cue| cue.identifiers.uid)
}

/// Finds the operator-facing ID of a cue from the sequence that plays it.
fn resolve_cue_id(world: &World, uid: Uuid) -> Option<SequenceCueId> {
    let cue = world
        .get_resource::<DataProvider<Cue>>()?
        .get(uid)
        .ok()?
        .identifiers
        .id;
    let sequence = world
        .get_resource::<DataProvider<Sequence>>()?
        .iter()
        .filter(|sequence| sequence.steps.iter().any(|step| Uuid::from(*step) == uid))
        .map(|sequence| sequence.identifiers.id)
        .min()?;
    Some(SequenceCueId { sequence, cue })
}

/// Registers how stored bindings check that the cue they address exists, and how cues
/// translate between their operator-facing ID and UID.
///
/// [`crate::CuePlugin`] calls this once. Binding diagnostics are recomputed when cue
/// definitions change.
pub(crate) fn register_cue_target_validator(app: &mut App) {
    app.register_action_target_validator::<Uuid, _>(CUE_OBJECT_KIND, |world, uid| {
        if world
            .get_resource::<DataProvider<Cue>>()
            .is_some_and(|cues| cues.get(uid).is_ok())
        {
            return Ok(());
        }
        Err(InvocationError::new(
            "cue.not_found",
            format!("Cue with UID {uid} does not exist"),
        )
        .with_details(serde_json::json!({ "cue": uid })))
    })
    .register_identifier_translation(CUE_OBJECT_KIND, resolve_cue_uid, resolve_cue_id)
    .invalidate_action_targets_when(resource_exists_and_changed::<DataProvider<Cue>>);
}

#[cfg(test)]
mod tests {
    use nightfall::prelude::Identifiers;
    use nightfall_actions::{
        ActionDescriptor, ActionParameter, ActionParameterKind, ActionReference, ActionRegistry,
        InvocationDispatch,
    };

    use super::*;

    /// Verifies bindings addressing a cue pass while the cue exists and report
    /// `cue.not_found` once it is gone.
    #[test]
    fn cue_targets_are_validated_against_stored_cues() {
        let mut app = App::new();
        app.init_resource::<DataProvider<Cue>>();
        register_cue_target_validator(&mut app);
        app.register_action::<serde::de::IgnoredAny, _>(
            ActionDescriptor::new("test.cue", "Test cue", "Tests").with_parameter(
                ActionParameter::required(
                    "cue",
                    "Cue",
                    ActionParameterKind::Object(CUE_OBJECT_KIND),
                ),
            ),
            |_world, _arguments, _invocation| Ok(InvocationDispatch::succeeded()),
        );
        let uid = Uuid::new_v4();
        app.world_mut()
            .resource_mut::<DataProvider<Cue>>()
            .add(Cue {
                identifiers: Identifiers {
                    id: 1,
                    uid,
                    label: "Opening".to_owned(),
                },
                ..Default::default()
            })
            .expect("the test cue should be stored");
        let reference = ActionReference::new("test.cue", serde_json::json!({ "cue": uid }));
        let missing =
            ActionReference::new("test.cue", serde_json::json!({ "cue": Uuid::new_v4() }));

        let world = app.world();
        let registry = world.resource::<ActionRegistry>();
        assert!(registry.validate_target(world, &reference).is_ok());
        let error = registry
            .validate_target(world, &missing)
            .expect_err("a deleted cue should fail validation");
        assert_eq!(error.code, "cue.not_found");
    }

    /// Verifies cue IDs name the cue within its sequence, so cue 5 of two sequences stay
    /// distinct, and that a decimal number is refused rather than misread.
    #[test]
    fn cue_ids_are_scoped_to_their_sequence() {
        let mut app = App::new();
        app.init_resource::<DataProvider<Cue>>();
        app.init_resource::<DataProvider<Sequence>>();
        register_cue_target_validator(&mut app);
        app.register_action::<serde::de::IgnoredAny, _>(
            ActionDescriptor::new("test.cue", "Test cue", "Tests").with_parameter(
                ActionParameter::required(
                    "cue",
                    "Cue",
                    ActionParameterKind::Object(CUE_OBJECT_KIND),
                ),
            ),
            |_world, _arguments, _invocation| Ok(InvocationDispatch::succeeded()),
        );
        let mut uids = Vec::new();
        for sequence in [1, 2] {
            let cue = Cue {
                identifiers: Identifiers {
                    id: 10,
                    ..Default::default()
                },
                ..Default::default()
            };
            let uid = cue.identifiers.uid;
            uids.push(uid);
            let world = app.world_mut();
            world
                .resource_mut::<DataProvider<Cue>>()
                .add(cue)
                .expect("the test cue should be stored");
            world
                .resource_mut::<DataProvider<Sequence>>()
                .add(Sequence {
                    identifiers: Identifiers {
                        id: sequence,
                        ..Default::default()
                    },
                    steps: vec![uid.into()],
                    ..Default::default()
                })
                .expect("the test sequence should be stored");
        }
        let world = app.world();
        let registry = world.resource::<ActionRegistry>();
        let reference = |cue| ActionReference::new("test.cue", serde_json::json!({ "cue": cue }));

        let stored = registry
            .targets_from_ids(world, &reference(serde_json::json!("2.10")))
            .expect("cue 2.10 should resolve");
        assert_eq!(stored, reference(serde_json::json!(uids[1])));
        assert_eq!(
            registry.targets_to_ids(world, &stored),
            reference(serde_json::json!("2.10"))
        );
        let missing = registry
            .targets_from_ids(world, &reference(serde_json::json!("3.10")))
            .expect_err("sequence 3 does not exist");
        assert_eq!(missing.message, "Cue 3.10 does not exist");
        let decimal = registry
            .targets_from_ids(world, &reference(serde_json::json!(2.1)))
            .expect_err("a decimal number is not a cue ID");
        assert_eq!(decimal.code, "action.invalid_arguments");
    }
}
