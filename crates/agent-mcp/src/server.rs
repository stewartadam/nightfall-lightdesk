// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The MCP endpoint and its tools.
//!
//! Every request must carry a valid agent token; the token's scopes decide which tools work.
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
use nightfall_actions::{
    ActionInput, ActionParameterKind, ActionReference, ControlBehavior, desk_eval_action,
};
use nightfall_cmd_parse::split_command_statements;
use nightfall_engine::prelude::*;
use nightfall_input_midi::prelude::{MidiCommand, MidiLedValues, MidiMapping};
use nightfall_input_osc::prelude::{OscCommand, OscMapping};
use nightfall_mvr_import::prelude::{RigImportPreview, RigImportSessions};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::access::{AgentGrant, AgentScope, SharedAgentAccess};
use crate::bridge::{AgentBridge, CommandReport};
use crate::mappings::{self, LearnKind};
use crate::programming::{self, StoreMode};
use crate::reads::{self, Invoked};
use crate::rig::{self, NewFixtures, PatchStart};

/// How often learn_control checks for a touched control.
const LEARN_POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// Instructions sent to agents when they connect.
const INSTRUCTIONS: &str = "Drives a Nightfall lighting desk. Changes are live: the desk outputs them to the rig at once. \
Find what to address with list_actions, list_action_targets and get_patch before changing anything. \
Actions are identified by ID and take arguments by parameter name; object arguments take the `value` list_action_targets returns. \
Program with the command line: check_command first, then run_command. set_attribute and record_cue build common commands for you. \
Read the programmer with get_programmer. \
Set up the rig with search_fixture_types and patch_fixtures, or import an MVR file with plan_rig_import then commit_rig_import. \
Map MIDI and OSC controls with learn_control, then set_midi_mapping or set_osc_mapping. learn_control only reports touches made while it waits, so ask the operator to touch the control in a few seconds, then call it. \
When you already know a controller's notes, CCs or OSC addresses, map them all at once with set_mappings, using a device from list_mappings. \
Use undo to revert your own last change.";

