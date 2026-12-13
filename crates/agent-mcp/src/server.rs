// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The MCP endpoint and its tools.
//!
//! Every request must carry a valid agent token; a read-only token works only with the tools that read.
//! Tools that change the show submit commands through client ingress, attributed to the
//! token's name, so they get the same validation, undo capture and results as the Web UI.

use std::collections::BTreeMap;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::MethodRouter;
use bevy_ecs::prelude::World;
use nightfall_actions::{ActionInput, ActionReference, desk_eval_action};
use nightfall_cmd_parse::split_command_statements;
use nightfall_engine::prelude::*;
use nightfall_mvr_import::prelude::{RigImportPreview, RigImportSessions};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::access::{AgentGrant, SharedAgentAccess};
use crate::bridge::{AgentBridge, CommandReport};
use crate::lists;
use crate::programming::{self, StoreMode};
use crate::reads::{self, Invoked};
use crate::rig::{self, NewFixtures, PatchStart};

/// Instructions sent to agents when they connect.
const INSTRUCTIONS: &str = "Drives a Nightfall lighting desk. Changes are live: the desk outputs them to the rig at once. \
Find what to address with list_actions, get_patch and the list tools (list_clips, list_cues, list_masters, list_faders, list_macros, list_timelines) before changing anything. \
Actions are identified by ID and take arguments by parameter name; clips, masters, faders, macros and timelines are given by the ID the desk shows, such as 5. \
Cue IDs are unique within their sequence and written as text, sequence.cue, such as \"1.5\". \
Program with the command line: check_command first, then run_command. set_attribute and record_cue build common commands for you. \
Read the programmer with get_programmer. \
Set up the rig with search_fixture_types and patch_fixtures, or import an MVR file with plan_rig_import then commit_rig_import. \
Use undo to revert your own last change.";

/// Builds the route that serves the MCP endpoint, checking each request's token first.
pub fn route(bridge: AgentBridge, access: SharedAgentAccess) -> MethodRouter {
    let undo_steps = AgentUndoSteps::default();
    let config = StreamableHttpServerConfig::default().disable_allowed_hosts();
    let service = StreamableHttpService::new(
        move || Ok(DeskTools::new(bridge.clone(), undo_steps.clone())),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    axum::routing::any_service(service).layer(axum::middleware::from_fn(
        move |request: Request, next: Next| {
            let access = access.clone();
            async move { authorize(access, request, next).await }
        },
    ))
}

/// Admits requests with a valid bearer token, attaching its grant for the tools to read.
async fn authorize(access: SharedAgentAccess, mut request: Request, next: Next) -> Response {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim());
    match access.authorize(token) {
        Ok(grant) => {
            request.extensions_mut().insert(grant);
            next.run(request).await
        }
        Err(refusal) => (StatusCode::UNAUTHORIZED, refusal.message()).into_response(),
    }
}

/// Undo steps each token's agent made, so an agent only undoes its own work.
#[derive(Clone, Default)]
struct AgentUndoSteps(Arc<Mutex<HashMap<Uuid, HashSet<UndoId>>>>);

impl AgentUndoSteps {
    /// Records that the agent using `token` made `step`.
    fn record(&self, token: Uuid, step: UndoId) {
        self.lock().entry(token).or_default().insert(step);
    }

    /// Returns whether the agent using `token` made `step`.
    fn owns(&self, token: Uuid, step: UndoId) -> bool {
        self.lock()
            .get(&token)
            .is_some_and(|steps| steps.contains(&step))
    }

    /// Locks the step table.
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, HashSet<UndoId>>> {
        self.0
            .lock()
            .expect("agent undo steps should not be poisoned")
    }
}

/// Input an agent invokes an action with.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum InputArg {
    /// Fire a trigger action once.
    Trigger,
    /// Press a momentary action, as holding a button down.
    Press,
    /// Release a momentary action pressed earlier.
    Release,
}

/// Arguments of `list_actions`.
#[derive(Debug, Deserialize, JsonSchema)]
struct ListActionsArgs {
    /// Only list actions in this category, such as "Clips" or "Tempo".
    #[serde(default)]
    category: Option<String>,
}

