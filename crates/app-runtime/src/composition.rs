// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::time::Duration;

use bevy_app::{ScheduleRunnerPlugin, TaskPoolOptions, TaskPoolThreadAssignmentPolicy, prelude::*};
use bevy_diagnostic::{EntityCountDiagnosticsPlugin, FrameCountPlugin, FrameTimeDiagnosticsPlugin};
use bevy_ecs::prelude::*;
use bevy_state::{app::AppExtStates, condition::in_state};
use bevy_time::{TimePlugin, prelude::*};
use nightfall_actions::ActionInvocationHandling;
use nightfall_config::RuntimeConfig;
use nightfall_engine::logging::LogConfig;
use nightfall_engine::prelude::*;
use nightfall_framepace::prelude::*;
use nightfall_io::{IoRuntimeSettings, TransportRuntimePolicy, sanitize_dmx_output_rate_hz};

use crate::{
    engine_log_time::EngineLogTimePlugin,
    plugin_groups,
    shutdown::handle_process_shutdown_request,
    swap_orchestrator::{CommandProcessingState, PendingWorldSwapRequest, RuntimeOutputState},
    systems,
    world_factory::WorldFactory,
};

/// System set for loading, saving, and snapshotting showfile state after domain updates.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct ShowfileHandling;

const PERIODIC_DRAFT_AUTOSAVE_INTERVAL: Duration = Duration::from_secs(60);

/// Lowest rate regular engine frames run at, however low the DMX output rate is set, so client
/// state and timeline playback stay responsive.
const MIN_ENGINE_FRAME_RATE_HZ: u32 = 30;

/// Repeating timer that controls best-effort background showfile draft autosaves.
#[derive(Resource, Debug)]
pub(super) struct PeriodicDraftAutosaveTimer {
    timer: Timer,
}

impl Default for PeriodicDraftAutosaveTimer {
    /// Create a one-minute repeating timer for periodic draft autosave checks.
    fn default() -> Self {
        Self {
            timer: Timer::new(PERIODIC_DRAFT_AUTOSAVE_INTERVAL, TimerMode::Repeating),
        }
    }
}

/// Match the browser's former projection after installs, show switches and rescans.
#[cfg(all(test, feature = "gdtf-share"))]
#[test]
fn share_inventory_follows_the_active_library() {
    use nightfall_fixture_library::FixtureLibraryManager;
    use nightfall_gdtf_import::testing::{GdtfBuilder, GeometrySpec};
    use nightfall_show_assets::prelude::*;
    let dir = tempfile::tempdir().unwrap();
    let installed = dir.path().join("installed");
    let mut manager = FixtureLibraryManager::with_path(installed.clone()).unwrap();
    let profile = |revision: &str| {
        GdtfBuilder::new("Maker", "Wash")
            .geometry(GeometrySpec::generic("Base"))
            .fixture_type_id("4a3b1e36-0000-4000-8000-000000000001")
            .revision(revision)
    };
    assert!(share_entries(&manager).is_empty());
    profile("Unlisted")
        .fixture_type_id("00000000-0000-0000-0000-000000000000")
        .write_to(&installed.join("no-id.gdtf"));
    profile("New").write_to(&installed.join("new.gdtf"));
    manager.scan().unwrap();
    let first = share_entries(&manager);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].revision.as_deref(), Some("New"));
    let draft = dir.path().join("Tour").join(DRAFT_DIR);
    let source = dir.path().join("previous.gdtf");
    profile("Old").write_to(&source);
    ShowAssets::at(&draft)
        .change(|writer| writer.add_file("fixtures/wash.gdtf", &source))
        .unwrap();
    manager.set_showfile_directory(Some(draft)).unwrap();
    let both = share_entries(&manager);
    assert_eq!(both.len(), 2);
    assert!(
        both.iter()
            .any(|entry| entry.revision.as_deref() == Some("Old")
                && entry.asset_etag != first[0].asset_etag)
    );
    manager.set_showfile_directory(None).unwrap();
    assert_eq!(share_entries(&manager), first);
}

impl PeriodicDraftAutosaveTimer {
    /// Advance the timer and return whether a draft autosave check is due.
    pub(super) fn tick(&mut self, delta: Duration) -> bool {
        self.timer.tick(delta);
        self.timer.just_finished()
    }
}

