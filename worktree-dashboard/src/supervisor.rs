// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Starts and stops the service processes the dashboard manages, and keeps
//! each one's record (PID, exit status, log path) in memory.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tokio::process::Command;
use tokio::sync::watch;

use crate::services::{Service, log_file_stem};
use crate::timestamp;

/// What the dashboard knows about one managed service.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedState {
    pub pid: Option<u32>,
    pub running: bool,
    pub started_at: Option<String>,
    pub last_exit_code: Option<i32>,
    /// The signal that ended the process, such as `SIGTERM`.
    pub last_exit_signal: Option<String>,
    pub last_error: Option<String>,
    pub log_path: Option<PathBuf>,
}

/// The managed state of every service in one worktree, serialized as an
/// object keyed by service name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ManagedRecord {
    pub backend: ManagedState,
    pub ui: ManagedState,
    pub wasm: ManagedState,
    #[serde(rename = "artnet-sender")]
    pub artnet_sender: ManagedState,
    #[serde(rename = "sacn-sender")]
    pub sacn_sender: ManagedState,
    #[serde(rename = "docs-user")]
    pub docs_user: ManagedState,
    #[serde(rename = "docs-dev")]
    pub docs_dev: ManagedState,
}

impl ManagedRecord {
    /// Returns one service's state.
    pub fn get(&self, service: Service) -> &ManagedState {
        match service {
            Service::Backend => &self.backend,
            Service::Ui => &self.ui,
            Service::Wasm => &self.wasm,
            Service::ArtnetSender => &self.artnet_sender,
            Service::SacnSender => &self.sacn_sender,
            Service::DocsUser => &self.docs_user,
            Service::DocsDev => &self.docs_dev,
        }
    }

    /// Returns one service's state for updating.
    fn get_mut(&mut self, service: Service) -> &mut ManagedState {
        match service {
            Service::Backend => &mut self.backend,
            Service::Ui => &mut self.ui,
            Service::Wasm => &mut self.wasm,
            Service::ArtnetSender => &mut self.artnet_sender,
            Service::SacnSender => &mut self.sacn_sender,
            Service::DocsUser => &mut self.docs_user,
            Service::DocsDev => &mut self.docs_dev,
        }
    }

    /// Whether any service in the worktree is still running.
    fn any_running(&self) -> bool {
        Service::ALL
            .iter()
            .any(|service| self.get(*service).running)
    }
}

/// A launch request for one service.
pub struct Launch<'a> {
    pub worktree: &'a Path,
    pub service: Service,
    pub program: &'a str,
    pub args: &'a [String],
    pub label: &'a str,
    pub install_hint: Option<&'a str>,
    pub env: &'a HashMap<String, String>,
}

/// Owns every process the dashboard started, across all worktrees.
pub struct Supervisor {
    log_dir: PathBuf,
    records: Mutex<HashMap<PathBuf, ManagedRecord>>,
    /// Flips to true when a running process exits, so stops can wait for it.
    exits: Mutex<HashMap<(PathBuf, Service), watch::Receiver<bool>>>,
    on_change: Arc<dyn Fn() + Send + Sync>,
}

impl Supervisor {
    /// Creates a supervisor writing logs to `log_dir`; `on_change` runs whenever
    /// a managed process exits so snapshots can be pushed.
    pub fn new(
        log_dir: PathBuf,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> std::io::Result<Arc<Self>> {
        std::fs::create_dir_all(&log_dir)?;
        Ok(Arc::new(Self {
            log_dir,
            records: Mutex::default(),
            exits: Mutex::default(),
            on_change,
        }))
    }

    /// Returns a copy of a worktree's record without creating one, so a snapshot
    /// racing a removal can't bring the removed worktree's record back.
    pub fn record(&self, worktree: &Path) -> ManagedRecord {
        self.records
            .lock()
            .unwrap()
            .get(worktree)
            .cloned()
            .unwrap_or_default()
    }

    /// Returns one service's state.
    pub fn state(&self, worktree: &Path, service: Service) -> ManagedState {
        self.record(worktree).get(service).clone()
    }

    /// Runs `update` on a service's state, creating the worktree's record if needed.
    fn update<R>(
        &self,
        worktree: &Path,
        service: Service,
        update: impl FnOnce(&mut ManagedState) -> R,
    ) -> R {
        let mut records = self.records.lock().unwrap();
        update(
            records
                .entry(worktree.to_path_buf())
                .or_default()
                .get_mut(service),
        )
    }

    /// Spawns a service with its output going to a new log file. On Unix the
    /// child leads its own process group, so stopping it also stops what it
    /// spawned (`cargo run` and the backend it builds and runs, for example).
    pub fn start(self: &Arc<Self>, launch: &Launch<'_>) -> ManagedState {
        let Launch {
            worktree,
            service,
            program,
            args,
            label,
            install_hint,
            env,
        } = *launch;
        let stamp = jiff::Timestamp::now().as_millisecond();
        let log_path = self.log_dir.join(format!(
            "{}-{service}-{stamp:x}.log",
            log_file_stem(worktree)
        ));
        let spawned = open_log(&log_path).and_then(|log| {
            append_line(
                &log_path,
                &format!("Starting {label} in {}", worktree.display()),
            );
            let mut command = Command::new(program);
            command
                .args(args)
                .current_dir(worktree)
                .env_clear()
                .envs(env)
                .stdin(Stdio::null())
                .stdout(Stdio::from(log.try_clone()?))
                .stderr(Stdio::from(log));
            #[cfg(unix)]
            command.process_group(0);
            command.spawn()
        });

        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => {
                let hint = match install_hint {
                    Some(hint) if error.kind() == std::io::ErrorKind::NotFound => {
                        format!(" ({hint})")
                    }
                    _ => String::new(),
                };
                let message = format!("{label}: {error}{hint}");
                append_line(&log_path, &format!("Process error: {message}"));
                return self.update(worktree, service, |state| {
                    *state = ManagedState {
                        last_error: Some(message),
                        log_path: Some(log_path),
                        ..ManagedState::default()
                    };
                    state.clone()
                });
            }
        };

        let (exited_tx, exited_rx) = watch::channel(false);
        self.exits
            .lock()
            .unwrap()
            .insert((worktree.to_path_buf(), service), exited_rx);
        let started = self.update(worktree, service, |state| {
            *state = ManagedState {
                pid: child.id(),
                running: true,
                started_at: Some(timestamp()),
                log_path: Some(log_path.clone()),
                ..ManagedState::default()
            };
            state.clone()
        });

        let supervisor = Arc::clone(self);
        let worktree = worktree.to_path_buf();
        let pid = started.pid;
        tokio::spawn(async move {
            let status = child.wait().await;
            let (code, signal) = match &status {
                Ok(status) => (status.code(), exit_signal(*status)),
                Err(_) => (None, None),
            };
            append_line(
                &log_path,
                &format!(
                    "Exited with code={} signal={}",
                    code.map_or("null".into(), |code| code.to_string()),
                    signal.as_deref().unwrap_or("null")
                ),
            );
            supervisor.update(&worktree, service, |state| {
                // A newer start of this service owns the record now.
                if state.pid != pid {
                    return;
                }
                state.running = false;
                state.pid = None;
                state.last_exit_code = code;
                state.last_exit_signal = signal;
                if let Err(error) = status {
                    state.last_error = Some(error.to_string());
                }
            });
            let _ = exited_tx.send(true);
            (supervisor.on_change)();
        });
        started
    }

