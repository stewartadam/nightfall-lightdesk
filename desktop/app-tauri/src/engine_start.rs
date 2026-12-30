// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Starts the engine behind the desktop windows once its port is free.
//!
//! The window opens first and shows the startup splash. If another program holds the port, no
//! engine starts, and the window explains why and lets the operator try again.

use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, Ordering},
};

use app_runtime::{monitor_bevy_session, run_bevy_session};
use nightfall_config::RuntimeConfig;
use nightfall_engine::logging::LogConfig;
use nightfall_websocket::{
    OtherEngine, PortHolder, PortReservation, QuitRefusal, SharedWebUiAssets,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, async_runtime::block_on};

/// Event that carries every [`EngineStartStatus`] change to the desktop windows.
const ENGINE_START_EVENT: &str = "nightfall:engine-start";

/// How far starting the engine has come, as the desktop windows show it.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "phase",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum EngineStartStatus {
    /// The port is being checked, including while it is retried.
    #[default]
    Checking,
    /// Another Nightfall was asked to quit, or is being force quit, and its port is awaited.
    QuittingOther {
        /// Whether it is being ended without a chance to save.
        forced: bool,
    },
    /// The port can't be used, so no engine runs until the operator tries again.
    PortUnavailable {
        port: u16,
        /// Whether another program holds the port, rather than this computer refusing it.
        in_use: bool,
        /// Whether that program is another Nightfall, which can be asked to quit.
        by_nightfall: bool,
        /// The showfile that the other Nightfall has open, when it says so.
        showfile: Option<String>,
        /// The programs that listen on the port, as far as the system names them.
        holders: Vec<PortProcess>,
        /// Why the other Nightfall still runs after the operator's last try to quit it.
        quit_failure: Option<QuitFailure>,
        /// The system's reason.
        details: String,
    },
    /// The engine owns its port, so windows may connect to it.
    Started,
}

/// A program that listens on the port, for the operator to find and quit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct PortProcess {
    pid: u32,
    name: String,
}

impl From<PortHolder> for PortProcess {
    /// Carries a port holder to the windows.
    fn from(holder: PortHolder) -> Self {
        Self {
            pid: holder.pid,
            name: holder.name,
        }
    }
}

/// Why another Nightfall still runs after the operator tried to quit it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "reason",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum QuitFailure {
    /// It didn't answer the quit command, or agreed and then never closed.
    Unresponsive,
    /// It refused the quit command, usually because its draft can't be saved.
    Refused { details: String },
    /// The system didn't let this app end it.
    ForceFailed { details: String },
}

impl From<QuitRefusal> for QuitFailure {
    /// Carries the other engine's answer to the windows.
    fn from(refusal: QuitRefusal) -> Self {
        match refusal {
            QuitRefusal::Unresponsive => Self::Unresponsive,
            QuitRefusal::Refused(details) => Self::Refused { details },
        }
    }
}

impl EngineStartStatus {
    /// Describes a failure to reserve `port`, held by `holders`, which include another Nightfall
    /// if `other` is set.
    fn port_unavailable(
        port: u16,
        error: &std::io::Error,
        other: Option<OtherEngine>,
        holders: Vec<PortHolder>,
        quit_failure: Option<QuitFailure>,
    ) -> Self {
        Self::PortUnavailable {
            port,
            in_use: error.kind() == std::io::ErrorKind::AddrInUse,
            by_nightfall: other.is_some(),
            showfile: other.and_then(|engine| engine.showfile),
            holders: holders.into_iter().map(Into::into).collect(),
            quit_failure,
            details: error.to_string(),
        }
    }
}

/// Everything needed to start the engine, kept while its port is unavailable.
pub(crate) struct EngineLaunch {
    pub(crate) log_config: LogConfig,
    pub(crate) runtime_config: RuntimeConfig,
    pub(crate) web_ui: Option<SharedWebUiAssets>,
    /// Cleared while the engine runs, so quitting waits for it to stop.
    pub(crate) backend_stopped: Arc<AtomicBool>,
}

/// Start status and the launch waiting for another try, kept under one lock so they agree.
#[derive(Default)]
struct EngineStartState {
    status: EngineStartStatus,
    waiting: Option<EngineLaunch>,
}

