// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The dashboard's shared state: worktree discovery, snapshots, and the
//! start/stop/recycle actions every client (page, `wt service`, MCP) drives.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::future::join_all;
use serde::Serialize;
use tokio::sync::{Mutex, OnceCell};

use crate::env_file;
use crate::git::{self, WorktreeEntry};
use crate::ports::{self, Evicted};
use crate::services::{self, Service};
use crate::state_stream::StateStream;
use crate::supervisor::{Launch, ManagedRecord, ManagedState, Supervisor};
use crate::timestamp;

/// Settings the dashboard reads from its environment at startup.
#[derive(Debug, Clone)]
pub struct Config {
    /// The checkout the dashboard runs from; it can't be removed and its backend
    /// keeps the default data directory.
    pub root: PathBuf,
    pub host: String,
    pub port: u16,
    pub log_dir: PathBuf,
}

/// One worktree as the page and clients see it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeState {
    /// The worktree path as unpadded base64url, used in API routes.
    pub id: String,
    pub path: PathBuf,
    pub name: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub is_main: bool,
    pub can_remove: bool,
    pub env_path: PathBuf,
    pub env_exists: bool,
    pub nightfall_port: Option<u16>,
    pub web_ui_port: Option<u16>,
    pub web_ui_url: Option<String>,
    pub docs_user_port: Option<u16>,
    pub docs_user_url: Option<String>,
    pub docs_dev_port: Option<u16>,
    pub docs_dev_url: Option<String>,
    pub managed: ManagedRecord,
    pub observed: Observed,
}

impl WorktreeState {
    /// Whether the dashboard observes a service as live: its port answers, or
    /// for the sender examples, its managed process runs.
    pub fn observed_live(&self, service: Service) -> bool {
        let observed = &self.observed;
        match service {
            Service::Backend => observed.backend_port_open,
            Service::Ui => observed.web_ui_port_open,
            Service::DocsUser => observed.docs_user_port_open,
            Service::DocsDev => observed.docs_dev_port_open,
            Service::ArtnetSender => observed.artnet_sender_running,
            Service::SacnSender => observed.sacn_sender_running,
            Service::Wasm => false,
        }
    }
}

/// What the dashboard sees on a worktree's ports, managed or not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observed {
    pub backend_port_open: bool,
    pub web_ui_port_open: bool,
    pub docs_user_port_open: bool,
    pub docs_dev_port_open: bool,
    pub backend_pid: Option<u32>,
    pub web_ui_pid: Option<u32>,
    pub docs_user_pid: Option<u32>,
    pub docs_dev_pid: Option<u32>,
    pub artnet_sender_running: bool,
    pub sacn_sender_running: bool,
}

/// Every worktree's state, as `GET /api/worktrees` and the event stream send it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub generated_at: String,
    pub dashboard_pid: u32,
    pub worktrees: Vec<WorktreeState>,
}

/// The outcome of one action on one service.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionResult {
    pub ok: bool,
    pub message: String,
    pub state: ManagedState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_pending: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evicted: Option<Evicted>,
}

impl ActionResult {
    /// A result with only the required fields set.
    fn new(ok: bool, message: String, state: ManagedState) -> Self {
        Self {
            ok,
            message,
            state,
            skipped: None,
            managed: None,
            completion_pending: None,
            port: None,
            evicted: None,
        }
    }
}

/// A lifecycle action on services.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
    Recycle,
}

impl Action {
    /// Parses an action name from a route or tool argument.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "start" => Some(Action::Start),
            "stop" => Some(Action::Stop),
            "recycle" => Some(Action::Recycle),
            _ => None,
        }
    }

    /// The action's name in routes and responses.
    pub fn name(self) -> &'static str {
        match self {
            Action::Start => "start",
            Action::Stop => "stop",
            Action::Recycle => "recycle",
        }
    }
}

/// Serializes the actions on one worktree service.
type ServiceLock = Arc<Mutex<()>>;

/// The dashboard: one per process, shared by the API, event stream and MCP tools.
pub struct Dashboard {
    pub config: Config,
    pub supervisor: Arc<Supervisor>,
    pub stream: Arc<StateStream>,
    /// `git worktree list`, cached while Git metadata watchers run.
    worktree_list: Mutex<Option<Vec<WorktreeEntry>>>,
    metadata_watched: AtomicBool,
    primary_branches: OnceCell<Vec<String>>,
    /// One lock per worktree service, so two actions on it (a double-clicked
    /// Start, or the page and an agent at once) run one after the other.
    service_locks: std::sync::Mutex<HashMap<(PathBuf, Service), ServiceLock>>,
}