/// Builds the backend Bevy application from typed startup configuration.
pub fn init_bevy(log_config: LogConfig, runtime_config: RuntimeConfig) -> App {
    let factory = WorldFactory::for_config(log_config, runtime_config);
    init_bevy_with_transport_policy(
        factory.log_config,
        factory.transport_policy,
        &factory.runtime_config,
        &factory.client_transport,
    )
}

/// Process-scoped client transport shared by every world a backend session builds.
///
/// Keeping the bridge channels and the websocket server outside any one world
/// lets showfile loads replace the world without disconnecting clients.
#[derive(Clone, Default)]
pub(super) struct ClientTransport {
    bridge: SharedClientBridge,
    websocket: nightfall_websocket::prelude::WebsocketHost,
}

impl ClientTransport {
    /// Gives the shared backend server the identity its host started it with, if any.
    #[must_use]
    pub(super) fn with_engine_id(self, engine_id: Option<String>) -> Self {
        Self {
            websocket: self.websocket.with_engine_id(engine_id),
            ..self
        }
    }

    /// Lets the shared backend server take over the port its host reserved.
    #[must_use]
    pub(super) fn with_port_reservation(
        self,
        reservation: nightfall_websocket::PortReservation,
    ) -> Self {
        Self {
            websocket: self.websocket.with_port_reservation(reservation),
            ..self
        }
    }

    /// Serves the built web UI from the shared backend server once it starts.
    #[must_use]
    pub(super) fn with_web_ui(
        self,
        assets: nightfall_websocket::prelude::SharedWebUiAssets,
    ) -> Self {
        Self {
            websocket: self.websocket.with_web_ui(assets),
            ..self
        }
    }
}