/// Arguments of `list_cues`.
#[derive(Debug, Deserialize, JsonSchema)]
struct ListCuesArgs {
    /// Only list the cues of the sequence with this ID.
    #[serde(default)]
    sequence: Option<u32>,
}

/// Arguments of `invoke_action`.
#[derive(Debug, Deserialize, JsonSchema)]
struct InvokeActionArgs {
    /// Action ID from list_actions, such as "clip.go".
    id: String,
    /// Arguments by parameter name. Parameters for an object, such as a clip or master, take
    /// its ID, such as {"clip": 5}. Cues are text, such as {"clip": 5, "cue": "1.5"}.
    #[serde(default)]
    arguments: Map<String, Value>,
    /// For absolute actions, such as fader and master levels: the level to set, from 0.0 to 1.0.
    #[serde(default)]
    level: Option<f32>,
    /// For trigger and momentary actions: how to fire it. Defaults to trigger.
    #[serde(default)]
    input: Option<InputArg>,
}

/// Arguments of tools that take a command line.
#[derive(Debug, Deserialize, JsonSchema)]
struct CommandArgs {
    /// Command line text, such as "fixture 1>4 @ 100". Separate statements with `;`; they run
    /// in order and stop at the first that fails.
    command: String,
}

/// Arguments of `command_help`.
#[derive(Debug, Deserialize, JsonSchema)]
struct CommandHelpArgs {
    /// Command typed so far, such as "fixture 1 ". Empty lists the commands.
    #[serde(default)]
    command: String,
}

/// Arguments of `set_attribute`.
#[derive(Debug, Deserialize, JsonSchema)]
struct SetAttributeArgs {
    /// Fixtures in command line syntax, such as "1", "1>4" or "1.2" for an element.
    fixtures: String,
    /// Values in percent by attribute name, such as {"intensity": 100, "red": 50}.
    values: BTreeMap<String, f64>,
}

/// Arguments of `record_cue`.
#[derive(Debug, Deserialize, JsonSchema)]
struct RecordCueArgs {
    /// Cue as sequence.cue, such as "1.2".
    cue: String,
    /// How to treat programming already in the cue. Defaults to replace.
    #[serde(default)]
    mode: Option<StoreMode>,
}

/// Arguments of `get_output`.
#[derive(Debug, Deserialize, JsonSchema)]
struct GetOutputArgs {
    /// Console universe to read.
    universe: u16,
    /// First DMX address to read. Defaults to 1.
    #[serde(default)]
    start: Option<u16>,
    /// How many channels to read. Defaults to 512.
    #[serde(default)]
    count: Option<u16>,
}

/// Arguments of `search_fixture_types`.
#[derive(Debug, Deserialize, JsonSchema)]
struct SearchFixtureTypesArgs {
    /// Words to find in the manufacturer or model, such as "robe spiider".
    query: String,
}

/// Arguments of `patch_fixtures`.
#[derive(Debug, Deserialize, JsonSchema)]
struct PatchFixturesArgs {
    /// Manufacturer, exactly as search_fixture_types gives it.
    make: String,
    /// Model, exactly as search_fixture_types gives it.
    model: String,
    /// DMX mode, exactly as search_fixture_types gives it.
    mode: String,
    /// How many fixtures to add. Defaults to 1.
    #[serde(default)]
    count: Option<u32>,
    /// Fixture ID of the first fixture; the rest follow on. Must be free.
    first_id: u32,
    /// Console universe of the first fixture. Leave out with address to add them unpatched.
    #[serde(default)]
    universe: Option<u16>,
    /// DMX address of the first fixture; the rest follow on, wrapping to the next universe.
    #[serde(default)]
    address: Option<u16>,
    /// Label for the fixtures, numbered when there are several.
    #[serde(default)]
    label: Option<String>,
}

/// One fixture to repatch.
#[derive(Debug, Deserialize, JsonSchema)]
struct FixtureMove {
    /// Fixture ID.
    id: u32,
    /// New console universe.
    universe: u16,
    /// New DMX start address.
    address: u16,
}

/// Arguments of `move_fixtures`.
#[derive(Debug, Deserialize, JsonSchema)]
struct MoveFixturesArgs {
    /// Fixtures and their new addresses, applied together.
    moves: Vec<FixtureMove>,
}

