// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The MCP server agents use to see and manage worktree services. It runs
//! inside the dashboard and is served over Streamable HTTP at `/mcp`, so tools
//! act on the dashboard's state directly instead of polling its API.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::dashboard::{Action, Dashboard, WorktreeState, same_path};
use crate::services::{self, Service};
use crate::status::{self, Startup};

/// How often a manage call re-checks starting services.
const STARTUP_POLL: Duration = Duration::from_millis(500);

/// Builds the router serving the MCP endpoint at `/mcp`.
/// The dashboard's request guard already checks `Host` on every route, and
/// rmcp's own loopback-only check would refuse hosts the user allowed.
pub fn router(dashboard: Arc<Dashboard>) -> Router {
    let config = StreamableHttpServerConfig::default().disable_allowed_hosts();
    let service = StreamableHttpService::new(
        move || Ok(WorktreeTools::new(Arc::clone(&dashboard))),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    Router::new().route_service("/mcp", service)
}

/// A lifecycle action, as tools accept it.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum ActionArg {
    Start,
    Stop,
    Recycle,
}

impl From<ActionArg> for Action {
    /// Maps the tool argument onto the dashboard action.
    fn from(action: ActionArg) -> Self {
        match action {
            ActionArg::Start => Action::Start,
            ActionArg::Stop => Action::Stop,
            ActionArg::Recycle => Action::Recycle,
        }
    }
}

/// A sender example, as tools name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
enum SenderArg {
    #[serde(rename = "art-net")]
    ArtNet,
    #[serde(rename = "sacn")]
    Sacn,
    #[serde(rename = "all")]
    All,
}

/// Arguments of `dashboard_list_worktrees`.
#[derive(Debug, Deserialize, JsonSchema)]
struct ListArgs {
    /// Include the full dashboard payload for each worktree instead of a summarized view.
    #[serde(default)]
    verbose: bool,
}

/// Arguments of the status tools.
#[derive(Debug, Deserialize, JsonSchema)]
struct WorktreeArgs {
    /// Worktree path exactly as shown by dashboard_list_worktrees.
    worktree: String,
}

/// Arguments of `dashboard_worktree_manage`.
#[derive(Debug, Deserialize, JsonSchema)]
struct ManageArgs {
    /// Worktree path exactly as shown by dashboard_list_worktrees.
    worktree: String,
    /// Lifecycle action to run.
    action: ActionArg,
    /// Service targets: backend, ui, wasm, artnet-sender, sacn-sender, docs-user, docs-dev, or the
    /// groups both, docs (both mdBook servers), senders and all. Defaults to [backend, ui].
    #[serde(default)]
    services: Option<Vec<String>>,
}

/// Arguments of `dashboard_sender_examples_manage`.
#[derive(Debug, Deserialize, JsonSchema)]
struct SenderManageArgs {
    /// Worktree path exactly as shown by dashboard_list_worktrees.
    worktree: String,
    /// Lifecycle action to run.
    action: ActionArg,
    /// Sender targets. Defaults to [art-net, sacn]. Use [all] for both sender services.
    #[serde(default)]
    senders: Option<Vec<SenderArg>>,
}