/// Builds and configures a Bevy app with process-scoped runtime settings.
pub(super) fn init_bevy_with_transport_policy(
    log_config: LogConfig,
    transport_policy: TransportRuntimePolicy,
    runtime_config: &RuntimeConfig,
    client_transport: &ClientTransport,
) -> App {
    tracing::debug!("Initializing...");
    tracing::debug!(
        path = %std::env::current_dir()
            .expect("failed to obtain working dir")
            .display(),
        "working directory"
    );

    let mut app = App::new();
    app.insert_resource(client_transport.bridge.clone());
    app.insert_resource(client_transport.websocket.clone());
    app.insert_resource(transport_policy);
    app.insert_resource(native_runtime_capabilities(
        runtime_config,
        transport_policy,
    ));
    app.insert_resource(PendingWorldSwapRequest::default());
    app.insert_resource(crate::showfiles::CurrentShowfile::default());
    app.add_plugins((
        // See https://bevy-cheatbook.github.io/setup/perf.html
        // Defaults split threads between compute (system), async, asset I/O - we are compute heavy
        TaskPoolPlugin {
            task_pool_options: TaskPoolOptions {
                compute: TaskPoolThreadAssignmentPolicy {
                    // set the minimum # of compute threads to the total number of available threads
                    min_threads: bevy_tasks::available_parallelism(),
                    max_threads: usize::MAX, // unlimited max threads
                    percent: 1.0,            // this value is irrelevant in this case
                    on_thread_spawn: None,
                    on_thread_destroy: None,
                },
                ..Default::default()
            },
        },
        FrameCountPlugin,
        TimePlugin,
        // 1ms delay between Update runs to ease CPU
        ScheduleRunnerPlugin::run_loop(Duration::from_millis(1)),
    ));
    app.add_plugins(EngineLogTimePlugin);

    app.add_plugins((
        FrameTimeDiagnosticsPlugin::default(),
        EntityCountDiagnosticsPlugin::default(),
    ));
    app.add_plugins(FramepacePlugin);
    app.world_mut().resource_mut::<FramepaceSettings>().limiter =
        Limiter::Manual(engine_frame_interval(&IoRuntimeSettings::default()));

    app.add_plugins(plugin_groups::NativePlugins {
        websocket_port: runtime_config.server_port,
        log_config,
        timeline_audio_enabled: runtime_config.timeline_audio_enabled,
        outputs: plugin_groups::OutputPlugins {
            network_output_enabled: transport_policy.allow_network_output,
        },
        inputs: plugin_groups::InputPlugins {
            network_input_enabled: transport_policy.allow_network_input,
            osc_bind_addr: runtime_config.osc_bind_addr,
            midi_input_port: runtime_config.midi_input_port.clone(),
        },
    });
    crate::showfiles::media::install(&mut app);
    crate::showfiles::register_showfile_http_routes(
        &mut app
            .world_mut()
            .resource_mut::<nightfall_websocket::prelude::HttpRouteRegistry>(),
    );
    systems::backup_mirror::register_backup_http_routes(
        &mut app
            .world_mut()
            .resource_mut::<nightfall_websocket::prelude::HttpRouteRegistry>(),
    );
    #[cfg(feature = "beat-detection")]
    crate::beat_model_http::register_routes(
        &mut app
            .world_mut()
            .resource_mut::<nightfall_websocket::prelude::HttpRouteRegistry>(),
    );
    #[cfg(feature = "gdtf-share")]
    register_gdtf_share_routes(&mut app, runtime_config.system_keychain_enabled);
    crate::diagnostic_http::register_routes(
        &mut app
            .world_mut()
            .resource_mut::<nightfall_websocket::prelude::HttpRouteRegistry>(),
    );
    crate::error_reports::register_routes(
        &mut app
            .world_mut()
            .resource_mut::<nightfall_websocket::prelude::HttpRouteRegistry>(),
    );

    app.init_resource::<crate::showfiles::ShowfileCleanSnapshotHash>();
    app.init_resource::<PeriodicDraftAutosaveTimer>();
    app.init_resource::<crate::showfiles::BackgroundShowfileWrite>();
    app.init_resource::<crate::showfiles::DraftSaveStatus>();
    app.add_resource_feed::<crate::showfiles::DraftSaveStatus>();
    app.insert_state(CommandProcessingState::Running);
    app.insert_state(RuntimeOutputState::Running);

    app.configure_sets(
        Update,
        (
            InputHandling.run_if(in_state(CommandProcessingState::Running)),
            ActionInvocationHandling
                .run_if(in_state(CommandProcessingState::Running))
                .after(InputHandling)
                .before(CommandApplication),
            // Saves see settings changed by this frame's commands.
            ShowfileHandling
                .run_if(in_state(CommandProcessingState::Running))
                .after(CommandApplication)
                .after(SettingsSync),
            ObjectChangePublication
                .run_if(in_state(CommandProcessingState::Running))
                .after(ShowfileHandling),
        ),
    );
    app.configure_sets(
        ApplyCommands,
        EventHandling.run_if(in_state(CommandProcessingState::Running)),
    );
    app.configure_sets(
        Render,
        (
            ClientOutput.run_if(in_state(RuntimeOutputState::Running)),
            DmxOutput.run_if(in_state(RuntimeOutputState::Running)),
        ),
    );
    app.configure_sets(
        PostUpdate,
        ClientFeedback.run_if(in_state(RuntimeOutputState::Running)),
    );

    {
        let mut settings = app.world_mut().resource_mut::<IoRuntimeSettings>();
        settings.network_output_enabled = transport_policy.allow_network_output;
        settings.network_input_enabled = transport_policy.allow_network_input;
        settings.usb_output_enabled = transport_policy.allow_usb_output;
    }

    // A backup accepts opening a show, which ends its role, rather than leaving the operator
    // stuck on the copied show.
    for command_type in systems::backup_mirror::SHOW_LOAD_COMMANDS {
        allow_command_while_read_only(
            &mut app,
            nightfall_showfile::ShowfileCommand::COMMAND_MODULE,
            command_type,
        );
    }

    // event handling - plugins add more here
    app.add_systems(
        Update,
        (
            // event generation based on showfile
            systems::backup_mirror::leave_backup_role_for_show_loads,
            crate::showfiles::record_finished_showfile_write,
            crate::showfiles::handle_events.run_if(disk_storage_available),
            bevy_ecs::schedule::ApplyDeferred,
            systems::deleted_object_instances::release_deleted_object_instances,
            systems::quit_event::handle_events,
            systems::backup_mirror::load_mirrored_showfiles,
            systems::backup_mirror::close_copied_shows,
            handle_periodic_draft_autosave,
            save_draft_when_last_client_disconnects,
            handle_process_shutdown_request,
        )
            .chain()
            .in_set(ShowfileHandling),
    );
    app.add_systems(
        Update,
        systems::backup_mirror::remember_failover_show
            .run_if(disk_storage_available)
            .run_if(in_state(AppState::Ready)),
    );
    app.add_systems(
        Update,
        sync_frame_rate_with_dmx_output
            .after(ShowfileHandling)
            .run_if(resource_changed::<IoRuntimeSettings>),
    );
    app.add_systems(
        Update,
        crate::showfiles::mirror_draft_save_status
            .after(ShowfileHandling)
            .run_if(resource_changed::<crate::showfiles::DraftSaveStatus>),
    );

    app
}