/// Arguments of `remove_fixtures`.
#[derive(Debug, Deserialize, JsonSchema)]
struct RemoveFixturesArgs {
    /// IDs of the fixtures to remove from the show.
    ids: Vec<u32>,
}

/// Arguments of `plan_rig_import`.
#[derive(Debug, Deserialize, JsonSchema)]
struct PlanRigImportArgs {
    /// Absolute path of an .mvr file on the desk's computer.
    path: String,
    /// Import options: numbering ({"type":"FromFile"}, {"type":"Offset","data":{"by":100}} or
    /// {"type":"Sequential","data":{"start":101}}), updateExisting, groups ("Auto", "None",
    /// "HangingPositions", "Layers", "Classes"), scenery, addToUserLibrary, and typeMappings
    /// ([{"spec": "Acme@Wash.gdtf", "make": "...", "model": "...", "mode": "..."}]) to stand
    /// library fixtures in for missing types. Defaults suit most files.
    #[serde(default)]
    options: Option<Value>,
}

/// Arguments of `commit_rig_import`.
#[derive(Debug, Deserialize, JsonSchema)]
struct CommitRigImportArgs {
    /// Plan ID plan_rig_import returned. The import uses the options that plan was made with.
    plan: String,
}

/// Arguments of `get_patch`.
#[derive(Debug, Deserialize, JsonSchema)]
struct GetPatchArgs {
    /// Only list fixtures on this console universe.
    #[serde(default)]
    universe: Option<u16>,
    /// Only list fixtures whose ID matches, or whose name, make or model contains this text.
    #[serde(default)]
    search: Option<String>,
}

