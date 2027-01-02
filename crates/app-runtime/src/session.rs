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
use nightfall_engine::prelude::{
    ClientEventSink, CommandError, CommandId, CommandOutcome, CommandResult,
    DISCRIMINATOR_NON_DROPPABLE, EngineClientMessage, ToastLevel, UiNotification,
    UiNotificationState, finish_command_in_world, request_graceful_exit,
};
use nightfall_websocket::{PortReservation, SharedWebUiAssets};

use crate::{
    process_policy::{apply_backend_thread_priority, pin_backend_thread_to_performance_core},
    shutdown::monitor_bevy_session,
    startup_commands::{STARTUP_CMDS_ENV, get_stdin, queue_startup_command},
    swap_orchestrator::{PendingWorldSwap, PendingWorldSwapRequest, SwapOrchestrator},
    world_factory::{
        WorldFactory, bootstrap_world_with_fallback, initial_world_bootstrap,
        queue_startup_ui_notifications,
    },
};

/// Run one Bevy session and replace its world atomically when showfiles change.
///
/// The backend server takes over `port`, which the caller reserved with
/// [`nightfall_websocket::reserve_port`]. When `web_ui` is supplied, the backend port also serves those built UI files so other
/// devices can load the interface from this machine.
pub fn run_bevy_session(
    thread_role: &'static str,
    log_config: LogConfig,
    runtime_config: RuntimeConfig,
    port: PortReservation,
    stdin_commands: Option<String>,
    web_ui: Option<SharedWebUiAssets>,
) {
    apply_backend_thread_priority(thread_role);

    let startup_commands = runtime_config.startup.commands.clone();
    crate::showfiles::library::initialize(runtime_config.showfiles_dir.clone());
    // A scripted start without a window has nobody to answer the conversion prompt, and its
    // commands expect the shows to be there.
    if web_ui.is_none() && (startup_commands.is_some() || stdin_commands.is_some()) {
        crate::showfiles::convert_library_unattended();
    }
    let bootstrap = initial_world_bootstrap(runtime_config.startup.sample_data);
    let mut factory =
        WorldFactory::for_config(log_config, runtime_config).with_port_reservation(port);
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

        // The world that started a save also has to report it, so a swap waits for the save while
        // frames keep running.
        if orchestrator
            .active_app()
            .world()
            .get_resource::<crate::showfiles::BackgroundShowfileWrite>()
            .is_some_and(|write| write.is_active())
        {
            std::thread::sleep(Duration::from_millis(1));
            continue;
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
            save_outgoing_show_draft(orchestrator.active_app_mut())
        };
        for request in pending_world_swap_requests {
            if matches!(request, PendingWorldSwap::CloseShowfile { .. })
                && let Some(error) = &outgoing_draft_save_error
            {
                let command_id = CommandId::from(request.correlation_id());
                if let Err(reason) = finish_command_in_world(
                    orchestrator.active_app_mut().world_mut(),
                    command_id,
                    CommandOutcome::failed(CommandError::new(
                        "showfile.close_failed",
                        format!("Cannot save the draft. The show stays open. {error}"),
                    )),
                ) {
                    tracing::error!(%reason, "Cannot report the failed close. The show stays open.");
                }
                continue;
            }
            match orchestrator.stage_and_swap_with_before_commit(
                &factory,
                request.bootstrap(),
                0,
                |active_app| {
                    complete_and_publish_world_swap_success(active_app, &request);
                },
            ) {
                Err(error) => {
                    tracing::error!(
                        "Failed to stage/swap world for {}: {}",
                        request.description(),
                        error
                    );
                    let command_id = CommandId::from(request.correlation_id());
                    if let Err(lifecycle_error) = finish_command_in_world(
                        orchestrator.active_app_mut().world_mut(),
                        command_id,
                        CommandOutcome::failed(CommandError::new(
                            "showfile.world_swap_failed",
                            error,
                        )),
                    ) {
                        tracing::error!(%command_id, %lifecycle_error, "world_swap_failure_completion_failed");
                    }
                }
                Ok(_previous_app) => {
                    if matches!(request, PendingWorldSwap::CloseShowfile { .. }) {
                        nightfall::clear_active_show_data_dir();
                    }
                    if let Some(error) = outgoing_draft_save_error.take() {
                        publish_outgoing_draft_save_failure(orchestrator.active_app(), &error);
                    }
                    queue_current_showfile_changed(orchestrator.active_app_mut(), &request);
                    publish_world_replaced(orchestrator.active_app());
                }
            }
        }

        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Saves the open show's draft before a world swap drops its world.
///
/// Opening, recovering or creating a show replaces the world, and the periodic autosave may
/// not have run since the last edit. Saving here, once per batch of swaps and after the
/// frame's systems have run, keeps every edit, as quit, shutdown and last-client disconnect
/// already do. A failed save does not stop the switch, so a broken drafts folder never traps
/// the operator in the current show. It is recorded in the outgoing world's draft save status,
/// which warns clients if the swap fails and that world stays, and returned so a swap that
/// succeeds can report it with [`publish_outgoing_draft_save_failure`].
pub(super) fn save_outgoing_show_draft(bevy_app: &mut App) -> Option<String> {
    use bevy_ecs::system::RunSystemOnce;

    /// Saves the draft of the current show when it differs from its clean snapshot.
    fn save_draft(
        mut draft: crate::showfiles::OpenShowDraft,
    ) -> Result<crate::showfiles::DraftSaveOutcome, String> {
        draft.save_if_dirty()
    }

    match bevy_app.world_mut().run_system_once(save_draft) {
        Ok(Ok(crate::showfiles::DraftSaveOutcome::NoShowOpen)) => None,
        Ok(Ok(outcome)) => {
            tracing::debug!(
                ?outcome,
                "Saved the outgoing show's draft before a world swap"
            );
            None
        }
        Ok(Err(error)) => {
            tracing::warn!("Failed to save the outgoing show's draft before a world swap: {error}");
            Some(error)
        }
        Err(error) => {
            tracing::warn!("Could not run the draft save before a world swap: {error}");
            Some(error.to_string())
        }
    }
}

/// Tells clients directly, once the switch has happened, that the previous show's draft could
/// not be saved before it.
///
/// The outgoing world's draft save status was dropped with it and the incoming world starts
/// with a clean one, so without this toast the operator would never hear of the lost edits.
fn publish_outgoing_draft_save_failure(bevy_app: &App, error: &str) {
    let Some(client_events) = bevy_app.world().get_resource::<ClientEventSink>() else {
        tracing::warn!("Failed to report the draft save failure; client event sink was missing");
        return;
    };
    let toast = UiNotification::sticky_toast(
        ToastLevel::Error,
        format!(
            "Couldn't save the previous show's draft before switching, so its edits since \
             the last save were lost: {error}"
        ),
    );
    client_events.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &EngineClientMessage::UiNotification(&toast),
    );
}