/// Paces regular engine frames from the showfile's DMX output rate.
///
/// Runs whenever IO settings change, which includes a showfile load replacing them.
fn sync_frame_rate_with_dmx_output(
    settings: Res<IoRuntimeSettings>,
    mut framepace: ResMut<FramepaceSettings>,
) {
    let limiter = Limiter::Manual(engine_frame_interval(&settings));
    if framepace.limiter != limiter {
        tracing::debug!(
            output_rate_hz = settings.dmx_output_rate_hz,
            ?limiter,
            "Engine frame rate follows DMX output rate"
        );
        framepace.limiter = limiter;
    }
}

/// Returns the regular engine frame period for the configured DMX output rate.
///
/// This is the output interval itself, or an equal division of it when the output rate is below
/// [`MIN_ENGINE_FRAME_RATE_HZ`], so every output tick still coincides with an engine frame on
/// the shared tick grid.
fn engine_frame_interval(settings: &IoRuntimeSettings) -> Duration {
    let output_rate_hz = sanitize_dmx_output_rate_hz(settings.dmx_output_rate_hz);
    settings.dmx_output_interval() / MIN_ENGINE_FRAME_RATE_HZ.div_ceil(output_rate_hz)
}

/// Registers the GDTF Share routes, installing fixtures into the fixture library folder and
/// saving the GDTF Share fixture list next to it.
///
/// Without a library folder GDTF Share stays off and the UI reports it unavailable. The sign-in
/// is kept in the system keychain only when `system_keychain` is set.
#[cfg(feature = "gdtf-share")]
fn register_gdtf_share_routes(app: &mut App, system_keychain: bool) {
    let library_dir = match nightfall_fixture_library::FixtureLibraryManager::get_library_path() {
        Ok(library_dir) => library_dir,
        Err(error) => {
            tracing::error!(%error, "GDTF Share is unavailable");
            return;
        }
    };
    let inventory = nightfall_gdtf_share::updates::Inventory::default();
    let publisher = inventory.clone();
    app.add_systems(
        PostUpdate,
        (move |library: Res<nightfall_fixture_library::FixtureLibraryManager>| {
            if library.is_changed() {
                publisher.replace(share_entries(&library));
            }
        })
        .before(ClientFeedback),
    );
    nightfall_gdtf_share::register_routes(
        &mut app
            .world_mut()
            .resource_mut::<nightfall_websocket::prelude::HttpRouteRegistry>(),
        nightfall_gdtf_share::GdtfShareFolders {
            catalog_file: library_dir
                .with_file_name(nightfall_gdtf_share::catalog::CATALOG_FILE_NAME),
            library_dir,
        },
        system_keychain,
        inventory,
    );
}

/// Use the same revision set as fixture discovery, including profiles stored in the open show.
#[cfg(feature = "gdtf-share")]
fn share_entries(
    library: &nightfall_fixture_library::FixtureLibraryManager,
) -> Vec<nightfall_gdtf_share::updates::GdtfShareLibraryFixture> {
    library
        .list_fixtures()
        .into_iter()
        .filter_map(|profile| {
            let nightfall_fixture_library::FixtureSource::Gdtf(metadata) = &profile.source else {
                return None;
            };
            Some(nightfall_gdtf_share::updates::GdtfShareLibraryFixture {
                asset_etag: profile.revision.clone(),
                fixture_type_id: metadata
                    .fixture_type_id
                    .clone()
                    .filter(|id| !id.is_empty())?,
                revision: metadata.revision.clone(),
            })
        })
        .collect()
}

