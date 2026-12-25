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
use nightfall_websocket::{PortReservation, SharedWebUiAssets};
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
    /// Another Nightfall was asked to quit, and its port is awaited.
    QuittingOther,
    /// The port can't be used, so no engine runs until the operator tries again.
    PortUnavailable {
        port: u16,
        /// Whether another program holds the port, rather than this computer refusing it.
        in_use: bool,
        /// Whether that program is a Nightfall that responds, so it can be asked to quit.
        by_nightfall: bool,
        /// Why the other Nightfall didn't quit when it was asked to.
        quit_error: Option<String>,
        /// The system's reason.
        details: String,
    },
    /// The engine owns its port, so windows may connect to it.
    Started,
}

impl EngineStartStatus {
    /// Describes a failure to reserve `port`, held by a responding Nightfall if `by_nightfall`.
    fn port_unavailable(
        port: u16,
        error: &std::io::Error,
        by_nightfall: bool,
        quit_error: Option<String>,
    ) -> Self {
        Self::PortUnavailable {
            port,
            in_use: error.kind() == std::io::ErrorKind::AddrInUse,
            by_nightfall,
            quit_error,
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
    /// The other copy saves its draft first and is never forced to stop, so it can refuse. Does
    /// nothing while a try is under way or once the engine started.
    fn quit_other(self: &Arc<Self>, app: &AppHandle) {
        let Some(launch) = self.lock().waiting.take() else {
            return;
        };
        self.publish(app, EngineStartStatus::QuittingOther, None);
        let controller = self.clone();
        let app = app.clone();
        std::thread::spawn(move || {
            let port = launch.runtime_config.server_port;
            tracing::info!("Asking the other Nightfall on port {port} to quit");
            let (reserved, quit_error) = match block_on(nightfall_websocket::request_engine_quit(
                port,
            )) {
                Ok(()) => {
                    let reserved = nightfall_websocket::reserve_port_after_quit(port);
                    let still_open = reserved.is_err().then(|| {
                        "It is taking too long to close. You may have to force it to quit."
                            .to_string()
                    });
                    (reserved, still_open)
                }
                Err(error) => {
                    tracing::warn!(%error, "The other Nightfall didn't quit; checking the port again");
                    (nightfall_websocket::reserve_port(port), Some(error))
                }
            };
            controller.finish(&app, launch, reserved, quit_error);
        });
    }

    /// Starts the engine on the reserved port, or keeps `launch` and tells the windows why not.
    fn finish(
        &self,
        app: &AppHandle,
        launch: EngineLaunch,
        reserved: std::io::Result<PortReservation>,
        quit_error: Option<String>,
    ) {
        match reserved {
            Ok(reservation) => {
                start_engine(app.clone(), launch, reservation);
                self.publish(app, EngineStartStatus::Started, None);
            }
            Err(error) => {
                let port = launch.runtime_config.server_port;
                tracing::error!(%error, "Port {port} is unavailable; engine not started, asking whether to try again");
                let by_nightfall = error.kind() == std::io::ErrorKind::AddrInUse
                    && block_on(nightfall_websocket::is_engine_running(port));
                let status =
                    EngineStartStatus::port_unavailable(port, &error, by_nightfall, quit_error);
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
    controller.quit_other(&app);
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
            let bevy_task = tokio::task::spawn_blocking(move || {
                run_bevy_session(
                    "tauri-bevy-session",
                    log_config,
                    runtime_config,
                    port,
                    None,
                    web_ui,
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
            true,
            Some("disk full".to_string()),
        );
        let json = serde_json::to_value(taken).unwrap();
        assert_eq!(json["phase"], "portUnavailable");
        assert_eq!(json["port"], 3030);
        assert_eq!(json["inUse"], true);
        assert_eq!(json["byNightfall"], true);
        assert_eq!(json["quitError"], "disk full");

        let refused =
            EngineStartStatus::port_unavailable(80, &Error::other("not allowed"), false, None);
        let json = serde_json::to_value(refused).unwrap();
        assert_eq!(json["inUse"], false);
        assert_eq!(json["details"], "not allowed");
    }
}
