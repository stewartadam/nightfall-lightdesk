// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Show-wide rewrites of the action references that stores hold.
//!
//! A domain whose edit changes what stored actions should address, such as a reorder that
//! moves the cue a saved jump lands on, builds an [`ActionRewrite`] while it expands that edit's
//! command. [`ActionRetargetPlanners::plan`] asks every store that keeps action references for
//! the commands that apply the rewrite to it. The domain queues those commands in the edit's own
//! undo step, so each store records and undoes its part exactly, and undo never recomputes a
//! rewrite.

use std::fmt::{self, Debug};
use std::sync::Arc;

use bevy_app::App;
use bevy_ecs::prelude::*;
use nightfall_engine::prelude::*;

use crate::binding_undo::BindingStore;
use crate::invocation::ActionReference;

/// Rewrites one stored action reference in place, returning whether it changed it.
type Rewrite = dyn Fn(&mut ActionReference) -> bool + Send + Sync;

/// A rewrite that every store holding action references applies to each reference it holds.
#[derive(Clone)]
pub struct ActionRewrite {
    /// The rewrite, shared by every store that applies it.
    rewrite: Arc<Rewrite>,
}

impl ActionRewrite {
    /// Wraps a rewrite that changes a reference in place and returns whether it changed it.
    pub fn new(rewrite: impl Fn(&mut ActionReference) -> bool + Send + Sync + 'static) -> Self {
        Self {
            rewrite: Arc::new(rewrite),
        }
    }

    /// Applies the rewrite to one reference, returning whether it changed the reference.
    pub fn apply(&self, action: &mut ActionReference) -> bool {
        (self.rewrite)(action)
    }

    /// Returns a rewritten copy of `action`, or `None` when the rewrite leaves it as it is.
    pub fn rewritten(&self, action: &ActionReference) -> Option<ActionReference> {
        let mut action = action.clone();
        self.apply(&mut action).then_some(action)
    }
}

impl Debug for ActionRewrite {
    /// Formats the rewrite without its closure.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActionRewrite").finish_non_exhaustive()
    }
}

/// Plans the commands that apply a rewrite to the references one store holds.
type RetargetPlanner = Box<dyn Fn(&World, &ActionRewrite) -> Vec<DynEnginePayload> + Send + Sync>;

/// The stores that hold action references, each as a planner of the commands that rewrite it.
#[derive(Resource, Default)]
pub struct ActionRetargetPlanners {
    /// One planner per store.
    planners: Vec<RetargetPlanner>,
}

impl ActionRetargetPlanners {
    /// Adds the planner of one store's rewrite commands.
    pub fn register(
        &mut self,
        planner: impl Fn(&World, &ActionRewrite) -> Vec<DynEnginePayload> + Send + Sync + 'static,
    ) {
        self.planners.push(Box::new(planner));
    }

    /// Returns the commands that apply `rewrite` to every store, in registration order.
    ///
    /// Stores holding no reference the rewrite changes contribute no command.
    pub fn plan(&self, world: &World, rewrite: &ActionRewrite) -> Vec<DynEnginePayload> {
        self.planners
            .iter()
            .flat_map(|planner| planner(world, rewrite))
            .collect()
    }
}

/// A binding store whose bindings each hold one action reference.
pub trait ActionBindingStore: BindingStore {
    /// Returns the action a binding invokes.
    fn binding_action(binding: &Self::Binding) -> &ActionReference;

    /// Returns a copy of `binding` that invokes `action` instead.
    fn with_action(binding: &Self::Binding, action: ActionReference) -> Self::Binding;
}

/// Registers a binding store as holding action references, rewritten through `upsert`, the
/// store's own undoable command that replaces one binding in place.
pub fn register_binding_retarget<S, C>(app: &mut App, upsert: fn(S::Binding) -> C)
where
    S: ActionBindingStore,
    C: EnginePayload,
{
    app.world_mut()
        .get_resource_or_init::<ActionRetargetPlanners>()
        .register(move |world, rewrite| {
            let Some(store) = world.get_resource::<S>() else {
                return Vec::new();
            };
            store
                .bindings()
                .iter()
                .filter_map(|binding| {
                    let action = rewrite.rewritten(S::binding_action(binding))?;
                    Some(Box::new(upsert(S::with_action(binding, action))) as DynEnginePayload)
                })
                .collect()
        });
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Verifies a rewritten copy is returned only for references the rewrite changes.
    #[test]
    fn rewritten_copies_only_changed_references() {
        let rewrite = ActionRewrite::new(|action| {
            if action.id.as_str() != "a" {
                return false;
            }
            action.arguments = json!({ "n": 2 });
            true
        });

        assert_eq!(
            rewrite.rewritten(&ActionReference::new("a", json!({ "n": 1 }))),
            Some(ActionReference::new("a", json!({ "n": 2 })))
        );
        assert_eq!(
            rewrite.rewritten(&ActionReference::new("b", json!({ "n": 1 }))),
            None
        );
    }
}