/// Derive the client-visible native capability snapshot from build features and host policy.
fn native_runtime_capabilities(
    runtime_config: &RuntimeConfig,
    transport_policy: TransportRuntimePolicy,
) -> RuntimeCapabilities {
    RuntimeCapabilities {
        runtime_mode: RuntimeMode::Native,
        experimental_flows: runtime_config.experimental_flows,
        disk_storage: true,
        fixture_library: if cfg!(feature = "fixture-library") {
            LibraryCapability::Native
        } else {
            LibraryCapability::Unavailable
        },
        object_library: if cfg!(feature = "object-library") {
            LibraryCapability::Native
        } else {
            LibraryCapability::Unavailable
        },
        fx_modules: FxModuleCapability::Native,
        timeline_audio: if cfg!(feature = "audio") && runtime_config.timeline_audio_enabled {
            TimelineAudioCapability::Native
        } else {
            TimelineAudioCapability::Unavailable
        },
        midi_input: cfg!(feature = "midi"),
        osc_input: cfg!(feature = "osc"),
        network_dmx_input: (cfg!(feature = "artnet") || cfg!(feature = "sacn"))
            && transport_policy.allow_network_input,
        network_dmx_output: (cfg!(feature = "artnet") || cfg!(feature = "sacn"))
            && transport_policy.allow_network_output,
        usb_dmx_output: cfg!(feature = "usb") && transport_policy.allow_usb_output,
        gdtf_share: cfg!(feature = "gdtf-share"),
    }
}

/// Starts saving a dirty working draft whenever the periodic autosave interval elapses.
///
/// The files are written in the background. The result is recorded in
/// [`crate::showfiles::DraftSaveStatus`], which clients follow to warn the operator while
/// saves fail.
pub(super) fn handle_periodic_draft_autosave(
    mut draft: crate::showfiles::OpenShowDraft,
    time: Res<Time>,
    mut autosave_timer: ResMut<PeriodicDraftAutosaveTimer>,
) {
    if autosave_timer.tick(time.delta()) && !is_process_shutdown_requested() {
        draft.start_saving_if_dirty();
    }
}

/// Starts saving a dirty working draft once the last connected client closes.
///
/// With no client left, nobody can save from a UI, so the backend keeps the work in the draft
/// itself. A tab closing while another stays open saves nothing. Saves use the panel layout
/// from the showfile's last explicit save, because each client arranges its own panels. The
/// result is recorded in [`crate::showfiles::DraftSaveStatus`], which the next client to
/// connect receives.
pub(super) fn save_draft_when_last_client_disconnects(
    mut draft: crate::showfiles::OpenShowDraft,
    mut disconnects: MessageReader<LastClientDisconnected>,
) {
    if disconnects.read().count() == 0 || is_process_shutdown_requested() {
        return;
    }
    tracing::info!("Saving the showfile draft after the last client disconnected");
    draft.start_saving_if_dirty();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the engine frame period for a DMX output rate.
    fn frame_interval(rate_hz: u32) -> Duration {
        engine_frame_interval(&IoRuntimeSettings {
            dmx_output_rate_hz: rate_hz,
            ..Default::default()
        })
    }

    /// Engine frames match the output interval at 30 Hz and above, so the two share grid ticks.
    #[test]
    fn engine_frames_match_output_rate_at_or_above_floor() {
        for rate_hz in [30, 44, 60] {
            assert_eq!(
                frame_interval(rate_hz),
                nightfall_io::dmx_output_interval(rate_hz)
            );
        }
    }

    /// Below 30 Hz the engine runs an equal division of the output interval, at least 30 fps.
    #[test]
    fn engine_frames_divide_low_output_rates() {
        assert_eq!(
            frame_interval(10),
            nightfall_io::dmx_output_interval(10) / 3
        );
        assert_eq!(frame_interval(1), nightfall_io::dmx_output_interval(1) / 30);
        assert_eq!(
            frame_interval(25),
            nightfall_io::dmx_output_interval(25) / 2
        );
    }
}