impl Dashboard {
    /// Creates the dashboard; the event stream and supervisor report changes to each other.
    pub fn new(config: Config) -> std::io::Result<Arc<Self>> {
        let stream = StateStream::new();
        let notify_stream = Arc::clone(&stream);
        let supervisor = Supervisor::new(
            config.log_dir.clone(),
            Arc::new(move || notify_stream.notify()),
        )?;
        Ok(Arc::new(Self {
            config,
            supervisor,
            stream,
            worktree_list: Mutex::default(),
            metadata_watched: AtomicBool::new(false),
            primary_branches: OnceCell::new(),
            service_locks: std::sync::Mutex::default(),
        }))
    }

    /// Marks Git metadata as watched, which lets the worktree list be cached.
    pub fn set_metadata_watched(&self) {
        self.metadata_watched.store(true, Ordering::SeqCst);
    }

    /// Drops the cached worktree list so the next snapshot asks Git again.
    pub async fn invalidate_worktree_list(&self) {
        *self.worktree_list.lock().await = None;
    }

    /// Returns `git worktree list`, from cache while metadata is watched.
    async fn worktree_entries(&self) -> Result<Vec<WorktreeEntry>, String> {
        let mut cached = self.worktree_list.lock().await;
        if self.metadata_watched.load(Ordering::SeqCst)
            && let Some(entries) = cached.as_ref()
        {
            return Ok(entries.clone());
        }
        let entries = git::list_worktrees(&self.config.root).await?;
        *cached = self
            .metadata_watched
            .load(Ordering::SeqCst)
            .then(|| entries.clone());
        Ok(entries)
    }

    /// Whether `path` is the checkout running the dashboard.
    pub fn is_root(&self, path: &Path) -> bool {
        same_path(path, &self.config.root)
    }

    /// Builds the snapshot of every worktree.
    pub async fn snapshot(&self) -> Result<Snapshot, String> {
        let entries = self.worktree_entries().await?;
        // One scan names the owner of every port; a failed scan only loses the PIDs.
        let owners = ports::listening_tcp().await.unwrap_or_else(|error| {
            tracing::warn!("{error}");
            HashMap::new()
        });
        let collected = join_all(
            entries
                .into_iter()
                .enumerate()
                .map(|(index, entry)| self.collect(index, entry, &owners)),
        )
        .await;
        let primary = self
            .primary_branches
            .get_or_init(|| git::primary_branches(&self.config.root))
            .await;
        Ok(Snapshot {
            generated_at: timestamp(),
            dashboard_pid: std::process::id(),
            worktrees: sort_worktrees(collected, primary),
        })
    }

    /// Collects one worktree's ports, observed listeners and managed record,
    /// taking listener PIDs from `owners` (see [`ports::listening_tcp`]).
    async fn collect(
        &self,
        index: usize,
        entry: WorktreeEntry,
        owners: &HashMap<u16, Vec<u32>>,
    ) -> WorktreeState {
        let env = env_file::read(&entry.path).await;
        let port_services = [
            Service::Backend,
            Service::Ui,
            Service::DocsUser,
            Service::DocsDev,
        ];
        let ports = port_services.map(|service| service.port_from_env(&env.values));
        // A port the scan lists is open without probing it. Only the rest are
        // probed, which catches listeners the scan can't see (another user's
        // process, for example). A probe to a closed port is refused at once
        // and leaves no TIME_WAIT socket behind.
        let open = join_all(ports.iter().map(|port| async move {
            match port {
                Some(port) => owners.contains_key(port) || ports::is_open(*port).await,
                None => false,
            }
        }))
        .await;
        let pids: Vec<Option<u32>> = ports
            .iter()
            .zip(&open)
            .map(|(port, open)| match (port, open) {
                (Some(port), true) => owners.get(port).and_then(|pids| pids.first().copied()),
                _ => None,
            })
            .collect();
        let managed = self.supervisor.record(&entry.path);
        let url = |port: Option<u16>| port.map(|port| format!("http://localhost:{port}"));
        let name = entry
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        WorktreeState {
            id: worktree_id(&entry.path),
            name,
            is_main: entry.branch.as_deref() == Some("main"),
            can_remove: index > 0 && !self.is_root(&entry.path),
            env_path: env.path,
            env_exists: env.exists,
            nightfall_port: ports[0],
            web_ui_port: ports[1],
            web_ui_url: url(ports[1]),
            docs_user_port: ports[2],
            docs_user_url: url(ports[2]),
            docs_dev_port: ports[3],
            docs_dev_url: url(ports[3]),
            observed: Observed {
                backend_port_open: open[0],
                web_ui_port_open: open[1],
                docs_user_port_open: open[2],
                docs_dev_port_open: open[3],
                backend_pid: pids[0],
                web_ui_pid: pids[1],
                docs_user_pid: pids[2],
                docs_dev_pid: pids[3],
                artnet_sender_running: managed.artnet_sender.running,
                sacn_sender_running: managed.sacn_sender.running,
            },
            managed,
            path: entry.path,
            branch: entry.branch,
            head: entry.head,
        }
    }

