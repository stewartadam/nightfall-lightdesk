// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Compact views of show state for agents, built on the engine thread.
//!
//! Views leave out internal detail such as entity IDs and keep to what an operator would read
//! off the desk, so agents spend few tokens to find what they need.

use bevy_ecs::prelude::World;
use nightfall_actions::{
    ActionInput, ActionInvocation, ActionParameterKind, ActionReference, ActionRegistry,
    ActionSurface, InvocationError, InvocationOutcome, dispatch_invocation, is_client_action,
};
use nightfall_engine::prelude::{CommandTracker, UndoId};
use nightfall_fixtures::prelude::{ConsoleDmxAddresses, FixtureDataProviderExt};
use nightfall_undo::prelude::UndoManager;
use serde::Serialize;
use serde_json::{Value, json};

use crate::access::{AgentGrant, AgentScope};
use crate::bridge::{PendingReport, expect_report};

/// Lists the actions agents may invoke, optionally only those in one category.
pub fn actions(world: &World, category: Option<&str>) -> Vec<Value> {
    let Some(registry) = world.get_resource::<ActionRegistry>() else {
        return Vec::new();
    };
    registry
        .iter()
        .filter(|descriptor| descriptor.surfaces.contains(&ActionSurface::Agent))
        .filter(|descriptor| {
            category.is_none_or(|category| descriptor.category.eq_ignore_ascii_case(category))
        })
        .map(|descriptor| {
            let parameters: Vec<Value> = descriptor
                .parameters
                .iter()
                .map(|parameter| {
                    json!({
                        "name": parameter.name,
                        "label": parameter.label,
                        "kind": kind_summary(&parameter.kind),
                        "required": parameter.required,
                    })
                })
                .collect();
            let mut entry = json!({
                "id": descriptor.id.as_str(),
                "label": descriptor.label,
                "category": descriptor.category,
                "input": descriptor.input,
                "parameters": parameters,
                "scopes": AgentScope::needed_for_action(&descriptor.category)
                    .iter()
                    .map(|scope| scope.label())
                    .collect::<Vec<_>>(),
            });
            if let Some(description) = &descriptor.description {
                entry["description"] = json!(description);
            }
            entry
        })
        .collect()
}

/// Describes a parameter kind the way agents fill it in: object kinds by name, which take the
/// object's ID, and plain numbers with their range.
fn kind_summary(kind: &ActionParameterKind) -> Value {
    match kind {
        ActionParameterKind::Object(kind) => json!(kind.as_str()),
        ActionParameterKind::Integer { min, max } => {
            json!({ "type": "integer", "min": min, "max": max })
        }
        ActionParameterKind::Number { min, max } => {
            json!({ "type": "number", "min": min, "max": max })
        }
        ActionParameterKind::Text => json!("text"),
    }
}

/// Turns an action as an agent writes it, with objects given by ID, into the reference the
/// desk stores and invokes, explaining which object is missing.
pub fn resolve_action(world: &World, action: &ActionReference) -> Result<ActionReference, String> {
    world
        .get_resource::<ActionRegistry>()
        .ok_or("Actions are unavailable")?
        .targets_from_ids(world, action)
        .map_err(|error| describe_error(&error))
}

/// Words an action error for agents: what is wrong, then the desk's stable code.
fn describe_error(error: &InvocationError) -> String {
    format!("{} ({})", error.message, error.code)
}

/// Checks that the agent holding `grant` may invoke `action` and that its arguments fit the
/// action's parameters and address objects that exist, explaining the first problem found.
///
/// Live invocation resolves its targets but does not check numeric ranges, so agents are held
/// to the same checks a stored binding gets before anything reaches the desk. Actions hosted
/// by connected clients are refused: they run in operators' browsers, not on the desk.
pub fn validate_action(
    world: &World,
    grant: &AgentGrant,
    action: &ActionReference,
) -> Result<(), String> {
    if is_client_action(&action.id) {
        return Err(format!(
            "{} runs in the Web UI and cannot be invoked by agents",
            action.id.as_str()
        ));
    }
    let registry = world
        .get_resource::<ActionRegistry>()
        .ok_or("Actions are unavailable")?;
    registry
        .validate_reference(action, ActionSurface::Agent)
        .and_then(|()| registry.validate_target(world, action))
        .map_err(|error| describe_error(&error))?;
    let category = registry
        .get(&action.id)
        .map(|descriptor| descriptor.category.as_str())
        .unwrap_or_default();
    grant.require_all(AgentScope::needed_for_action(category))
}

/// What an agent's action did once dispatched.
pub enum Invoked {
    /// The action submitted a tracked command, which finishes later in its undo step.
    Submitted {
        /// Where the command's terminal result arrives.
        pending: PendingReport,
        /// Undo step the command records its changes in.
        undo_id: Option<UndoId>,
    },
    /// The action finished at once.
    Finished {
        /// What happened, for the agent.
        summary: &'static str,
        /// Domain output, when the action gave some.
        output: Option<Value>,
    },
}

