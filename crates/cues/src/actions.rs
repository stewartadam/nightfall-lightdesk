// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The cue object kind that action arguments address, and how bindings check it.

use bevy_app::App;
use bevy_ecs::schedule::common_conditions::resource_exists_and_changed;
use nightfall_actions::{ActionAppExt, ActionObjectKind, InvocationError};
use nightfall_engine::prelude::DataProvider;
use uuid::Uuid;

use crate::cue::Cue;

/// Object kind of cue arguments, stored as the cue's persistent UID string.
pub const CUE_OBJECT_KIND: ActionObjectKind = ActionObjectKind::new("cue");

/// Registers how stored bindings check that the cue they address exists.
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
}