    /// Finds a worktree in a fresh snapshot by its exact path.
    pub async fn find(&self, path: &Path) -> Result<Option<WorktreeState>, String> {
        Ok(self
            .snapshot()
            .await?
            .worktrees
            .into_iter()
            .find(|worktree| worktree.path == path))
    }

    /// Runs an action on each service, concurrently, returning results in order.
    pub async fn run_action(
        &self,
        worktree: &Path,
        action: Action,
        services: &[Service],
        sample_data: bool,
    ) -> Vec<ActionResult> {
        join_all(services.iter().map(|service| async move {
            let lock = Arc::clone(
                self.service_locks
                    .lock()
                    .unwrap()
                    .entry((worktree.to_path_buf(), *service))
                    .or_default(),
            );
            let _serialized = lock.lock().await;
            let result = match action {
                Action::Start => self.start(worktree, *service, sample_data).await,
                Action::Stop => self.stop(worktree, *service).await,
                Action::Recycle => self.recycle(worktree, *service, sample_data).await,
            };
            result.unwrap_or_else(|error| {
                ActionResult::new(false, error, self.supervisor.state(worktree, *service))
            })
        }))
        .await
    }

    /// Starts a service unless the dashboard already runs it or something else
    /// already answers on its port.
    async fn start(
        &self,
        worktree: &Path,
        service: Service,
        sample_data: bool,
    ) -> Result<ActionResult, String> {
        let state = self.supervisor.state(worktree, service);
        let pending = service.is_one_shot().then_some(true);
        let suffix = if service.is_one_shot() {
            "; poll status for completion"
        } else {
            ""
        };
        if state.running {
            let mut result =
                ActionResult::new(true, format!("{service} already running{suffix}"), state);
            result.skipped = Some(true);
            result.managed = Some(true);
            result.completion_pending = pending;
            return Ok(result);
        }
        let env = env_file::read(worktree).await;
        let port = service.port_from_env(&env.values);
        if service.requires_port() && port.is_none() {
            return Ok(ActionResult::new(
                false,
                format!("{service} needs a valid NIGHTFALL_PORT in .env"),
                state,
            ));
        }
        if let Some(port) = port
            && ports::is_open(port).await
        {
            let holders = ports::port_holders(port).await?;
            if let Some(conflict) = service.port_conflict(port, &holders) {
                let mut result = ActionResult::new(false, conflict, state);
                result.port = Some(port);
                return Ok(result);
            }
            let mut result = ActionResult::new(
                true,
                format!("{service} already running (unmanaged)"),
                state,
            );
            result.skipped = Some(true);
            result.managed = Some(false);
            result.port = Some(port);
            return Ok(result);
        }
        let child_env =
            services::child_env(service, &env.values, self.is_root(worktree), sample_data);
        let command = service.command(&child_env)?;
        let started = self.supervisor.start(&Launch {
            worktree,
            service,
            program: &command.program,
            args: &command.args,
            label: &command.label,
            install_hint: command.install_hint,
            env: &child_env,
        });
        let mut result = ActionResult::new(true, format!("started {service}{suffix}"), started);
        result.completion_pending = pending;
        Ok(result)
    }

    /// Stops a managed service and then whatever still listens on its port.
    async fn stop(&self, worktree: &Path, service: Service) -> Result<ActionResult, String> {
        let stopped = self
            .supervisor
            .stop(worktree, service, "Stopping process via SIGTERM")
            .await;
        let mut message = if stopped {
            format!("stopped {service}")
        } else {
            format!("{service} is not managed/running")
        };
        let port = service.port_from_env(&env_file::read(worktree).await.values);
        let mut evicted = Evicted::default();
        if let Some(port) = port
            && ports::is_open(port).await
        {
            evicted = ports::evict(port).await?;
            if !stopped && !evicted.terminated.is_empty() {
                message = format!("stopped unmanaged {service}");
            }
        }
        let mut result = ActionResult::new(true, message, self.supervisor.state(worktree, service));
        result.port = port;
        result.evicted = Some(evicted);
        Ok(result)
    }