/// Validates and dispatches one action for an agent, attributed to the agent's name.
/// `action` gives its objects by ID.
///
/// When the action submits a tracked command, the agent waits for that command's own result,
/// so it learns whether the change actually happened rather than only that it was dispatched.
pub fn invoke(
    world: &mut World,
    grant: &AgentGrant,
    action: ActionReference,
    input: ActionInput,
) -> Result<Invoked, String> {
    let action = resolve_action(world, &action)?;
    validate_action(world, grant, &action)?;
    let invocation =
        ActionInvocation::new(action, ActionSurface::Agent, input).with_source(&grant.name);
    match dispatch_invocation(world, invocation) {
        InvocationOutcome::Submitted { command_id } => {
            let undo_id = world
                .get_resource::<CommandTracker>()
                .and_then(|tracker| tracker.active_command(command_id))
                .map(|command| command.undo_id);
            Ok(Invoked::Submitted {
                pending: expect_report(world, command_id),
                undo_id,
            })
        }
        InvocationOutcome::Accepted => Ok(Invoked::Finished {
            summary: "accepted",
            output: None,
        }),
        InvocationOutcome::Succeeded { output } => Ok(Invoked::Finished {
            summary: "done",
            output,
        }),
        InvocationOutcome::Ignored => Ok(Invoked::Finished {
            summary: "had no effect for that input",
            output: None,
        }),
        InvocationOutcome::Failed(error) => Err(describe_error(&error)),
    }
}

/// One patched fixture as the patch shows it.
#[derive(Debug, Serialize, PartialEq)]
pub struct PatchRow {
    /// Fixture ID.
    pub id: u32,
    /// Name the user gave the fixture.
    pub name: String,
    /// Manufacturer.
    pub make: String,
    /// Model.
    pub model: String,
    /// DMX mode.
    pub mode: String,
    /// Console universe of the fixture's first channel, when it is patched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub universe: Option<u16>,
    /// Console address of the fixture's first channel, when it is patched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<u16>,
}

/// Lists patched fixtures by ID, keeping those on `universe` and those whose ID,
/// name, make or model contains `search`, ignoring case.
pub fn patch(world: &World, universe: Option<u16>, search: Option<&str>) -> Vec<PatchRow> {
    let Some(fixtures) = world.get_resource::<FixtureDataProviderExt>() else {
        return Vec::new();
    };
    let addresses = world.get_resource::<ConsoleDmxAddresses>();
    let search = search.map(str::to_lowercase);
    let mut rows: Vec<PatchRow> = fixtures
        .inner
        .iter()
        .map(|entry| {
            let fixture = entry.value();
            let address = addresses
                .and_then(|addresses| addresses.addresses.get(&fixture.identifiers.uid).copied());
            PatchRow {
                id: fixture.identifiers.id,
                name: fixture.identifiers.label.clone(),
                make: fixture.make.clone(),
                model: fixture.model.clone(),
                mode: fixture.mode.clone(),
                universe: address.map(|address| address.universe),
                address: address.map(|address| address.address),
            }
        })
        .filter(|row| universe.is_none_or(|universe| row.universe == Some(universe)))
        .filter(|row| {
            search.as_deref().is_none_or(|search| {
                row.id.to_string() == search
                    || [&row.name, &row.make, &row.model]
                        .iter()
                        .any(|field| field.to_lowercase().contains(search))
            })
        })
        .collect();
    rows.sort_by_key(|row| row.id);
    rows
}

/// Returns the undo step that undo would revert next, if any.
pub fn next_undo(world: &World) -> Option<UndoId> {
    world
        .get_resource::<UndoManager>()?
        .peek_undo()
        .map(|group| group.undo_id)
}

/// Returns the step that redo would apply next, if any.
pub fn next_redo(world: &World) -> Option<UndoId> {
    world
        .get_resource::<UndoManager>()?
        .peek_redo()
        .map(|group| group.undo_id)
}

#[cfg(test)]
mod tests {
    use nightfall_actions::{
        ActionDescriptor, ActionInvocation, ActionObjectKind, ActionParameter, InvocationDispatch,
    };
    use serde::Deserialize;

    use super::*;

    /// Arguments of the test tempo action.
    #[derive(Deserialize)]
    struct BpmArguments {
        /// Tempo to set.
        #[allow(dead_code)]
        bpm: f64,
    }

    /// UID of the test show's only master, ID 1.
    const MASTER_UID: uuid::Uuid = uuid::Uuid::from_u128(1);