/// The desk's MCP tools for one session.
#[derive(Clone)]
pub struct DeskTools {
    bridge: AgentBridge,
    undo_steps: AgentUndoSteps,
    /// The rig this session last read for import, discarded when it reads another so an
    /// agent that previews again and again can't push the operator's import out of the
    /// desk's few kept rigs.
    rig_session: Arc<std::sync::Mutex<Option<String>>>,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl DeskTools {
    /// Creates the tools for one MCP session.
    fn new(bridge: AgentBridge, undo_steps: AgentUndoSteps) -> Self {
        Self {
            bridge,
            undo_steps,
            rig_session: Arc::default(),
            tool_router: Self::tool_router(),
        }
    }

    /// Lists the actions agents may invoke, with their input and parameters.
    #[tool(
        description = "List the actions you can invoke, such as starting clips, setting master levels or tapping tempo. Each has an `input`: trigger (fire once), momentary (press and release) or absolute (set a level)."
    )]
    async fn list_actions(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<ListActionsArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?;
        let actions = self
            .bridge
            .read(move |world| reads::actions(world, args.category.as_deref()))
            .await?;
        Ok(json_result(&json!({ "actions": actions })))
    }

    /// Lists the show's clips.
    #[tool(
        description = "List clips by ID with name, what each plays (with the sequence's ID, for list_cues), and whether it is running and at what level."
    )]
    async fn list_clips(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        self.list(&parts, "clips", lists::clips).await
    }

    /// Lists the show's sequences with their cues.
    #[tool(
        description = "List sequences by ID with their cues in playing order. A cue's ID is written sequence.cue, such as \"1.5\", which is how action arguments take it. Its `step` is its place in the sequence, counting from 1, which differs from its ID when cues are out of order."
    )]
    async fn list_cues(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<ListCuesArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?;
        let sequences = self
            .bridge
            .read(move |world| lists::sequences(world, args.sequence))
            .await?;
        if let (Some(id), true) = (args.sequence, sequences.is_empty()) {
            return Err(format!("Sequence {id} does not exist"));
        }
        Ok(json_result(&json!({ "sequences": sequences })))
    }

    /// Lists the show's masters.
    #[tool(
        description = "List masters by ID with name, kind (intensity or speed) and level in percent."
    )]
    async fn list_masters(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        self.list(&parts, "masters", lists::masters).await
    }

    /// Lists the desk's faders.
    #[tool(
        description = "List faders by ID with the ID of the clip or master each drives. A fader without either is unassigned."
    )]
    async fn list_faders(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        self.list(&parts, "faders", lists::faders).await
    }

    /// Lists the show's macros.
    #[tool(description = "List macros by ID with their names.")]
    async fn list_macros(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        self.list(&parts, "macros", lists::macros).await
    }

    /// Lists the show's timelines.
    #[tool(description = "List timelines by ID with their names.")]
    async fn list_timelines(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        self.list(&parts, "timelines", lists::timelines).await
    }

    /// Invokes one action and reports whether it succeeded.
    #[tool(
        description = "Invoke an action from list_actions. Changes live output at once. Give `level` (0.0 to 1.0) for absolute actions, or `input` (trigger, press, release) for the others. Needs a token that allows changes. Reports the desk's result once the change has run."
    )]
    async fn invoke_action(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<InvokeActionArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require_write()?;
        let input = match (args.level, args.input) {
            (Some(_), Some(_)) => return Err("Give either level or input, not both".into()),
            (Some(level), None) if (0.0..=1.0).contains(&level) => ActionInput::Scalar(level),
            (Some(_), None) => return Err("level must be between 0.0 and 1.0".into()),
            (None, Some(InputArg::Press)) => ActionInput::Press,
            (None, Some(InputArg::Release)) => ActionInput::Release,
            (None, Some(InputArg::Trigger) | None) => ActionInput::Trigger,
        };
        let action = ActionReference::new(args.id.clone(), Value::Object(args.arguments));
        let invoker = grant.clone();
        let invoked = self
            .bridge
            .read(move |world| reads::invoke(world, &invoker, action, input))
            .await??;
        self.finish(&grant, invoked, &format!("Invoked {}", args.id))
            .await
            .map(|payload| json_result(&payload))
    }

    /// Checks a command line without running it.
    #[tool(
        description = "Check a command line without running it. Reports where it stops parsing and what was expected there, or whether agents may run it."
    )]
    async fn check_command(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<CommandArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        let payload = match programming::check_command(&args.command) {
            Ok(()) => {
                let mut payload = json!({ "valid": true });
                if let Err(refusal) = grant.require_write() {
                    payload["refused"] = json!(refusal);
                }
                payload
            }
            Err(error) => json!({ "valid": false, "error": error }),
        };
        Ok(json_result(&payload))
    }

    /// Lists what the command line accepts next.
    #[tool(
        description = "List what the command line accepts after the text typed so far, as the desk's command input suggests it. Use it to learn command syntax."
    )]
    async fn command_help(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<CommandHelpArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?;
        let suggestions = programming::completions(&args.command);
        Ok(json_result(&json!({ "suggestions": suggestions })))
    }

    /// Runs a command line on the desk.
    #[tool(
        description = "Run a command line, as if typed into the desk's command input, and report its result and output. Examples: \"fixture 1>4 @ 100\", \"group 2 red @ 100\", \"store cue 1.2 /merge\", \"clear\". Values are percentages. Needs a token that allows changes."
    )]
    async fn run_command(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<CommandArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        self.run(&grant, args.command).await
    }

    /// Sets attribute values on fixtures in the programmer.
    #[tool(
        description = "Select fixtures and set attribute values in the programmer, in percent. Example: fixtures \"1>4\", values {\"intensity\": 100, \"red\": 50}. Attribute names are the fixture's, as get_programmer and command_help show them. Needs a token that allows changes."
    )]
    async fn set_attribute(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<SetAttributeArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        let command = programming::set_attribute_command(&args.fixtures, &args.values)?;
        self.run(&grant, command).await
    }

    /// Stores the programmer into a cue.
    #[tool(
        description = "Store the programmer into a cue, such as \"1.2\" for cue 2 of sequence 1. Mode replace (default), merge, update or remove decides what happens to programming already in the cue. Needs a token that allows changes."
    )]
    async fn record_cue(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<RecordCueArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        let command = programming::record_cue_command(&args.cue, args.mode)?;
        self.run(&grant, command).await
    }

    /// Reads the programmer's selection and values.
    #[tool(
        description = "Read the programmer: the selected fixtures in order, and the values it holds per fixture as the command line writes them."
    )]
    async fn get_programmer(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?;
        let view = self.bridge.read(programming::programmer).await??;
        Ok(json_result(
            &serde_json::to_value(view).map_err(|error| error.to_string())?,
        ))
    }

    /// Lists stored groups.
    #[tool(
        description = "List groups by ID, with names and how many fixtures each selects. Select one with the command \"group <ID>\"."
    )]
    async fn list_groups(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?;
        let groups = self.bridge.read(programming::groups).await?;
        Ok(json_result(&json!({ "groups": groups })))
    }

    /// Lists Blueprints.
    #[tool(
        description = "List Blueprints (stored reusable values, like palettes or presets on other desks) by ID, with names and the attributes each holds."
    )]
    async fn list_blueprints(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?;
        let blueprints = self
            .bridge
            .read(|world| programming::blueprints(world))
            .await?;
        Ok(json_result(&json!({ "blueprints": blueprints })))
    }

    /// Reads DMX output values on one universe.
    #[tool(
        description = "Read the desk's console DMX values (0 to 255) on one universe, listing only channels above zero. Use get_patch to see which fixtures sit at which addresses."
    )]
    async fn get_output(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<GetOutputArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?;
        let start = args.start.unwrap_or(1);
        let count = args.count.unwrap_or(512);
        let output = self
            .bridge
            .read(move |world| programming::output(world, args.universe, start, count))
            .await??;
        Ok(json_result(&output))
    }

    /// Finds fixture types in the library.
    #[tool(
        description = "Find fixture types in the desk's fixture library by manufacturer or model, with their DMX modes."
    )]
    async fn search_fixture_types(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<SearchFixtureTypesArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?;
        let found = self
            .bridge
            .read(move |world| rig::search_fixture_types(world, &args.query))
            .await??;
        Ok(json_result(&found))
    }

    /// Adds and patches new fixtures.
    #[tool(
        description = "Add fixtures from the library and patch them one after another from a console universe and address. All or nothing: a used fixture ID or overlapping address changes nothing and the error says what is in the way. Needs a token that allows changes."
    )]
    async fn patch_fixtures(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<PatchFixturesArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require_write()?;
        let start = match (args.universe, args.address) {
            (Some(universe), Some(address)) => Some(PatchStart { universe, address }),
            (None, None) => None,
            _ => return Err("Give both universe and address, or neither".into()),
        };
        let planned = self
            .bridge
            .read(move |world| {
                rig::patch_new_fixtures(
                    world,
                    &NewFixtures {
                        make: &args.make,
                        model: &args.model,
                        mode: &args.mode,
                        count: args.count.unwrap_or(1),
                        first_id: args.first_id,
                        start,
                        label: args.label.as_deref(),
                    },
                )
            })
            .await??;
        let report = self
            .change(&grant, "FixtureCommand", &planned.command)
            .await?;
        let mut payload = self
            .patch_payload(&report, "Patched the fixtures", planned.ids)
            .await?;
        payload["fixtures"] = json!(planned.described);
        Ok(json_result(&payload))
    }

    /// Repatches fixtures to new addresses.
    #[tool(
        description = "Repatch fixtures to new console universes and addresses, all together. All or nothing: an overlapping address changes nothing and the error says what is in the way. Needs a token that allows changes."
    )]
    async fn move_fixtures(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<MoveFixturesArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require_write()?;
        let moves: Vec<(u32, PatchStart)> = args
            .moves
            .iter()
            .map(|entry| {
                (
                    entry.id,
                    PatchStart {
                        universe: entry.universe,
                        address: entry.address,
                    },
                )
            })
            .collect();
        let command = self
            .bridge
            .read(move |world| rig::repatch_fixtures(world, &moves))
            .await??;
        let report = self.change(&grant, "FixtureCommand", &command).await?;
        Ok(json_result(
            &self
                .patch_payload(&report, "Repatched the fixtures", Vec::new())
                .await?,
        ))
    }

    /// Removes fixtures from the show.
    #[tool(
        description = "Remove fixtures and their patch from the show, all together. Programming that used them loses them. Needs a token that allows changes."
    )]
    async fn remove_fixtures(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<RemoveFixturesArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require_write()?;
        let command = self
            .bridge
            .read(move |world| rig::remove_fixtures(world, &args.ids))
            .await??;
        let report = self.change(&grant, "FixtureCommand", &command).await?;
        Ok(json_result(
            &self
                .patch_payload(&report, "Removed the fixtures", Vec::new())
                .await?,
        ))
    }

    /// Reads an MVR file and previews importing it.
    #[tool(
        description = "Read an MVR rig file on the desk's computer and preview importing it, without changing the show: how many fixtures it adds or updates, how each fixture type resolves, the groups it makes and any warnings. Fixture types with status Missing need a library fixture before import. Pass the returned plan to commit_rig_import, which imports exactly what this previewed with these options; to change options, call plan_rig_import again and use its new plan. Needs a token that allows changes."
    )]
    async fn plan_rig_import(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<PlanRigImportArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require_write()?;
        let options = args.options.unwrap_or_else(|| json!({}));
        let sessions = self
            .bridge
            .read(|world| world.get_resource::<RigImportSessions>().cloned())
            .await?
            .ok_or("Rig import is unavailable")?;
        let path = std::path::PathBuf::from(args.path);
        let session = tokio::task::spawn_blocking(move || rig::read_rig(&path, &sessions))
            .await
            .map_err(|error| error.to_string())??;
        let session = session.simple().to_string();
        self.keep_rig(&grant, Some(session.clone())).await;
        match self.preview_rig(&grant, &session, options).await? {
            Ok(preview) => Ok(json_result(&rig::summarize_preview(&preview))),
            Err(report) => {
                self.keep_rig(&grant, None).await;
                report_result(&report, "Read the rig")
            }
        }
    }

    /// Imports a previewed MVR file.
    #[tool(
        description = "Import exactly the plan plan_rig_import previewed, with the options it was made with, as one undoable change: add and patch its fixtures, update fixtures already in the show and make its groups. Fails without changing anything when the show changed since the preview (call plan_rig_import again and review the new plan) or when its addresses overlap fixtures already patched (move or remove those first). Needs a token that allows changes."
    )]
    async fn commit_rig_import(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<CommitRigImportArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require_write()?;
        let plan = Uuid::parse_str(args.plan.trim())
            .map_err(|_| format!("{} is not a plan ID from plan_rig_import", args.plan))?;
        let staged = self
            .bridge
            .read(move |world| {
                world
                    .get_resource::<RigImportSessions>()
                    .and_then(|sessions| sessions.staged(plan))
                    .map(|(staged, _)| staged.preview)
            })
            .await?
            .ok_or("That plan is out of date or expired; call plan_rig_import again")?;
        let ids: Vec<(Uuid, u32)> = staged
            .fixtures
            .iter()
            .filter_map(|fixture| fixture.fixture_id.map(|id| (fixture.uid, id)))
            .collect();
        let command = json!({
            "type": "Commit",
            "data": { "plan": plan.simple().to_string() },
        });
        let report = self
            .change_json(&grant, "RigImportCommand", command)
            .await?;
        // Committed or refused, the rig is done: a retry reads the file again and plans anew.
        self.discard_rig(&grant, &staged.session.simple().to_string())
            .await;
        self.keep_rig(&grant, None).await;
        Ok(json_result(
            &self.patch_payload(&report, "Imported the rig", ids).await?,
        ))
    }

    /// Lists patched fixtures with their addresses.
    #[tool(
        description = "List patched fixtures by ID with name, make, model, DMX mode, and console universe and address. Filter by universe or search text."
    )]
    async fn get_patch(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<GetPatchArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?;
        let fixtures = self
            .bridge
            .read(move |world| reads::patch(world, args.universe, args.search.as_deref()))
            .await?;
        Ok(json_result(&json!({ "fixtures": fixtures })))
    }

    /// Undoes the last change if this token's agent made it.
    #[tool(
        description = "Undo your own last change. Refused when the last change on the desk was made by someone else. Needs a token that allows changes."
    )]
    async fn undo(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require_write()?;
        let next = self.bridge.read(|world| reads::next_undo(world)).await?;
        let Some(next) = next else {
            return Err("There is nothing to undo".into());
        };
        if !self.undo_steps.owns(grant.token_id, next) {
            return Err(
                "The last change on the desk was not made by you, so it was left in place".into(),
            );
        }
        let report = self
            .submit(
                &grant,
                "UndoCommand",
                json!({ "type": "UndoStep", "data": { "step": next } }),
            )
            .await?;
        report_result(&report, "Undid the last change")
    }

    /// Redoes the change this token's agent last undid.
    #[tool(
        description = "Redo the change you last undid. Refused when the next redo is someone else's. Needs a token that allows changes."
    )]
    async fn redo(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require_write()?;
        let next = self.bridge.read(|world| reads::next_redo(world)).await?;
        let Some(next) = next else {
            return Err("There is nothing to redo".into());
        };
        if !self.undo_steps.owns(grant.token_id, next) {
            return Err("The next redo is not one of your changes, so it was left alone".into());
        }
        let report = self
            .submit(
                &grant,
                "UndoCommand",
                json!({ "type": "RedoStep", "data": { "step": next } }),
            )
            .await?;
        report_result(&report, "Redid the change")
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for DeskTools {
    /// Names the server and advertises its tools.
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("nightfall", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

impl DeskTools {
    /// Answers a read tool with the rows `read` lists, under `key`.
    async fn list<T>(
        &self,
        parts: &axum::http::request::Parts,
        key: &str,
        read: fn(&World) -> Vec<T>,
    ) -> Result<CallToolResult, String>
    where
        T: Serialize + Send + 'static,
    {
        grant(parts)?;
        let rows = self.bridge.read(move |world| read(world)).await?;
        let mut payload = Map::new();
        payload.insert(key.to_owned(), json!(rows));
        Ok(json_result(&Value::Object(payload)))
    }

    /// Checks and runs a command line as the agent, one statement at a time through the
    /// `desk.eval` action, stopping at the first statement that fails.
    async fn run(&self, grant: &AgentGrant, command: String) -> Result<CallToolResult, String> {
        grant.require_write()?;
        programming::check_command(&command)?;
        let statements: Vec<String> = split_command_statements(&command)
            .into_iter()
            .map(|statement| statement.trim().to_string())
            .collect();
        let mut results = Vec::new();
        for statement in &statements {
            let invoker = grant.clone();
            let action = desk_eval_action(statement.clone());
            let ran = match self
                .bridge
                .read(move |world| reads::invoke(world, &invoker, action, ActionInput::Trigger))
                .await?
            {
                Ok(invoked) => {
                    self.finish(grant, invoked, &format!("Ran `{statement}`"))
                        .await
                }
                Err(error) => Err(error),
            };
            match ran {
                Ok(payload) => results.push(payload),
                Err(error) if results.is_empty() => return Err(error),
                Err(error) => {
                    let ran = match results.len() {
                        1 => "The statement before it ran.".to_string(),
                        count => format!("The {count} statements before it ran."),
                    };
                    return Err(format!("`{statement}` failed: {error}. {ran}"));
                }
            }
        }
        let payload = match <[Value; 1]>::try_from(results) {
            Ok([single]) => single,
            Err(results) => json!({ "results": results }),
        };
        Ok(json_result(&payload))
    }

    /// Waits for an invoked action's command, recording its undo step as the agent's, and
    /// describes the outcome.
    async fn finish(
        &self,
        grant: &AgentGrant,
        invoked: Invoked,
        summary: &str,
    ) -> Result<Value, String> {
        match invoked {
            Invoked::Submitted { pending, undo_id } => {
                if let Some(undo_id) = undo_id {
                    self.undo_steps.record(grant.token_id, undo_id);
                }
                let report = self.bridge.wait(pending).await?;
                report_payload(&report, summary)
            }
            Invoked::Finished {
                summary: what,
                output,
            } => {
                let mut payload = json!({ "result": format!("{summary}: {what}") });
                if let Some(output) = output {
                    payload["output"] = output;
                }
                Ok(payload)
            }
        }
    }

    /// Describes a patch change's report, naming fixtures in a failure by ID rather than
    /// UID. `new` names fixtures the change would have added.
    async fn patch_payload(
        &self,
        report: &CommandReport,
        summary: &str,
        new: Vec<(Uuid, u32)>,
    ) -> Result<Value, String> {
        match report_payload(report, summary) {
            Ok(payload) => Ok(payload),
            Err(error) => Err(self
                .bridge
                .read(move |world| rig::name_fixtures(world, &error, &new))
                .await?),
        }
    }

    /// Submits a typed command that changes the show in its own undo step, recorded as the
    /// agent's.
    async fn change<C: serde::Serialize>(
        &self,
        grant: &AgentGrant,
        module: &str,
        command: &C,
    ) -> Result<CommandReport, String> {
        let command = serde_json::to_value(command).map_err(|error| error.to_string())?;
        self.change_json(grant, module, command).await
    }

    /// Makes `session` the rig this MCP session keeps for import, or keeps none, discarding
    /// the rig it kept before.
    async fn keep_rig(&self, grant: &AgentGrant, session: Option<String>) {
        let previous = {
            let mut kept = self
                .rig_session
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::replace(&mut *kept, session)
        };
        if let Some(previous) = previous {
            self.discard_rig(grant, &previous).await;
        }
    }

    /// Lets go of a read rig file, so agent imports don't crowd out ones open in the desk's
    /// import dialog. Failures are ignored: the desk drops old files on its own.
    async fn discard_rig(&self, grant: &AgentGrant, session: &str) {
        let discard = json!({ "type": "Discard", "data": { "session": session } });
        let _ = self.submit(grant, "RigImportCommand", discard).await;
    }

    /// Previews a read rig file with the given import options, returning the preview or the
    /// failed report.
    async fn preview_rig(
        &self,
        grant: &AgentGrant,
        session: &str,
        options: Value,
    ) -> Result<Result<RigImportPreview, CommandReport>, String> {
        let report = self
            .submit(
                grant,
                "RigImportCommand",
                json!({ "type": "Preview", "data": { "session": session, "options": options } }),
            )
            .await?;
        match &report.outcome {
            CommandOutcome::Succeeded {
                output: Some(output),
            } => serde_json::from_value(output.value.clone())
                .map(Ok)
                .map_err(|error| format!("The desk sent a preview it could not read: {error}")),
            _ => Ok(Err(report)),
        }
    }

    /// Submits a JSON command that changes the show in its own undo step, recorded as the
    /// agent's.
    async fn change_json(
        &self,
        grant: &AgentGrant,
        module: &str,
        command: Value,
    ) -> Result<CommandReport, String> {
        let undo_id = UndoId::new();
        self.undo_steps.record(grant.token_id, undo_id);
        self.bridge
            .submit(module, command, agent_origin(grant), Some(undo_id))
            .await
    }

    /// Submits a command as the agent and returns its report.
    async fn submit(
        &self,
        grant: &AgentGrant,
        module: &str,
        command: Value,
    ) -> Result<CommandReport, String> {
        self.bridge
            .submit(module, command, agent_origin(grant), None)
            .await
    }
}

/// Returns the grant the authorization layer attached to the request.
fn grant(parts: &axum::http::request::Parts) -> Result<AgentGrant, String> {
    parts
        .extensions
        .get::<AgentGrant>()
        .cloned()
        .ok_or_else(|| "The request was not authorized".to_string())
}

/// Names the agent as the source of its commands.
fn agent_origin(grant: &AgentGrant) -> CommandOrigin {
    CommandOrigin::Remote(format!("Agent: {}", grant.name))
}

/// Wraps a JSON payload as compact text plus structured content.
fn json_result(payload: &Value) -> CallToolResult {
    let mut result = CallToolResult::success(vec![ContentBlock::text(payload.to_string())]);
    result.structured_content = Some(payload.clone());
    result
}

/// Turns a command report into a tool result: a summary and any notices on success, the
/// desk's error code and message on failure.
fn report_result(report: &CommandReport, summary: &str) -> Result<CallToolResult, String> {
    report_payload(report, summary).map(|payload| json_result(&payload))
}

/// Describes a command report: a summary and any notices on success, the desk's error code
/// and message on failure.
fn report_payload(report: &CommandReport, summary: &str) -> Result<Value, String> {
    match &report.outcome {
        CommandOutcome::Succeeded { output } => {
            let mut payload = json!({ "result": summary });
            if !report.notices.is_empty() {
                payload["notices"] = json!(report.notices);
            }
            if let Some(output) = output {
                payload["output"] = serde_json::to_value(output).unwrap_or(Value::Null);
            }
            Ok(payload)
        }
        CommandOutcome::Failed(error) => {
            let mut message = format!("{} ({})", error.message, error.code);
            if !report.notices.is_empty() {
                message.push_str(&format!("\nNotices: {}", report.notices.join("; ")));
            }
            Err(message)
        }
    }
}