/// Builds the route that serves the MCP endpoint, checking each request's token first.
pub fn route(bridge: AgentBridge, access: SharedAgentAccess) -> MethodRouter {
    let undo_steps = AgentUndoSteps::default();
    let learning = Arc::new(tokio::sync::Mutex::new(()));
    let config = StreamableHttpServerConfig::default().disable_allowed_hosts();
    let service = StreamableHttpService::new(
        move || {
            Ok(DeskTools::new(
                bridge.clone(),
                undo_steps.clone(),
                learning.clone(),
            ))
        },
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

/// Object kinds that action arguments address, as agents name them.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum TargetKind {
    Clip,
    Master,
    Fader,
    Timeline,
    Cue,
    Macro,
}

impl From<TargetKind> for ActionParameterKind {
    /// Maps the agent's name for a kind onto the action framework's kind.
    fn from(kind: TargetKind) -> Self {
        match kind {
            TargetKind::Clip => Self::Clip,
            TargetKind::Master => Self::Master,
            TargetKind::Fader => Self::Fader,
            TargetKind::Timeline => Self::Timeline,
            TargetKind::Cue => Self::Cue,
            TargetKind::Macro => Self::Macro,
        }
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

/// Arguments of `list_action_targets`.
#[derive(Debug, Deserialize, JsonSchema)]
struct ListTargetsArgs {
    /// Kind of object to list, as a parameter's `kind` in list_actions names it.
    kind: TargetKind,
}

/// Arguments of `invoke_action`.
#[derive(Debug, Deserialize, JsonSchema)]
struct InvokeActionArgs {
    /// Action ID from list_actions, such as "clip.go".
    id: String,
    /// Arguments by parameter name. Object parameters take the `value` from list_action_targets.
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
    /// Fixture number of the first fixture; the rest follow on. Must be free.
    first_number: u32,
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
    /// Fixture number.
    number: u32,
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
    /// Numbers of the fixtures to remove from the show.
    numbers: Vec<u32>,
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
    /// Session plan_rig_import returned.
    session: String,
    /// The same options given to plan_rig_import.
    #[serde(default)]
    options: Option<Value>,
}

/// Arguments of `get_patch`.
#[derive(Debug, Deserialize, JsonSchema)]
struct GetPatchArgs {
    /// Only list fixtures on this console universe.
    #[serde(default)]
    universe: Option<u16>,
    /// Only list fixtures whose number matches, or whose name, make or model contains this text.
    #[serde(default)]
    search: Option<String>,
}

/// How a mapped control's presses and releases fire its action.
#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum BehaviorArg {
    /// Fire on press; faders and knobs set levels directly.
    #[default]
    Press,
    /// Fire on release.
    Release,
    /// Fire on press and undo it on release, for actions that have a release.
    Hold,
    /// Push a level action to full while pressed and restore it on release.
    Flash,
}

impl From<BehaviorArg> for ControlBehavior {
    /// Converts the tool's behavior name to the desk's.
    fn from(behavior: BehaviorArg) -> Self {
        match behavior {
            BehaviorArg::Press => Self::Press,
            BehaviorArg::Release => Self::Release,
            BehaviorArg::Hold => Self::Hold,
            BehaviorArg::Flash => Self::Flash,
        }
    }
}

/// The action a mapping fires.
#[derive(Debug, Deserialize, JsonSchema)]
struct MappedActionArg {
    /// Action ID from list_actions, such as "clip.go".
    id: String,
    /// Arguments by parameter name. Object parameters take the `value` from list_action_targets.
    #[serde(default)]
    arguments: Map<String, Value>,
}

impl MappedActionArg {
    /// Converts the argument to the reference a mapping stores.
    fn reference(self) -> ActionReference {
        ActionReference::new(self.id, Value::Object(self.arguments))
    }
}

/// Arguments of `set_midi_mapping`.
#[derive(Debug, Deserialize, JsonSchema)]
struct SetMidiMappingArgs {
    /// ID of the mapping to change; omit to add one. Mapping a control replaces its mappings
    /// that fire on the same press or release.
    #[serde(default)]
    id: Option<String>,
    /// MIDI device ID, from learn_control or list_mappings.
    device: String,
    /// The control, as learn_control reports it, such as
    /// {"type": "Note", "data": {"channel": 0, "note": 36}}.
    source: Value,
    /// How presses and releases fire the action. Defaults to press.
    #[serde(default)]
    behavior: BehaviorArg,
    /// Action the control fires.
    action: MappedActionArg,
}

/// Arguments of `set_osc_mapping`.
#[derive(Debug, Deserialize, JsonSchema)]
struct SetOscMappingArgs {
    /// ID of the mapping to change; omit to add one.
    #[serde(default)]
    id: Option<String>,
    /// OSC address the control sends, such as "/1/fader1".
    address: String,
    /// Only match messages from this sender (`ip:port`); omit to match any sender.
    #[serde(default)]
    sender: Option<String>,
    /// Only match messages whose argument at `arg_index` equals this value; for a button, the
    /// value it sends when pressed.
    #[serde(default)]
    arg_value: Option<String>,
    /// Argument the mapping reads, counting from 0. Give it (usually 0) for faders, knobs
    /// and buttons that send a value, such as 1 when pressed and 0 when released. Leave it
    /// out for messages without arguments, which fire the action each time they arrive. With
    /// arg_value, the argument the value filter reads, the first by default.
    #[serde(default)]
    arg_index: Option<u8>,
    /// Value a button sends when released, so presses and releases both register.
    #[serde(default)]
    release_value: Option<String>,
    /// Values the control sends at the bottom and top of its travel, when not 0 to 1 or a
    /// percent, such as {"min": 0, "max": 127}.
    #[serde(default)]
    range: Option<Value>,
    /// How presses and releases fire the action. Defaults to press.
    #[serde(default)]
    behavior: BehaviorArg,
    /// Action the control fires.
    action: MappedActionArg,
}

impl SetMidiMappingArgs {
    /// Builds the mapping the arguments describe, with a new ID unless one is given.
    fn into_mapping(self) -> Result<MidiMapping, String> {
        let source = serde_json::from_value(self.source).map_err(|error| {
            format!("source is not a MIDI control as learn_control reports it: {error}")
        })?;
        mappings::midi_mapping(
            self.id.as_deref(),
            &self.device,
            source,
            self.behavior.into(),
            self.action.reference(),
        )
    }
}

impl SetOscMappingArgs {
    /// Builds the mapping the arguments describe, with a new ID unless one is given.
    fn into_mapping(self) -> Result<OscMapping, String> {
        let range = self
            .range
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| format!("range needs numbers min and max: {error}"))?;
        Ok(OscMapping {
            id: self
                .id
                .as_deref()
                .map(mappings::parse_id)
                .transpose()?
                .unwrap_or_else(Uuid::new_v4),
            source: self.sender,
            address: self.address,
            arg_index: self.arg_index,
            arg_value: self.arg_value,
            release_value: self.release_value,
            range,
            behavior: self.behavior.into(),
            action: self.action.reference(),
        })
    }
}

/// Most mappings one `set_mappings` call takes, enough for several large controllers.
const MAX_BATCH_MAPPINGS: usize = 512;

/// Arguments of `set_mappings`.
#[derive(Debug, Deserialize, JsonSchema)]
struct SetMappingsArgs {
    /// MIDI mappings to add or change, each as set_midi_mapping takes it.
    #[serde(default)]
    midi: Vec<SetMidiMappingArgs>,
    /// OSC mappings to add or change, each as set_osc_mapping takes it.
    #[serde(default)]
    osc: Vec<SetOscMappingArgs>,
}

/// Arguments of `delete_mapping`.
#[derive(Debug, Deserialize, JsonSchema)]
struct DeleteMappingArgs {
    /// Mapping ID from list_mappings.
    id: String,
}

/// Which controllers learn_control listens to.
#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum LearnKindArg {
    /// MIDI or OSC.
    #[default]
    Any,
    /// MIDI only.
    Midi,
    /// OSC only.
    Osc,
}