    /// Stops a service, clears its port, and starts it again.
    async fn recycle(
        &self,
        worktree: &Path,
        service: Service,
        sample_data: bool,
    ) -> Result<ActionResult, String> {
        self.stop(worktree, service).await?;
        let port = service.port_from_env(&env_file::read(worktree).await.values);
        let Some(port) = port else {
            return self.start(worktree, service, sample_data).await;
        };
        let evicted = if ports::is_open(port).await {
            ports::evict(port).await?
        } else {
            Evicted::default()
        };
        let mut started = self.start(worktree, service, sample_data).await?;
        started.port = Some(port);
        started.evicted = Some(evicted);
        Ok(started)
    }
}

/// Encodes a worktree path as its API id.
pub fn worktree_id(path: &Path) -> String {
    URL_SAFE_NO_PAD.encode(path.to_string_lossy().as_bytes())
}

/// Decodes an API id back into a worktree path.
pub fn path_from_id(id: &str) -> Option<PathBuf> {
    let bytes = URL_SAFE_NO_PAD.decode(id.trim_end_matches('=')).ok()?;
    String::from_utf8(bytes)
        .ok()
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

/// Compares paths after resolving symlinks, falling back to the paths as given.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let canonical =
        |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    canonical(a) == canonical(b)
}

/// Orders worktrees for display: primary branches first (in the order given),
/// then those with a `.env`, then branches by name before detached worktrees,
/// then by path.
pub fn sort_worktrees(mut worktrees: Vec<WorktreeState>, primary: &[String]) -> Vec<WorktreeState> {
    worktrees.sort_by_cached_key(|worktree| {
        let rank = worktree
            .branch
            .as_ref()
            .and_then(|branch| primary.iter().position(|candidate| candidate == branch))
            .unwrap_or(primary.len());
        (
            rank,
            !worktree.env_exists,
            worktree.branch.is_none(),
            worktree.branch.clone(),
            worktree.path.clone(),
        )
    });
    worktrees
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that ids round-trip and match Node's unpadded base64url.
    #[test]
    fn worktree_ids_round_trip() {
        let path = Path::new("/Users/me/devel/git/nightfall-lightdesk");
        let id = worktree_id(path);
        assert!(!id.contains('='));
        assert_eq!(path_from_id(&id).as_deref(), Some(path));
    }

    /// Builds a worktree state with only the fields sorting reads.
    fn worktree(branch: Option<&str>, path: &str, env_exists: bool) -> WorktreeState {
        WorktreeState {
            id: worktree_id(Path::new(path)),
            path: PathBuf::from(path),
            name: path.rsplit('/').next().unwrap_or(path).to_owned(),
            branch: branch.map(str::to_owned),
            head: None,
            is_main: false,
            can_remove: true,
            env_path: Path::new(path).join(".env"),
            env_exists,
            nightfall_port: None,
            web_ui_port: None,
            web_ui_url: None,
            docs_user_port: None,
            docs_user_url: None,
            docs_dev_port: None,
            docs_dev_url: None,
            managed: ManagedRecord::default(),
            observed: Observed::default(),
        }
    }

    /// Checks that primary branches lead in their given order whether or not
    /// they have a `.env`, then worktrees with a `.env`, with detached
    /// worktrees after named branches.
    #[test]
    fn sorts_primary_branches_first() {
        let sorted = sort_worktrees(
            vec![
                worktree(Some("alpha"), "/w/alpha", true),
                worktree(Some("main"), "/w/main", false),
                worktree(None, "/w/detached", true),
                worktree(Some("beta"), "/w/beta", false),
                worktree(Some("develop"), "/w/develop", true),
            ],
            &["develop".to_owned(), "main".to_owned()],
        );
        let paths: Vec<_> = sorted
            .iter()
            .map(|worktree| worktree.path.clone())
            .collect();
        assert_eq!(
            paths,
            [
                "/w/develop",
                "/w/main",
                "/w/alpha",
                "/w/detached",
                "/w/beta"
            ]
            .map(PathBuf::from)
        );
    }
}
