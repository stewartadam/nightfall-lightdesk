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
use nightfall::prelude::Macro;
use nightfall_actions::{
    ActionInput, ActionInvocation, ActionParameterKind, ActionReference, ActionRegistry,
    ActionSurface, ActionTargetOption, InvocationOutcome, dispatch_invocation, is_client_action,
};
use nightfall_engine::prelude::DataProvider;
use nightfall_engine::prelude::{CommandTracker, UndoId};
use nightfall_fixtures::prelude::{ConsoleDmxAddresses, FixtureDataProviderExt};
use nightfall_undo::prelude::UndoManager;
use serde::Serialize;
use serde_json::{Value, json};

use crate::access::{AgentGrant, AgentScope};
use crate::bridge::{PendingReport, expect_report};
use crate::programming;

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

/// Describes a parameter kind the way agents fill it in: object kinds by name, which
/// `list_action_targets` resolves, and numbers with their range.
fn kind_summary(kind: &ActionParameterKind) -> Value {
    match kind {
        ActionParameterKind::Clip => json!("clip"),
        ActionParameterKind::Master => json!("master"),
        ActionParameterKind::Fader => json!("fader"),
        ActionParameterKind::Timeline => json!("timeline"),
        ActionParameterKind::Cue => json!("cue"),
        ActionParameterKind::Macro => json!("macro"),
        ActionParameterKind::Panel => json!("panel"),
        ActionParameterKind::Integer { min, max } => {
            json!({ "type": "integer", "min": min, "max": max })
        }
        ActionParameterKind::Number { min, max } => {
            json!({ "type": "number", "min": min, "max": max })
        }
        ActionParameterKind::Text => json!("text"),
    }
}

/// Lists the objects that action arguments of `kind` can address, or `None` when the desk
/// cannot list that kind.
pub fn action_targets(
    world: &World,
    kind: &ActionParameterKind,
) -> Option<Vec<ActionTargetOption>> {
    world
        .get_resource::<ActionRegistry>()?
        .list_targets(world, kind)
}

/// Checks that the agent holding `grant` may invoke `action` and that its arguments fit the
/// action's parameters and address objects that exist, explaining the first problem found.
///
/// Live invocation resolves its targets but does not check numeric ranges, so agents are held
/// to the same checks a stored binding gets before anything reaches the desk. Actions hosted
/// by connected clients are refused: they run in operators' browsers, not on the desk.
///
/// `scopes` overrides the scopes the action's category needs, for tools that check what the
/// action will do themselves, such as the command line.
pub fn validate_action(
    world: &World,
    grant: &AgentGrant,
    action: &ActionReference,
    scopes: Option<&[AgentScope]>,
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
        .map_err(|error| format!("{} ({})", error.message, error.code))?;
    if let Some(macro_scopes) = started_macro_scopes(world, action)? {
        return grant.require_all(&macro_scopes);
    }
    let category = registry
        .get(&action.id)
        .map(|descriptor| descriptor.category.as_str())
        .unwrap_or_default();
    grant.require_all(scopes.unwrap_or_else(|| AgentScope::needed_for_action(category)))
}

/// Checks that an agent may map a controller to `action`: that its target exists, and that
/// the agent has the scopes firing the action needs, since the mapping fires it later. The
/// desk checks the action itself when it stores the mapping. Actions that run in the Web UI
/// need no more, as they change no show state.
pub fn check_mapping_scopes(
    world: &World,
    grant: &AgentGrant,
    action: &ActionReference,
) -> Result<(), String> {
    if is_client_action(&action.id) {
        return Ok(());
    }
    if let Some(registry) = world.get_resource::<ActionRegistry>() {
        registry
            .validate_target(world, action)
            .map_err(|error| format!("{} ({})", error.message, error.code))?;
    }
    if let Some(macro_scopes) = started_macro_scopes(world, action)? {
        return grant.require_all(&macro_scopes);
    }
    let category = world
        .get_resource::<ActionRegistry>()
        .and_then(|registry| registry.get(&action.id))
        .map(|descriptor| descriptor.category.as_str())
        .unwrap_or_default();
    grant.require_all(AgentScope::needed_for_action(category))
}

/// Checks the macro an action starts, releases or stops, so a macro cannot run what an agent
/// may not, and returns the scopes the action needs. Releasing and stopping run the macro's
/// release commands. Returns `None` for actions that run no macro commands.
fn started_macro_scopes(
    world: &World,
    action: &ActionReference,
) -> Result<Option<Vec<AgentScope>>, String> {
    if !matches!(
        action.id.as_str(),
        "macro.start" | "macro.release" | "macro.stop"
    ) {
        return Ok(None);
    }
    let uid = action
        .arguments
        .get("macro_uid")
        .and_then(Value::as_str)
        .and_then(|uid| uuid::Uuid::parse_str(uid).ok())
        .ok_or("Name the macro with the value list_action_targets gives")?;
    let number = world
        .get_resource::<DataProvider<Macro>>()
        .and_then(|macros| macros.get(uid).ok().map(|found| found.identifiers.id))
        .ok_or("That macro does not exist")?;
    programming::macro_scopes(number, &programming::show_macros(world)).map(Some)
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
///
/// When the action submits a tracked command, the agent waits for that command's own result,
/// so it learns whether the change actually happened rather than only that it was dispatched.
pub fn invoke(
    world: &mut World,
    grant: &AgentGrant,
    action: ActionReference,
    input: ActionInput,
    scopes: Option<&[AgentScope]>,
) -> Result<Invoked, String> {
    validate_action(world, grant, &action, scopes)?;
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
        InvocationOutcome::Failed(error) => Err(format!("{} ({})", error.message, error.code)),
    }
}

/// One patched fixture as the patch shows it.
#[derive(Debug, Serialize, PartialEq)]
pub struct PatchRow {
    /// Fixture number.
    pub number: u32,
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

/// Lists patched fixtures by number, keeping those on `universe` and those whose number,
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
                number: fixture.identifiers.id,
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
                row.number.to_string() == search
                    || [&row.name, &row.make, &row.model]
                        .iter()
                        .any(|field| field.to_lowercase().contains(search))
            })
        })
        .collect();
    rows.sort_by_key(|row| row.number);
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
        ActionDescriptor, ActionInvocation, ActionParameter, InvocationDispatch,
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

    /// Builds a world whose registry holds one action agents may invoke, one they may not, and
    /// a master lister.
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
        registry.register_target_lister(ActionParameterKind::Master, |_world| {
            vec![ActionTargetOption::new(json!("uid-1"), 1, "Intensity")]
        });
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
            validate_action(&world, grant, &action(id, arguments), None)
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

    /// Verifies object kinds list through their domain's lister, and unlisted kinds report so.
    #[test]
    fn lists_action_targets_by_kind() {
        let world = world();
        let masters = action_targets(&world, &ActionParameterKind::Master).unwrap();
        assert_eq!(masters[0].label, "Intensity");
        assert!(action_targets(&world, &ActionParameterKind::Clip).is_none());
    }
}