/// Arguments of `learn_control`.
#[derive(Debug, Deserialize, JsonSchema)]
struct LearnControlArgs {
    /// Which controllers to listen to. Defaults to any.
    #[serde(default)]
    kind: LearnKindArg,
    /// How long to wait for a touch, in seconds: 1 to 60, 20 by default.
    #[serde(default)]
    timeout_seconds: Option<u64>,
}

/// The desk's MCP tools for one session.
#[derive(Clone)]
pub struct DeskTools {
    bridge: AgentBridge,
    undo_steps: AgentUndoSteps,
    /// Held while an agent waits for a control, since the desk learns one at a time.
    learning: Arc<tokio::sync::Mutex<()>>,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl DeskTools {
    /// Creates the tools for one MCP session.
    fn new(
        bridge: AgentBridge,
        undo_steps: AgentUndoSteps,
        learning: Arc<tokio::sync::Mutex<()>>,
    ) -> Self {
        Self {
            bridge,
            undo_steps,
            learning,
            tool_router: Self::tool_router(),
        }
    }

    /// Lists the actions agents may invoke, with their input and parameters.
    #[tool(
        description = "List the actions you can invoke, such as starting clips, setting master levels or tapping tempo. Each has an `input`: trigger (fire once), momentary (press and release) or absolute (set a level). Needs the read scope."
    )]
    async fn list_actions(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<ListActionsArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?.require(AgentScope::Read)?;
        let actions = self
            .bridge
            .read(move |world| reads::actions(world, args.category.as_deref()))
            .await?;
        Ok(json_result(&json!({ "actions": actions })))
    }

    /// Lists the objects an action argument of one kind can address.
    #[tool(
        description = "List the clips, masters, faders, timelines, cues or macros that action arguments of that kind can address, with their numbers and names. Pass an object's `value` as the argument. Needs the read scope."
    )]
    async fn list_action_targets(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<ListTargetsArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?.require(AgentScope::Read)?;
        let kind = ActionParameterKind::from(args.kind);
        let targets = self
            .bridge
            .read(move |world| reads::action_targets(world, &kind))
            .await?
            .ok_or("The desk cannot list objects of that kind")?;
        Ok(json_result(&json!({ "targets": targets })))
    }

    /// Invokes one action and reports whether it succeeded.
    #[tool(
        description = "Invoke an action from list_actions. Changes live output at once. Give `level` (0.0 to 1.0) for absolute actions, or `input` (trigger, press, release) for the others. Needs the scopes list_actions shows for the action. Reports the desk's result once the change has run."
    )]
    async fn invoke_action(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<InvokeActionArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        require_write(&grant)?;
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
            .read(move |world| reads::invoke(world, &invoker, action, input, None))
            .await??;
        self.finish(&grant, invoked, &format!("Invoked {}", args.id))
            .await
            .map(|payload| json_result(&payload))
    }

    /// Checks a command line without running it.
    #[tool(
        description = "Check a command line without running it. Reports where it stops parsing and what was expected there, or the scopes running it needs. Needs the read scope."
    )]
    async fn check_command(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<CommandArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require(AgentScope::Read)?;
        let text = args.command;
        let checked = self
            .bridge
            .read(move |world| programming::command_scopes(&text, &programming::show_macros(world)))
            .await?;
        let payload = match checked {
            Ok(scopes) => {
                let mut payload = json!({
                    "valid": true,
                    "scopes": scopes.iter().map(|scope| scope.label()).collect::<Vec<_>>(),
                });
                if let Err(missing) = grant.require_all(&scopes) {
                    payload["refused"] = json!(missing);
                }
                payload
            }
            Err(error) => json!({ "valid": false, "error": error }),
        };
        Ok(json_result(&payload))
    }

    /// Lists what the command line accepts next.
    #[tool(
        description = "List what the command line accepts after the text typed so far, as the desk's command input suggests it. Use it to learn command syntax. Needs the read scope."
    )]
    async fn command_help(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<CommandHelpArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?.require(AgentScope::Read)?;
        let suggestions = programming::completions(&args.command);
        Ok(json_result(&json!({ "suggestions": suggestions })))
    }

    /// Runs a command line on the desk.
    #[tool(
        description = "Run a command line, as if typed into the desk's command input, and report its result and output. Examples: \"fixture 1>4 @ 100\", \"group 2 red @ 100\", \"store cue 1.2 /merge\", \"clear\". Values are percentages. Needs the program scope, plus control for playback and patch for patching commands."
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
        description = "Select fixtures and set attribute values in the programmer, in percent. Example: fixtures \"1>4\", values {\"intensity\": 100, \"red\": 50}. Attribute names are the fixture's, as get_programmer and command_help show them. Needs the program scope."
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
        description = "Store the programmer into a cue, such as \"1.2\" for cue 2 of sequence 1. Mode replace (default), merge, update or remove decides what happens to programming already in the cue. Needs the program scope."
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
        description = "Read the programmer: the selected fixtures in order, and the values it holds per fixture as the command line writes them. Needs the read scope."
    )]
    async fn get_programmer(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?.require(AgentScope::Read)?;
        let view = self.bridge.read(programming::programmer).await??;
        Ok(json_result(
            &serde_json::to_value(view).map_err(|error| error.to_string())?,
        ))
    }

    /// Lists stored groups.
    #[tool(
        description = "List groups by number, with names and how many fixtures each selects. Select one with the command \"group <number>\". Needs the read scope."
    )]
    async fn list_groups(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?.require(AgentScope::Read)?;
        let groups = self.bridge.read(programming::groups).await?;
        Ok(json_result(&json!({ "groups": groups })))
    }

    /// Lists Blueprints.
    #[tool(
        description = "List Blueprints (stored reusable values, like palettes or presets on other desks) by number, with names and the attributes each holds. Needs the read scope."
    )]
    async fn list_blueprints(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?.require(AgentScope::Read)?;
        let blueprints = self
            .bridge
            .read(|world| programming::blueprints(world))
            .await?;
        Ok(json_result(&json!({ "blueprints": blueprints })))
    }

    /// Reads DMX output values on one universe.
    #[tool(
        description = "Read the desk's console DMX values (0 to 255) on one universe, listing only channels above zero. Use get_patch to see which fixtures sit at which addresses. Needs the read scope."
    )]
    async fn get_output(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<GetOutputArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?.require(AgentScope::Read)?;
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
        description = "Find fixture types in the desk's fixture library by manufacturer or model, with their DMX modes. Needs the read scope."
    )]
    async fn search_fixture_types(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<SearchFixtureTypesArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?.require(AgentScope::Read)?;
        let found = self
            .bridge
            .read(move |world| rig::search_fixture_types(world, &args.query))
            .await??;
        Ok(json_result(&found))
    }

    /// Adds and patches new fixtures.
    #[tool(
        description = "Add fixtures from the library and patch them one after another from a console universe and address. All or nothing: a used fixture number or overlapping address changes nothing and the error says what is in the way. Needs the patch scope."
    )]
    async fn patch_fixtures(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<PatchFixturesArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require(AgentScope::Patch)?;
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
                        first_number: args.first_number,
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
            .patch_payload(&report, "Patched the fixtures", planned.numbers)
            .await?;
        payload["fixtures"] = json!(planned.described);
        Ok(json_result(&payload))
    }

    /// Repatches fixtures to new addresses.
    #[tool(
        description = "Repatch fixtures to new console universes and addresses, all together. All or nothing: an overlapping address changes nothing and the error says what is in the way. Needs the patch scope."
    )]
    async fn move_fixtures(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<MoveFixturesArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require(AgentScope::Patch)?;
        let moves: Vec<(u32, PatchStart)> = args
            .moves
            .iter()
            .map(|entry| {
                (
                    entry.number,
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
        description = "Remove fixtures and their patch from the show, all together. Programming that used them loses them. Needs the patch scope."
    )]
    async fn remove_fixtures(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<RemoveFixturesArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require(AgentScope::Patch)?;
        let command = self
            .bridge
            .read(move |world| rig::remove_fixtures(world, &args.numbers))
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
        description = "Read an MVR rig file on the desk's computer and preview importing it, without changing the show: how many fixtures it adds or updates, how each fixture type resolves, the groups it makes and any warnings. Fixture types with status Missing need a library fixture before import. Pass the returned session to commit_rig_import. Needs the patch scope."
    )]
    async fn plan_rig_import(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<PlanRigImportArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require(AgentScope::Patch)?;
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
        match self.preview_rig(&grant, &session, options).await? {
            Ok(preview) => Ok(json_result(&rig::summarize_preview(&preview))),
            Err(report) => {
                self.discard_rig(&grant, &session).await;
                report_result(&report, "Read the rig")
            }
        }
    }

    /// Imports a previewed MVR file.
    #[tool(
        description = "Import the rig plan_rig_import previewed, as one undoable change: add and patch its fixtures, update fixtures already in the show and make its groups. Fails without changing anything if its addresses overlap fixtures already patched: move or remove those first. Needs the patch scope."
    )]
    async fn commit_rig_import(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<CommitRigImportArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require(AgentScope::Patch)?;
        let options = args.options.unwrap_or_else(|| json!({}));
        let preview = match self
            .preview_rig(&grant, &args.session, options.clone())
            .await?
        {
            Ok(preview) => preview,
            Err(report) => return report_result(&report, "Read the rig"),
        };
        let numbers: Vec<(Uuid, u32)> = preview
            .fixtures
            .iter()
            .filter_map(|fixture| fixture.fixture_id.map(|number| (fixture.uid, number)))
            .collect();
        let command = json!({
            "type": "Commit",
            "data": { "session": args.session, "options": options },
        });
        let report = self
            .change_json(&grant, "RigImportCommand", command)
            .await?;
        if matches!(report.outcome, CommandOutcome::Succeeded { .. }) {
            self.discard_rig(&grant, &args.session).await;
        }
        Ok(json_result(
            &self
                .patch_payload(&report, "Imported the rig", numbers)
                .await?,
        ))
    }

    /// Lists MIDI and OSC controller mappings.
    #[tool(
        description = "List MIDI devices and every MIDI and OSC controller mapping: the control, how it fires, its action, and a `problem` when the mapping can't work, such as a deleted target. Needs the read scope."
    )]
    async fn list_mappings(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?.require(AgentScope::Read)?;
        let mappings = self
            .bridge
            .read(|world| mappings::list_mappings(world))
            .await?;
        Ok(json_result(&mappings))
    }

    /// Waits for the operator to touch a MIDI or OSC control.
    #[tool(
        description = "Wait for the operator to touch a MIDI or OSC control, and report it in the form set_midi_mapping or set_osc_mapping takes. It only reports touches made while it waits, so ask the operator to press, move or turn the control in a few seconds, then call it. Mapped controls don't fire their actions while waiting. Needs the patch scope."
    )]
    async fn learn_control(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<LearnControlArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?.require(AgentScope::Patch)?;
        let timeout = args.timeout_seconds.unwrap_or(20);
        if !(1..=60).contains(&timeout) {
            return Err("timeout_seconds must be from 1 to 60".into());
        }
        let _learning = self
            .learning
            .try_lock()
            .map_err(|_| "Another agent is already waiting for a control")?;
        let kind = match args.kind {
            LearnKindArg::Any => LearnKind::Any,
            LearnKindArg::Midi => LearnKind::Midi,
            LearnKindArg::Osc => LearnKind::Osc,
        };
        let since = self.bridge.read(mappings::hold_learning).await?;
        let _stop = StopLearning(self.bridge.clone());
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout);
        let touched = loop {
            tokio::time::sleep(LEARN_POLL).await;
            let touched = self
                .bridge
                .read(move |world| {
                    mappings::hold_learning(world);
                    mappings::touched_control(world, since, kind)
                })
                .await;
            match touched {
                Ok(Some(touched)) => break Ok(touched),
                Ok(None) if tokio::time::Instant::now() < deadline => {}
                Ok(None) => {
                    break Err(format!(
                        "No control was touched before the wait ran out ({timeout} s)"
                    ));
                }
                Err(error) => break Err(error),
            }
        };
        touched.map(|touched| json_result(&touched))
    }

    /// Maps a MIDI control to an action.
    #[tool(
        description = "Map a MIDI control to an action, or change a mapping, as one undoable change. Take device and source from learn_control or list_mappings. Needs the patch scope and the scopes the action needs."
    )]
    async fn set_midi_mapping(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<SetMidiMappingArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require(AgentScope::Patch)?;
        let replaces = args.id.clone();
        let mut mapping = args.into_mapping()?;
        if let Some(led) = self
            .check_mapping(&grant, &mapping.action, replaces.as_deref(), "midi")
            .await?
        {
            mapping.led = led;
        }
        let id = mapping.id.simple().to_string();
        let report = self
            .change(&grant, "MidiCommand", &MidiCommand::UpsertMapping(mapping))
            .await?;
        mapping_result(&report, id)
    }

    /// Maps an OSC control to an action.
    #[tool(
        description = "Map an OSC address to an action, or change a mapping, as one undoable change. Take the address and sender from learn_control, and give arg_index 0 when it reported args. For buttons that send one value when pressed and another when released, give arg_value and release_value. Needs the patch scope and the scopes the action needs."
    )]
    async fn set_osc_mapping(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<SetOscMappingArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require(AgentScope::Patch)?;
        let replaces = args.id.clone();
        let mapping = args.into_mapping()?;
        self.check_mapping(&grant, &mapping.action, replaces.as_deref(), "osc")
            .await?;
        let id = mapping.id.simple().to_string();
        let report = self
            .change(
                &grant,
                "OscCommand",
                &OscCommand::UpsertMapping(Box::new(mapping)),
            )
            .await?;
        mapping_result(&report, id)
    }

    /// Adds or changes many MIDI and OSC mappings as one undoable change.
    #[tool(
        description = "Add or change many MIDI and OSC mappings as one undoable change, such as every pad and fader of a controller whose notes and CCs you know. Each entry takes the same fields as set_midi_mapping or set_osc_mapping. Every mapping is checked before any is saved: if one is wrong, nothing is saved and the error names it as midi[i] or osc[i]. Two entries may not map the same control. MIDI devices come from list_mappings, which includes connected controllers that aren't saved yet. Needs the patch scope and the scopes each action needs."
    )]
    async fn set_mappings(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<SetMappingsArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require(AgentScope::Patch)?;
        let total = args.midi.len() + args.osc.len();
        if total == 0 {
            return Err("Give at least one MIDI or OSC mapping".into());
        }
        if total > MAX_BATCH_MAPPINGS {
            return Err(format!(
                "A batch takes at most {MAX_BATCH_MAPPINGS} mappings; split it into several calls"
            ));
        }
        let mut changes = mappings::BatchChanges::default();
        let mut midi = Vec::with_capacity(args.midi.len());
        for (index, entry) in args.midi.into_iter().enumerate() {
            if entry.id.is_some() {
                changes.midi.push(index);
            }
            midi.push(
                entry
                    .into_mapping()
                    .map_err(|error| format!("midi[{index}]: {error}"))?,
            );
        }
        let mut osc = Vec::with_capacity(args.osc.len());
        for (index, entry) in args.osc.into_iter().enumerate() {
            if entry.id.is_some() {
                changes.osc.push(index);
            }
            osc.push(
                entry
                    .into_mapping()
                    .map_err(|error| format!("osc[{index}]: {error}"))?,
            );
        }

        let checker = grant.clone();
        let (midi, osc) = self
            .bridge
            .read(move |world| {
                mappings::check_batch(world, &mut midi, &osc, &changes, |action| {
                    reads::check_mapping_scopes(world, &checker, action)
                })
                .map(|()| (midi, osc))
            })
            .await??;

        // Every mapping joins one undo step, so a single undo takes back the whole batch.
        let undo_id = UndoId::new();
        self.undo_steps.record(grant.token_id, undo_id);
        let commands = midi
            .into_iter()
            .map(|mapping| {
                (
                    mapping.id,
                    "MidiCommand",
                    serde_json::to_value(MidiCommand::UpsertMapping(mapping)),
                )
            })
            .chain(osc.into_iter().map(|mapping| {
                (
                    mapping.id,
                    "OscCommand",
                    serde_json::to_value(OscCommand::UpsertMapping(Box::new(mapping))),
                )
            }));
        let mut ids = Vec::with_capacity(total);
        let mut replaced = 0;
        for (saved, (id, module, command)) in commands.enumerate() {
            let command = command.map_err(|error| error.to_string())?;
            let report = self
                .bridge
                .submit(module, command, agent_origin(&grant), Some(undo_id))
                .await?;
            if let Err(error) = report_payload(&report, "") {
                return Err(format!(
                    "Saved {saved} of {total} mappings before one failed: {error}. Call undo to take back the ones saved."
                ));
            }
            replaced += replaced_count(&report);
            ids.push(id.simple().to_string());
        }
        let mut payload = json!({
            "result": format!("Mapped {total} control(s) as one undoable change"),
            "ids": ids,
        });
        if replaced > 0 {
            payload["replaced"] = json!(format!(
                "Replaced {replaced} existing mapping(s) on the same controls"
            ));
        }
        Ok(json_result(&payload))
    }

    /// Deletes a MIDI or OSC mapping.
    #[tool(
        description = "Delete a MIDI or OSC mapping by the ID list_mappings shows, as one undoable change. Needs the patch scope."
    )]
    async fn delete_mapping(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<DeleteMappingArgs>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        grant.require(AgentScope::Patch)?;
        let id = mappings::parse_id(&args.id)?;
        let kind = self
            .bridge
            .read(move |world| mappings::mapping_kind(world, id))
            .await??;
        let report = if kind == "midi" {
            self.change(&grant, "MidiCommand", &MidiCommand::DeleteMapping(id))
                .await?
        } else {
            self.change(&grant, "OscCommand", &OscCommand::DeleteMapping(id))
                .await?
        };
        report_result(&report, "Deleted the mapping")
    }

    /// Lists patched fixtures with their addresses.
    #[tool(
        description = "List patched fixtures by number with name, make, model, DMX mode, and console universe and address. Filter by universe or search text. Needs the read scope."
    )]
    async fn get_patch(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<GetPatchArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?.require(AgentScope::Read)?;
        let fixtures = self
            .bridge
            .read(move |world| reads::patch(world, args.universe, args.search.as_deref()))
            .await?;
        Ok(json_result(&json!({ "fixtures": fixtures })))
    }

    /// Undoes the last change if this token's agent made it.
    #[tool(
        description = "Undo your own last change. Refused when the last change on the desk was made by someone else. Needs a write scope (control, program or patch)."
    )]
    async fn undo(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        require_write(&grant)?;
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
        description = "Redo the change you last undid. Refused when the next redo is someone else's. Needs a write scope (control, program or patch)."
    )]
    async fn redo(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        let grant = grant(&parts)?;
        require_write(&grant)?;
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
    /// Checks and runs a command line as the agent, one statement at a time through the
    /// `desk.eval` action, stopping at the first statement that fails.
    async fn run(&self, grant: &AgentGrant, command: String) -> Result<CallToolResult, String> {
        let text = command.clone();
        let scopes = self
            .bridge
            .read(move |world| programming::command_scopes(&text, &programming::show_macros(world)))
            .await??;
        grant.require_all(&scopes)?;
        let statements: Vec<String> = split_command_statements(&command)
            .into_iter()
            .map(|statement| statement.trim().to_string())
            .collect();
        let mut results = Vec::new();
        for statement in &statements {
            let invoker = grant.clone();
            let needed = scopes.clone();
            let action = desk_eval_action(statement.clone());
            let ran = match self
                .bridge
                .read(move |world| {
                    reads::invoke(world, &invoker, action, ActionInput::Trigger, Some(&needed))
                })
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

    /// Describes a patch change's report, naming fixtures in a failure by number rather than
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

    /// Checks that the agent may map a control to `action`, and that the mapping it changes,
    /// if any, is a `kind` mapping. Returns the LED values of the MIDI mapping it changes, so
    /// changing a mapping keeps the feedback the operator set up.
    async fn check_mapping(
        &self,
        grant: &AgentGrant,
        action: &ActionReference,
        replaces: Option<&str>,
        kind: &'static str,
    ) -> Result<Option<MidiLedValues>, String> {
        let replaces = replaces.map(mappings::parse_id).transpose()?;
        let checker = grant.clone();
        let action = action.clone();
        self.bridge
            .read(move |world| {
                reads::check_mapping_scopes(world, &checker, &action)?;
                let Some(id) = replaces else {
                    return Ok(None);
                };
                if mappings::mapping_kind(world, id)? != kind {
                    return Err(format!("Mapping {} is not a {kind} mapping", id.simple()));
                }
                Ok(mappings::midi_led(world, id))
            })
            .await?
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

/// Leaves controller mapping mode when learn_control ends for any reason, including the
/// agent cancelling the request, so controllers don't stay paused until the lease lapses.
struct StopLearning(AgentBridge);

impl Drop for StopLearning {
    /// Asks the engine to leave mapping mode, without waiting for it.
    fn drop(&mut self) {
        let bridge = self.0.clone();
        tokio::spawn(async move {
            if let Err(error) = bridge.read(mappings::stop_learning).await {
                tracing::warn!(%error, "agent_learn_stop_failed");
            }
        });
    }
}

/// Describes a mapping change's report, naming the stored mapping and any it replaced.
fn mapping_result(report: &CommandReport, id: String) -> Result<CallToolResult, String> {
    let mut payload = report_payload(report, "Mapped the control")?;
    let replaced = replaced_count(report);
    if let Some(payload) = payload.as_object_mut() {
        payload.remove("output");
    }
    payload["id"] = json!(id);
    if replaced > 0 {
        payload["replaced"] = json!(format!(
            "Replaced {replaced} mapping(s) on the same control"
        ));
    }
    Ok(json_result(&payload))
}

/// Counts the mappings a successful mapping change displaced from the same control.
fn replaced_count(report: &CommandReport) -> usize {
    match &report.outcome {
        CommandOutcome::Succeeded {
            output: Some(output),
        } => output
            .value
            .get("replaced")
            .and_then(Value::as_array)
            .map_or(0, Vec::len),
        _ => 0,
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

/// Fails unless the grant allows some kind of change.
fn require_write(grant: &AgentGrant) -> Result<(), String> {
    if [AgentScope::Control, AgentScope::Program, AgentScope::Patch]
        .iter()
        .any(|scope| grant.scopes.contains(scope))
    {
        return Ok(());
    }
    grant.require(AgentScope::Control)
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