/// Completes and directly sends success before the current world is replaced.
///
/// The lifecycle messages written here belong to the outgoing world, which is
/// dropped immediately after this callback without another client-output
/// tick. The direct send is therefore the only transport delivery, not a
/// duplicate of the queued `CommandReply`.
pub(super) fn complete_and_publish_world_swap_success(
    bevy_app: &mut App,
    request: &PendingWorldSwap,
) {
    let result = CommandResult {
        command_id: CommandId::from(request.correlation_id()),
        outcome: CommandOutcome::succeeded(),
    };
    if let Err(error) = finish_command_in_world(
        bevy_app.world_mut(),
        result.command_id,
        result.outcome.clone(),
    ) {
        tracing::error!(command_id = %result.command_id, %error, "world_swap_success_completion_failed");
        return;
    }
    let Some(client_events) = bevy_app.world().get_resource::<ClientEventSink>() else {
        tracing::warn!(
            correlation_id = %request.correlation_id(),
            "Failed to publish world swap success; client event sink was missing"
        );
        return;
    };
    client_events.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &EngineClientMessage::CommandResult(&result),
    );
}

/// Queue a backend-confirmed current showfile change after a successful world swap.
pub(super) fn queue_current_showfile_changed(bevy_app: &mut App, _request: &PendingWorldSwap) {
    let current_showfile = bevy_app
        .world()
        .get_resource::<crate::showfiles::CurrentShowfile>()
        .and_then(|showfile| showfile.name().map(str::to_string));
    let Some(mut pending_ui_notifications) = bevy_app
        .world_mut()
        .get_resource_mut::<UiNotificationState>()
    else {
        tracing::error!("Failed to get UiNotificationState resource for current showfile change");
        return;
    };

    pending_ui_notifications.push(UiNotification::current_showfile_changed(current_showfile));
}

/// Tells connected clients that the world behind their unchanged connection was replaced.
///
/// Clients answer with the same state requests they send after connecting, so
/// the new world publishes one resync per client instead of an unrequested one.
pub(super) fn publish_world_replaced(bevy_app: &App) {
    let Some(client_events) = bevy_app.world().get_resource::<ClientEventSink>() else {
        tracing::warn!("Failed to publish world replacement; client event sink was missing");
        return;
    };
    client_events.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &EngineClientMessage::WorldReplaced,
    );
}

/// Runs the backend without a desktop shell and propagates fatal worker failures.
///
/// Exits before building a world when another program uses the backend port.
pub async fn run_headless(log_config: LogConfig, runtime_config: RuntimeConfig) {
    let port = runtime_config.server_port;
    let reservation = match nightfall_websocket::reserve_port(port) {
        Ok(reservation) => reservation,
        Err(error) => {
            tracing::error!(
                %error,
                "Port {port} is unavailable; stopping. Quit the program that uses it or set NIGHTFALL_PORT"
            );
            std::process::exit(1);
        }
    };

    let stdin_commands = get_stdin();

    spawn_exit_signal_listener();
    let bevy_task = tokio::task::spawn_blocking(move || {
        run_bevy_session(
            "bevy-session",
            log_config,
            runtime_config,
            reservation,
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