/// Starts the engine once and tells the desktop windows how that goes.
#[derive(Default)]
pub(crate) struct EngineStartController(Mutex<EngineStartState>);

impl EngineStartController {
    /// Locks the controller state.
    fn lock(&self) -> MutexGuard<'_, EngineStartState> {
        self.0
            .lock()
            .expect("engine start lock should not be poisoned")
    }

    /// Records a new status, with the launch to keep for another try, and tells every window.
    fn publish(&self, app: &AppHandle, status: EngineStartStatus, waiting: Option<EngineLaunch>) {
        *self.lock() = EngineStartState {
            status: status.clone(),
            waiting,
        };
        if let Err(error) = app.emit(ENGINE_START_EVENT, status) {
            tracing::warn!(%error, "Could not send the engine start status; open windows may show an old one");
        }
    }

    /// Reserves the port and starts the engine, or keeps `launch` for another try.
    ///
    /// The check waits for a Nightfall that is still quitting, so it runs on its own thread.
    pub(crate) fn begin(self: &Arc<Self>, app: &AppHandle, launch: EngineLaunch) {
        self.publish(app, EngineStartStatus::Checking, None);
        let controller = self.clone();
        let app = app.clone();
        std::thread::spawn(move || {
            let reserved = nightfall_websocket::reserve_port(launch.runtime_config.server_port);
            controller.finish(&app, launch, reserved, None);
        });
    }

    /// Asks the Nightfall that holds the port to quit, then starts the engine in its place.
    ///
    /// The other copy saves its draft first, so it can refuse. With `forced`, it is ended at once
    /// instead and loses its unsaved changes. Does nothing while a try is under way, once the
    /// engine started, or when the port isn't held by another Nightfall.
    fn quit_other(self: &Arc<Self>, app: &AppHandle, forced: bool) {
        let launch = {
            let mut state = self.lock();
            let by_nightfall = matches!(
                state.status,
                EngineStartStatus::PortUnavailable {
                    by_nightfall: true,
                    ..
                }
            );
            if !by_nightfall {
                return;
            }
            state.waiting.take()
        };
        let Some(launch) = launch else {
            return;
        };
        self.publish(app, EngineStartStatus::QuittingOther { forced }, None);
        let controller = self.clone();
        let app = app.clone();
        std::thread::spawn(move || {
            let port = launch.runtime_config.server_port;
            let (reserved, failure) = if forced {
                tracing::warn!("Force quitting the other Nightfall on port {port}");
                let failure = nightfall_websocket::force_quit_port_holders(port)
                    .err()
                    .map(|details| QuitFailure::ForceFailed { details });
                (nightfall_websocket::reserve_port(port), failure)
            } else {
                tracing::info!("Asking the other Nightfall on port {port} to quit");
                match block_on(nightfall_websocket::request_engine_quit(port)) {
                    Ok(()) => (
                        nightfall_websocket::reserve_port_after_quit(port),
                        Some(QuitFailure::Unresponsive),
                    ),
                    Err(refusal) => {
                        tracing::warn!(
                            ?refusal,
                            "The other Nightfall didn't quit; checking the port again"
                        );
                        (
                            nightfall_websocket::reserve_port(port),
                            Some(refusal.into()),
                        )
                    }
                }
            };
            controller.finish(&app, launch, reserved, failure);
        });
    }

    /// Starts the engine on the reserved port, or keeps `launch` and tells the windows why not.
    fn finish(
        &self,
        app: &AppHandle,
        launch: EngineLaunch,
        reserved: std::io::Result<PortReservation>,
        quit_failure: Option<QuitFailure>,
    ) {
        match reserved {
            Ok(reservation) => {
                start_engine(app.clone(), launch, reservation);
                self.publish(app, EngineStartStatus::Started, None);
            }
            Err(error) => {
                let port = launch.runtime_config.server_port;
                tracing::error!(%error, "Port {port} is unavailable; engine not started, asking whether to try again");
                let in_use = error.kind() == std::io::ErrorKind::AddrInUse;
                let holders = if in_use {
                    nightfall_websocket::port_holders(port)
                } else {
                    Vec::new()
                };
                let other = if in_use {
                    block_on(nightfall_websocket::find_engine(port, &holders))
                } else {
                    None
                };
                let status =
                    EngineStartStatus::port_unavailable(port, &error, other, holders, quit_failure);
                self.publish(app, status, Some(launch));
            }
        }
    }

    /// Tries the port again. Does nothing while a try is under way or once the engine started, as
    /// when two windows ask at the same time.
    fn retry(self: &Arc<Self>, app: &AppHandle) {
        let waiting = self.lock().waiting.take();
        if let Some(launch) = waiting {
            tracing::info!("Trying the backend port again");
            self.begin(app, launch);
        }
    }
}

