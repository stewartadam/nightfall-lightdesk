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

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::MethodRouter;
use bevy_ecs::prelude::World;
use nightfall_actions::{ActionInput, ActionReference};
use nightfall_engine::prelude::*;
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

use crate::access::{AgentGrant, AgentScope, SharedAgentAccess};
use crate::bridge::{AgentBridge, CommandReport};
use crate::lists;
use crate::reads::{self, Invoked};

/// Instructions sent to agents when they connect.
const INSTRUCTIONS: &str = "Drives a Nightfall lighting desk. Changes are live: the desk outputs them to the rig at once. \
Find what to address with list_actions, get_patch and the list tools (list_clips, list_cues, list_masters, list_faders, list_macros, list_timelines) before changing anything. \
Actions are identified by ID and take arguments by parameter name; clips, masters, faders, macros and timelines are given by the ID the desk shows, such as 5. \
Cue IDs are unique within their sequence and written as text, sequence.cue, such as \"1.5\". \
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
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl DeskTools {
    /// Creates the tools for one MCP session.
    fn new(bridge: AgentBridge, undo_steps: AgentUndoSteps) -> Self {
        Self {
            bridge,
            undo_steps,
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

    /// Lists the show's clips.
    #[tool(
        description = "List clips by ID with name, what each plays (with the sequence's ID, for list_cues), and whether it is running and at what level. Needs the read scope."
    )]
    async fn list_clips(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        self.list(&parts, "clips", lists::clips).await
    }

    /// Lists the show's sequences with their cues.
    #[tool(
        description = "List sequences by ID with their cues in playing order. A cue's ID is written sequence.cue, such as \"1.5\", which is how action arguments take it. Its `step` is its place in the sequence, counting from 1, which differs from its ID when cues are out of order. Needs the read scope."
    )]
    async fn list_cues(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
        Parameters(args): Parameters<ListCuesArgs>,
    ) -> Result<CallToolResult, String> {
        grant(&parts)?.require(AgentScope::Read)?;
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
        description = "List masters by ID with name, kind (intensity or speed) and level in percent. Needs the read scope."
    )]
    async fn list_masters(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        self.list(&parts, "masters", lists::masters).await
    }

    /// Lists the desk's faders.
    #[tool(
        description = "List faders by ID with the ID of the clip or master each drives. A fader without either is unassigned. Needs the read scope."
    )]
    async fn list_faders(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        self.list(&parts, "faders", lists::faders).await
    }

    /// Lists the show's macros.
    #[tool(description = "List macros by ID with their names. Needs the read scope.")]
    async fn list_macros(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        self.list(&parts, "macros", lists::macros).await
    }

    /// Lists the show's timelines.
    #[tool(description = "List timelines by ID with their names. Needs the read scope.")]
    async fn list_timelines(
        &self,
        Extension(parts): Extension<axum::http::request::Parts>,
    ) -> Result<CallToolResult, String> {
        self.list(&parts, "timelines", lists::timelines).await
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
            .read(move |world| reads::invoke(world, &invoker, action, input))
            .await??;
        match invoked {
            Invoked::Submitted { pending, undo_id } => {
                if let Some(undo_id) = undo_id {
                    self.undo_steps.record(grant.token_id, undo_id);
                }
                let report = self.bridge.wait(pending).await?;
                report_result(&report, &format!("Invoked {}", args.id))
            }
            Invoked::Finished { summary, output } => {
                let mut payload = json!({ "result": format!("Invoked {}: {summary}", args.id) });
                if let Some(output) = output {
                    payload["output"] = output;
                }
                Ok(json_result(&payload))
            }
        }
    }

    /// Lists patched fixtures with their addresses.
    #[tool(
        description = "List patched fixtures by ID with name, make, model, DMX mode, and console universe and address. Filter by universe or search text. Needs the read scope."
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
        grant(parts)?.require(AgentScope::Read)?;
        let rows = self.bridge.read(move |world| read(world)).await?;
        let mut payload = Map::new();
        payload.insert(key.to_owned(), json!(rows));
        Ok(json_result(&Value::Object(payload)))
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
    match &report.outcome {
        CommandOutcome::Succeeded { output } => {
            let mut payload = json!({ "result": summary });
            if !report.notices.is_empty() {
                payload["notices"] = json!(report.notices);
            }
            if let Some(output) = output {
                payload["output"] = serde_json::to_value(output).unwrap_or(Value::Null);
            }
            Ok(json_result(&payload))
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
