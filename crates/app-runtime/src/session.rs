// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::time::Duration;

use bevy_app::{App, AppExit};
use nightfall_config::RuntimeConfig;
use nightfall_engine::logging::LogConfig;
use nightfall_engine::prelude::request_graceful_exit;
pub(super) use nightfall_showfile_storage::{
    complete_and_publish_world_swap_success, publish_world_replaced,
    queue_current_showfile_changed, save_outgoing_show_draft,
};
use nightfall_showfile_storage::{fail_world_swap, publish_outgoing_draft_save_failure};
use nightfall_websocket::prelude::SharedWebUiAssets;

use crate::{
    process_policy::{apply_backend_thread_priority, pin_backend_thread_to_performance_core},
    shutdown::monitor_bevy_session,
    startup_commands::{STARTUP_CMDS_ENV, get_stdin, queue_startup_command},
    swap_orchestrator::{PendingWorldSwapRequest, SwapOrchestrator},
    world_factory::{
        WorldFactory, bootstrap_world_with_fallback, initial_world_bootstrap,
        queue_startup_ui_notifications,
    },
};

/// Run one Bevy session and replace its world atomically when showfiles change.
///
/// When `web_ui` is supplied, the backend port also serves those built UI files so other
/// devices can load the interface from this machine.
pub fn run_bevy_session(
    thread_role: &'static str,
    log_config: LogConfig,
    runtime_config: RuntimeConfig,
    stdin_commands: Option<String>,
    web_ui: Option<SharedWebUiAssets>,
) {
    apply_backend_thread_priority(thread_role);

    let bootstrap = initial_world_bootstrap(runtime_config.startup.sample_data);
    let startup_commands = runtime_config.startup.commands.clone();
    let mut factory = WorldFactory::for_config(log_config, runtime_config);
    if let Some(web_ui) = web_ui {
        factory = factory.with_web_ui(web_ui);
    }
    let (mut bevy_app, startup_ui_notifications) = match bootstrap_world_with_fallback(
        |selected_bootstrap| factory.build(selected_bootstrap),
        bootstrap,
    ) {
        Ok(result) => result,
        Err(error) => {
            tracing::error!("Failed to bootstrap world: {}", error);
            return;
        }
    };
    if let Err(error) = crate::world_factory::persist_pending_sample_draft(&mut bevy_app) {
        tracing::error!("Failed to install sample show media: {error}");
        return;
    }
    pin_backend_thread_to_performance_core(thread_role);
    queue_startup_ui_notifications(&mut bevy_app, startup_ui_notifications);

    // Send startup commands through EngineCommand::Eval so they go through
    // the same scheduling pipeline as WebSocket/WebUI commands.
    if let Some(cmd_str) = startup_commands {
        queue_startup_command(&mut bevy_app, STARTUP_CMDS_ENV, cmd_str);
    }

    // Read command string from stdin when piped.
    if let Some(cmd_str) = stdin_commands {
        queue_startup_command(&mut bevy_app, "stdin", cmd_str);
    }

    bevy_app.set_runner(move |app| run_world_swap_session_loop(app, factory));
    let exit = bevy_app.run();
    tracing::debug!(?exit, "Bevy thread exiting");
}

/// Custom Bevy runner that preserves `app.run()` entrypoints while orchestrating world swaps.
pub(super) fn run_world_swap_session_loop(initial_app: App, factory: WorldFactory) -> AppExit {
    let mut orchestrator = SwapOrchestrator::new(initial_app);
    let diagnostic_requests = crate::diagnostic_showfile::register_requests();
    let live_state_requests = crate::systems::backup_mirror::register_live_state_requests();

    loop {
        orchestrator.active_app_mut().update();
        crate::diagnostic_showfile::respond_to_requests(
            &diagnostic_requests,
            orchestrator.active_app_mut().world_mut(),
        );
        crate::systems::backup_mirror::respond_to_live_state_requests(
            &live_state_requests,
            orchestrator.active_app_mut().world_mut(),
        );

        if let Some(exit) = orchestrator.active_app().should_exit() {
            return exit;
        }

        let pending_world_swap_requests = orchestrator
            .active_app_mut()
            .world_mut()
            .get_resource_mut::<PendingWorldSwapRequest>()
            .map(|mut pending| pending.take_requests())
            .unwrap_or_default();
        let mut outgoing_draft_save_error = if pending_world_swap_requests.is_empty() {
            None
        } else {
            save_outgoing_show_draft(orchestrator.active_app_mut().world_mut())
        };
        for request in pending_world_swap_requests {
            match orchestrator.stage_and_swap_with_before_commit(
                &factory,
                crate::swap_orchestrator::swap_bootstrap(&request),
                0,
                |active_app| {
                    complete_and_publish_world_swap_success(active_app.world_mut(), &request);
                },
            ) {
                Err(error) => {
                    fail_world_swap(orchestrator.active_app_mut().world_mut(), &request, error);
                }
                Ok(_previous_app) => {
                    if let Some(error) = outgoing_draft_save_error.take() {
                        publish_outgoing_draft_save_failure(
                            orchestrator.active_app().world(),
                            &error,
                        );
                    }
                    queue_current_showfile_changed(orchestrator.active_app_mut().world_mut());
                    publish_world_replaced(orchestrator.active_app().world());
                }
            }
        }

        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Runs the backend without a desktop shell and propagates fatal worker failures.
pub async fn run_headless(log_config: LogConfig, runtime_config: RuntimeConfig) {
    let stdin_commands = get_stdin();

    spawn_exit_signal_listener();
    let bevy_task = tokio::task::spawn_blocking(move || {
        run_bevy_session(
            "bevy-session",
            log_config,
            runtime_config,
            stdin_commands,
            None,
        )
    });
    let exit_code = monitor_bevy_session(bevy_task).await;
    if exit_code != 0 {
        std::process::exit(exit_code);
    }
}

/// Turns Ctrl+C and termination signals into a graceful backend exit that saves the draft.
///
/// A second signal exits immediately, so an operator is never stuck behind a slow save.
fn spawn_exit_signal_listener() {
    tokio::spawn(async {
        loop {
            if let Err(error) = wait_for_exit_signal().await {
                tracing::warn!(%error, "Could not listen for termination signals");
                return;
            }
            if !request_graceful_exit("termination signal") {
                tracing::warn!("Second termination signal; exiting without saving");
                std::process::exit(130);
            }
        }
    });
}

/// Waits for Ctrl+C, or on Unix also for the SIGTERM that service managers send.
async fn wait_for_exit_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}
