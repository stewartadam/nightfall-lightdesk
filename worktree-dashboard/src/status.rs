// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Reduces worktree snapshots to the compact status agents read: one phrase
//! per service, and whether each started service came up or failed.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::dashboard::WorktreeState;
use crate::services::Service;

/// The most log lines a startup failure reports.
const LOG_TAIL_MAX_LINES: usize = 80;
/// The most log characters a startup failure reports.
const LOG_TAIL_MAX_CHARS: usize = 8000;

/// Describes a service's lifecycle in one phrase, combining whether the
/// dashboard runs it with whether its port answers. One-shot builds report
/// `completed` or `failed` from their exit instead.
pub fn status_phrase(worktree: &WorktreeState, service: Service) -> &'static str {
    let managed = worktree.managed.get(service);
    if service.is_one_shot() {
        if managed.running {
            return "managed running";
        }
        if managed.last_exit_code == Some(0)
            && managed.last_exit_signal.is_none()
            && managed.last_error.is_none()
        {
            return "completed";
        }
        if managed.last_exit_code.is_some() || managed.last_error.is_some() {
            return "failed";
        }
        return "stopped";
    }
    match (managed.running, worktree.observed_live(service)) {
        (true, true) => "managed + reachable",
        (true, false) => "managed starting/unreachable",
        (false, true) => "external process detected",
        (false, false) => "stopped",
    }
}

/// Reduces a worktree to its identity, ports, a status phrase per service,
/// and each managed process's PID.
pub fn summarize(worktree: &WorktreeState) -> Value {
    let phrase = |service| Value::from(status_phrase(worktree, service));
    let managed: Map<String, Value> = Service::ALL
        .into_iter()
        .map(|service| {
            let state = worktree.managed.get(service);
            (
                service.name().to_owned(),
                json!({ "running": state.running, "pid": state.pid }),
            )
        })
        .collect();
    json!({
        "id": worktree.id,
        "path": worktree.path,
        "name": worktree.name,
        "branch": worktree.branch,
        "nightfallPort": worktree.nightfall_port,
        "webUiPort": worktree.web_ui_port,
        "webUiUrl": worktree.web_ui_url,
        "docsUserPort": worktree.docs_user_port,
        "docsUserUrl": worktree.docs_user_url,
        "docsDevPort": worktree.docs_dev_port,
        "docsDevUrl": worktree.docs_dev_url,
        "backend": phrase(Service::Backend),
        "ui": phrase(Service::Ui),
        "wasm": phrase(Service::Wasm),
        "artnetSender": phrase(Service::ArtnetSender),
        "sacnSender": phrase(Service::SacnSender),
        "docsUser": phrase(Service::DocsUser),
        "docsDev": phrase(Service::DocsDev),
        "managed": managed,
    })
}

/// Where a service stands after a start or recycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Startup {
    /// Its port answers, or a one-shot build exited cleanly.
    Online,
    /// It exited or failed to launch.
    Failed,
    /// Still starting.
    Pending,
}

/// One service's startup outcome with its process details.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupState {
    pub service: Service,
    pub status: Startup,
    pub pid: Option<u32>,
    pub log_path: Option<PathBuf>,
    pub last_exit_code: Option<i32>,
    pub last_exit_signal: Option<String>,
    pub last_error: Option<String>,
    /// The end of the log, for failed services.
    pub log_tail: Option<String>,
}

/// Classifies a service after a start or recycle.
pub fn classify_startup(worktree: &WorktreeState, service: Service) -> StartupState {
    let managed = worktree.managed.get(service);
    let clean_build = service.is_one_shot()
        && !managed.running
        && managed.last_exit_code == Some(0)
        && managed.last_exit_signal.is_none()
        && managed.last_error.is_none();
    let status = if clean_build || worktree.observed_live(service) {
        Startup::Online
    } else if managed.running {
        Startup::Pending
    } else if managed.last_exit_code.is_some() || managed.last_error.is_some() {
        Startup::Failed
    } else {
        Startup::Pending
    };
    StartupState {
        service,
        status,
        pid: managed.pid,
        log_path: managed.log_path.clone(),
        last_exit_code: managed.last_exit_code,
        last_exit_signal: managed.last_exit_signal.clone(),
        last_error: managed.last_error.clone(),
        log_tail: None,
    }
}

/// Reads the last non-blank lines of a log, capped by line and character
/// count, or `None` for a missing path or an empty log.
pub async fn log_tail(path: Option<&Path>) -> Option<String> {
    let path = path?;
    let raw = match tokio::fs::read_to_string(path).await {
        Ok(raw) => raw,
        Err(error) => return Some(format!("Failed to read log tail: {error}")),
    };
    let lines: Vec<&str> = raw.lines().filter(|line| !line.trim().is_empty()).collect();
    if lines.is_empty() {
        return None;
    }
    let tail = lines[lines.len().saturating_sub(LOG_TAIL_MAX_LINES)..].join("\n");
    let skip = tail.chars().count().saturating_sub(LOG_TAIL_MAX_CHARS);
    Some(tail.chars().skip(skip).collect())
}