    /// Builds a world whose registry holds one action agents may invoke, two they may not, and
    /// the IDs of a single master.
    fn world() -> World {
        let mut registry = ActionRegistry::default();
        registry.register::<BpmArguments, _>(
            ActionDescriptor::new("tempo.set", "Set tempo", "Tempo").with_parameter(
                ActionParameter::required(
                    "bpm",
                    "BPM",
                    ActionParameterKind::Number {
                        min: 20.0,
                        max: 300.0,
                    },
                ),
            ),
            |_world: &mut World, _arguments: BpmArguments, _invocation: &ActionInvocation| {
                Ok(InvocationDispatch::succeeded())
            },
        );
        registry.register::<serde_json::Value, _>(
            ActionDescriptor::new("timeline.only", "Timeline only", "Timeline")
                .with_surfaces([ActionSurface::Timeline]),
            |_world: &mut World, _arguments: serde_json::Value, _invocation: &ActionInvocation| {
                Ok(InvocationDispatch::succeeded())
            },
        );
        registry.register::<serde_json::Value, _>(
            ActionDescriptor::new("master.on", "Master on", "Masters")
                .with_parameter(ActionParameter::required(
                    "master",
                    "Master",
                    ActionParameterKind::Object(ActionObjectKind::new("master")),
                ))
                .with_surfaces([ActionSurface::Midi]),
            |_world: &mut World, _arguments: serde_json::Value, _invocation: &ActionInvocation| {
                Ok(InvocationDispatch::succeeded())
            },
        );
        registry.register_identifier_translation(
            ActionObjectKind::new("master"),
            |_world, id: u32| (id == 1).then_some(MASTER_UID),
            |_world, uid| (uid == MASTER_UID).then_some(1),
        );
        let mut world = World::new();
        world.insert_resource(registry);
        world
    }

    /// Verifies agents see only actions open to them, with parameter kinds they can read.
    #[test]
    fn lists_actions_open_to_agents() {
        let world = world();
        let listed = actions(&world, None);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["id"], "tempo.set");
        assert_eq!(listed[0]["parameters"][0]["kind"]["type"], "number");
        assert!(actions(&world, Some("tempo")).len() == 1);
        assert!(actions(&world, Some("Clips")).is_empty());
    }

    /// Builds a grant for a test token with `scopes`.
    fn grant(scopes: &[AgentScope]) -> AgentGrant {
        AgentGrant {
            token_id: uuid::Uuid::new_v4(),
            name: "Test agent".into(),
            scopes: scopes.to_vec(),
        }
    }

    /// Verifies agent invocations are held to argument ranges, surface restrictions, the
    /// token's scopes, and kept away from actions hosted by the Web UI.
    #[test]
    fn validates_agent_actions() {
        let world = world();
        let control = grant(&[AgentScope::Control]);
        let action = |id: &str, arguments: Value| ActionReference::new(id, arguments);
        let check = |grant: &AgentGrant, id: &str, arguments: Value| {
            validate_action(&world, grant, &action(id, arguments))
        };
        assert!(check(&control, "tempo.set", json!({ "bpm": 128 })).is_ok());
        let out_of_range = check(&control, "tempo.set", json!({ "bpm": 5 }));
        assert!(
            out_of_range
                .unwrap_err()
                .contains("action.invalid_arguments")
        );
        let missing = check(&control, "tempo.set", json!({}));
        assert!(missing.unwrap_err().contains("action.missing_argument"));
        let restricted = check(&control, "timeline.only", json!({}));
        assert!(
            restricted
                .unwrap_err()
                .contains("action.surface_not_allowed")
        );
        let read_only = check(
            &grant(&[AgentScope::Read]),
            "tempo.set",
            json!({ "bpm": 128 }),
        );
        assert!(read_only.unwrap_err().contains("needs the control scope"));
        let client = check(&control, "ui.open_panel", json!({}));
        assert!(client.unwrap_err().contains("runs in the Web UI"));
    }

    /// Verifies actions that can run arbitrary work need every write scope, while playback
    /// and programmer categories need only their own.
    #[test]
    fn action_scopes_follow_category() {
        assert_eq!(
            AgentScope::needed_for_action("Clips"),
            [AgentScope::Control]
        );
        assert_eq!(
            AgentScope::needed_for_action("Programmer"),
            [AgentScope::Program]
        );
        assert_eq!(AgentScope::needed_for_action("Macros").len(), 3);
        assert_eq!(AgentScope::needed_for_action("Something new").len(), 3);
    }

    /// Verifies agents give objects by ID, and learn which one is missing or that a UID is
    /// not an ID.
    #[test]
    fn agents_give_objects_by_id() {
        let world = world();
        let resolve = |master: Value| {
            resolve_action(
                &world,
                &ActionReference::new("master.on", json!({ "master": master })),
            )
        };
        assert_eq!(
            resolve(json!(1)).unwrap().arguments,
            json!({ "master": MASTER_UID })
        );
        assert_eq!(
            resolve(json!(2)).unwrap_err(),
            "Master 2 does not exist (master.not_found)"
        );
        assert!(
            resolve(json!(MASTER_UID))
                .unwrap_err()
                .contains("expected the master's ID")
        );
    }
}