    /// Stops a running managed service: a termination request to its process
    /// group, then a kill after 3 seconds, waiting up to 5 seconds for it to
    /// exit. Returns whether a running process was stopped.
    pub async fn stop(&self, worktree: &Path, service: Service, reason: &str) -> bool {
        let state = self.state(worktree, service);
        let Some(pid) = state.pid.filter(|_| state.running) else {
            return false;
        };
        if let Some(log_path) = &state.log_path {
            append_line(log_path, reason);
        }
        signal_group(pid, false);
        let exited = self
            .exits
            .lock()
            .unwrap()
            .get(&(worktree.to_path_buf(), service))
            .cloned();
        let Some(mut exited) = exited else {
            return true;
        };
        let wait = exited.wait_for(|exited| *exited);
        if tokio::time::timeout(Duration::from_secs(3), wait)
            .await
            .is_err()
        {
            if let Some(log_path) = &state.log_path {
                append_line(
                    log_path,
                    "Process did not exit after SIGTERM, sending SIGKILL",
                );
            }
            signal_group(pid, true);
            let _ = tokio::time::timeout(Duration::from_secs(2), exited.wait_for(|exited| *exited))
                .await;
        }
        true
    }

    /// Drops a removed worktree's records, unless a process there is still
    /// running (its stop timed out), so shutdown can still stop it.
    pub fn forget(&self, worktree: &Path) {
        let mut records = self.records.lock().unwrap();
        if records
            .get(worktree)
            .is_some_and(|record| !record.any_running())
        {
            records.remove(worktree);
            self.exits
                .lock()
                .unwrap()
                .retain(|(path, _), _| path != worktree);
        }
    }

    /// Asks every running managed process to exit, for dashboard shutdown.
    pub fn terminate_all(&self, signal_name: &str) {
        let records = self.records.lock().unwrap();
        for record in records.values() {
            for service in Service::ALL {
                let state = record.get(service);
                if let (true, Some(pid)) = (state.running, state.pid) {
                    if let Some(log_path) = &state.log_path {
                        append_line(
                            log_path,
                            &format!("Dashboard received {signal_name}; terminating child process"),
                        );
                    }
                    signal_group(pid, false);
                }
            }
        }
    }
}

/// Opens a log file for appending, creating it.
fn open_log(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

/// Appends a timestamped line to a service log, ignoring write failures.
fn append_line(path: &Path, line: &str) {
    if let Ok(mut file) = open_log(path) {
        let _ = writeln!(file, "[{}] {line}", timestamp());
    }
}

/// Names the signal that ended a process, if one did.
#[cfg(unix)]
fn exit_signal(status: ExitStatus) -> Option<String> {
    use std::os::unix::process::ExitStatusExt;
    let signal = status.signal()?;
    Some(
        nix::sys::signal::Signal::try_from(signal)
            .map_or_else(|_| signal.to_string(), |s| s.as_str().to_owned()),
    )
}

/// Windows processes don't end by signal.
#[cfg(windows)]
fn exit_signal(_status: ExitStatus) -> Option<String> {
    None
}

/// Signals a managed child's whole process group (it leads its own group).
#[cfg(unix)]
fn signal_group(pid: u32, force: bool) {
    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::Pid;
    let Ok(raw) = i32::try_from(pid) else { return };
    let _ = killpg(
        Pid::from_raw(raw),
        if force {
            Signal::SIGKILL
        } else {
            Signal::SIGTERM
        },
    );
}

/// Ends a managed child and its process tree.
#[cfg(windows)]
fn signal_group(pid: u32, force: bool) {
    crate::ports::terminate(pid, force);
}