#[tauri::command]
/// Returns how far starting the engine has come, for a window that just opened or reloaded.
pub(crate) fn engine_start_status(
    controller: tauri::State<'_, Arc<EngineStartController>>,
) -> EngineStartStatus {
    controller.lock().status.clone()
}

#[tauri::command]
/// Tries to start the engine again after its port was unavailable.
pub(crate) fn retry_engine_start(
    app: AppHandle,
    controller: tauri::State<'_, Arc<EngineStartController>>,
) {
    controller.retry(&app);
}

#[tauri::command]
/// Asks the Nightfall that holds the port to quit, then starts the engine in its place.
pub(crate) fn quit_other_engine(
    app: AppHandle,
    controller: tauri::State<'_, Arc<EngineStartController>>,
) {
    controller.quit_other(&app, false);
}

#[tauri::command]
/// Ends the Nightfall that holds the port without letting it save, then starts the engine in its
/// place.
pub(crate) fn force_quit_other_engine(
    app: AppHandle,
    controller: tauri::State<'_, Arc<EngineStartController>>,
) {
    controller.quit_other(&app, true);
}

/// Runs the engine on background threads and exits the app when it stops.
fn start_engine(app: AppHandle, launch: EngineLaunch, port: PortReservation) {
    let EngineLaunch {
        log_config,
        runtime_config,
        web_ui,
        backend_stopped,
    } = launch;
    backend_stopped.store(false, Ordering::Release);
    std::thread::spawn(move || {
        // Start a Tokio runtime for the backend threads
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to create tokio runtime");

        let exit_code = rt.block_on(async {
            let desktop_quit =
                crate::desktop_shell::quit_handler(app.clone(), backend_stopped.clone());
            let bevy_task = tokio::task::spawn_blocking(move || {
                run_bevy_session(
                    "tauri-bevy-session",
                    log_config,
                    runtime_config,
                    port,
                    None,
                    web_ui,
                    Some(desktop_quit),
                )
            });
            monitor_bevy_session(bevy_task).await
        });

        backend_stopped.store(true, Ordering::Release);
        // After a clean exit, a downloaded update installs if the operator chose to restart
        // into it, or on any quit when automatic installs are on. Only a restart returns true.
        if exit_code == 0 && crate::updates::install_pending_update(&app) {
            return;
        }
        app.exit(exit_code);
    });
}

#[cfg(test)]
mod tests {
    use std::io::{Error, ErrorKind};

    use super::*;

    /// The web UI reads these field names, and a taken port is told apart from a refused one.
    #[test]
    fn unavailable_port_reaches_the_window_with_its_reason() {
        let taken = EngineStartStatus::port_unavailable(
            3030,
            &ErrorKind::AddrInUse.into(),
            Some(OtherEngine {
                showfile: Some("Friday night".to_string()),
            }),
            vec![PortHolder {
                pid: 1234,
                name: "nightfall-app".to_string(),
            }],
            Some(QuitFailure::Refused {
                details: "disk full".to_string(),
            }),
        );
        let json = serde_json::to_value(taken).unwrap();
        assert_eq!(json["phase"], "portUnavailable");
        assert_eq!(json["port"], 3030);
        assert_eq!(json["inUse"], true);
        assert_eq!(json["byNightfall"], true);
        assert_eq!(json["showfile"], "Friday night");
        assert_eq!(json["holders"][0]["pid"], 1234);
        assert_eq!(json["holders"][0]["name"], "nightfall-app");
        assert_eq!(json["quitFailure"]["reason"], "refused");
        assert_eq!(json["quitFailure"]["details"], "disk full");

        let refused = EngineStartStatus::port_unavailable(
            80,
            &Error::other("not allowed"),
            None,
            vec![],
            None,
        );
        let json = serde_json::to_value(refused).unwrap();
        assert_eq!(json["inUse"], false);
        assert_eq!(json["details"], "not allowed");
    }
}