/// The dashboard's MCP tools.
#[derive(Clone)]
pub struct WorktreeTools {
    dashboard: Arc<Dashboard>,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl WorktreeTools {
    /// Creates the tools for one MCP session.
    fn new(dashboard: Arc<Dashboard>) -> Self {
        Self {
            dashboard,
            tool_router: Self::tool_router(),
        }
    }

    /// Lists every worktree, summarized unless `verbose`.
    #[tool(description = "List all worktrees discovered by the nightfall worktree dashboard.")]
    async fn dashboard_list_worktrees(
        &self,
        Parameters(args): Parameters<ListArgs>,
    ) -> Result<CallToolResult, String> {
        let worktrees = self.dashboard.snapshot().await?.worktrees;
        let payload: Vec<Value> = if args.verbose {
            worktrees
                .iter()
                .map(|worktree| serde_json::to_value(worktree).unwrap_or_default())
                .collect()
        } else {
            worktrees.iter().map(status::summarize).collect()
        };
        Ok(self.result(json!({ "worktrees": payload }), &json!(payload)))
    }

    /// Reports one worktree's service status.
    #[tool(description = "Get runtime status for a specific worktree managed by the dashboard.")]
    async fn dashboard_worktree_status(
        &self,
        Parameters(args): Parameters<WorktreeArgs>,
    ) -> Result<CallToolResult, String> {
        let summary = status::summarize(&self.worktree(&args.worktree).await?);
        Ok(self.result(json!({ "worktree": summary }), &summary))
    }

    /// Runs an action on a worktree's services and waits for started ones.
    #[tool(
        description = "Start, stop, or recycle managed services for a specific worktree (backend/ui, the docs-user (user manual) and docs-dev (Developer Guide) mdBook servers, and sender examples). Start/recycle may trigger long recompiles; this call may take a while and will include startup failure details when available."
    )]
    async fn dashboard_worktree_manage(
        &self,
        Parameters(args): Parameters<ManageArgs>,
    ) -> Result<CallToolResult, String> {
        let targets = args
            .services
            .unwrap_or_else(|| vec!["backend".into(), "ui".into()]);
        if targets.is_empty() {
            return Err("services must contain at least one target".into());
        }
        let services = services::resolve_targets(&targets)?;
        let worktree = self.worktree(&args.worktree).await?;
        let payload = self
            .manage(&worktree, args.action.into(), &services)
            .await?;
        Ok(self.result(payload.clone(), &payload))
    }

    /// Reports the sender examples' status for a worktree.
    #[tool(
        description = "Get lifecycle status for the Art-Net and sACN sender example processes for a worktree."
    )]
    async fn dashboard_sender_examples_status(
        &self,
        Parameters(args): Parameters<WorktreeArgs>,
    ) -> Result<CallToolResult, String> {
        let worktree = self.worktree(&args.worktree).await?;
        let sender = |service: Service| {
            let state = worktree.managed.get(service);
            json!({
                "status": status::status_phrase(&worktree, service),
                "running": state.running,
                "pid": state.pid,
                "logPath": state.log_path,
            })
        };
        let payload = json!({
            "worktree": { "id": worktree.id, "path": worktree.path, "branch": worktree.branch, "name": worktree.name },
            "senders": { "art-net": sender(Service::ArtnetSender), "sacn": sender(Service::SacnSender) },
        });
        Ok(self.result(payload.clone(), &payload))
    }

    /// Runs an action on a worktree's sender examples.
    #[tool(
        description = "Start, stop, or recycle Art-Net/sACN sender example processes for a specific worktree."
    )]
    async fn dashboard_sender_examples_manage(
        &self,
        Parameters(args): Parameters<SenderManageArgs>,
    ) -> Result<CallToolResult, String> {
        let senders = args
            .senders
            .unwrap_or_else(|| vec![SenderArg::ArtNet, SenderArg::Sacn]);
        if senders.is_empty() {
            return Err("senders must contain at least one target".into());
        }
        let mut services = Vec::new();
        for sender in senders {
            let named: &[Service] = match sender {
                SenderArg::ArtNet => &[Service::ArtnetSender],
                SenderArg::Sacn => &[Service::SacnSender],
                SenderArg::All => &[Service::ArtnetSender, Service::SacnSender],
            };
            for service in named {
                if !services.contains(service) {
                    services.push(*service);
                }
            }
        }
        let worktree = self.worktree(&args.worktree).await?;
        let mut payload = self
            .manage(&worktree, args.action.into(), &services)
            .await?;
        let names: Vec<&str> = services
            .iter()
            .map(|service| {
                if *service == Service::ArtnetSender {
                    "art-net"
                } else {
                    "sacn"
                }
            })
            .collect();
        payload["senders"] = json!(names);
        Ok(self.result(payload.clone(), &payload))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for WorktreeTools {
    /// Names the server and advertises its tools.
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("nightfall-worktree-dashboard", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Manages each nightfall worktree's dev services (backend, web UI, books, sender examples). \
                 Pass worktree paths exactly as dashboard_list_worktrees shows them.",
            )
    }
}

impl WorktreeTools {
    /// Wraps a payload as pretty JSON text plus structured content carrying the dashboard URL.
    fn result(&self, structured: Value, text: &Value) -> CallToolResult {
        let config = &self.dashboard.config;
        let mut structured = structured;
        if let Value::Object(map) = &mut structured {
            map.insert(
                "dashboardBaseUrl".into(),
                json!(format!("http://{}:{}", config.host, config.port)),
            );
        }
        let mut result = CallToolResult::success(vec![ContentBlock::text(
            serde_json::to_string_pretty(text).unwrap_or_default(),
        )]);
        result.structured_content = Some(structured);
        result
    }

    /// Finds a worktree by path, comparing resolved paths, or explains which paths exist.
    async fn worktree(&self, requested: &str) -> Result<WorktreeState, String> {
        let worktrees = self.dashboard.snapshot().await?.worktrees;
        if let Some(found) = worktrees
            .iter()
            .find(|worktree| same_path(&worktree.path, Path::new(requested)))
        {
            return Ok(found.clone());
        }
        let known: Vec<String> = worktrees
            .iter()
            .map(|worktree| worktree.path.display().to_string())
            .collect();
        Err(format!(
            "Worktree path was not found in dashboard data.\nrequested: {requested}\nknown:\n{}",
            known.join("\n")
        ))
    }

    /// Runs an action, then for start and recycle waits until each service is
    /// online or failed (90 seconds by default), attaching log tails to failures.
    async fn manage(
        &self,
        worktree: &WorktreeState,
        action: Action,
        services: &[Service],
    ) -> Result<Value, String> {
        if action != Action::Stop && !worktree.env_exists {
            return Err(
                "Worktree is missing .env; run wt hook pre-start setup-env in that worktree before managing services".into(),
            );
        }
        let results = self
            .dashboard
            .run_action(&worktree.path, action, services, false)
            .await;
        self.dashboard.stream.notify();
        let action_results = json!(results);
        // A refused action leaves no process to wait for, so report it at once.
        if let Some(failed) = results.iter().find(|result| !result.ok) {
            let details = serde_json::to_string_pretty(&action_results).unwrap_or_default();
            return Err(format!("{}\n{details}", failed.message));
        }
        if action == Action::Stop {
            let latest = self.worktree(&worktree.path.to_string_lossy()).await?;
            return Ok(
                json!({ "worktree": status::summarize(&latest), "action": action_results, "startup": null }),
            );
        }

        let started = Instant::now();
        let wait = startup_wait();
        loop {
            let latest = self.worktree(&worktree.path.to_string_lossy()).await?;
            let mut states: Vec<_> = services
                .iter()
                .map(|service| status::classify_startup(&latest, *service))
                .collect();
            let complete = states.iter().all(|state| state.status != Startup::Pending);
            let timed_out = started.elapsed() >= wait;
            if complete || timed_out {
                for state in &mut states {
                    if state.status == Startup::Failed {
                        state.log_tail = status::log_tail(state.log_path.as_deref()).await;
                    }
                }
                return Ok(json!({
                    "worktree": status::summarize(&latest),
                    "action": action_results,
                    "startup": {
                        "timedOut": !complete,
                        "waitMs": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                        "services": states,
                    },
                }));
            }
            tokio::time::sleep(STARTUP_POLL).await;
        }
    }
}

/// How long a manage call waits for started services, from
/// `NIGHTFALL_WORKTREE_STARTUP_WAIT_MS` (90 seconds by default).
fn startup_wait() -> Duration {
    let millis = std::env::var("NIGHTFALL_WORKTREE_STARTUP_WAIT_MS")
        .ok()
        .and_then(|value| value.parse().ok());
    Duration::from_millis(millis.unwrap_or(90_000))
}
