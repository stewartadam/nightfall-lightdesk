// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use bevy_app::App;
use bevy_ecs::resource::Resource;
use bevy_state::app::AppExtStates;
use nightfall_config::RuntimeConfig;
use nightfall_controls::prelude::{Master, add_default_show_masters};
use nightfall_engine::logging::LogConfig;
use nightfall_engine::prelude::{
    AppState, DataProvider, ToastLevel, UiNotification, UiNotificationState,
};
use nightfall_io::TransportRuntimePolicy;
use nightfall_websocket::prelude::SharedWebUiAssets;

use crate::{
    composition::{ClientTransport, init_bevy_with_transport_policy},
    sample_data,
    showfiles::{DecodedShowfile, PendingDraftMount, read_and_validate_showfile},
};

/// Marks an in-memory sample world whose draft and bundled media must be installed before runtime starts.
#[derive(Resource)]
pub(super) struct PendingSampleDraft(std::path::PathBuf);

/// Initial world bootstrap source when creating a fresh Bevy app instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorldBootstrap {
    /// Start a blank show that holds only the default global masters.
    Empty {
        /// Optional named `.nightfall-show` folder associated with the empty world.
        showfile_name: Option<String>,
    },
    /// Seed sample entities into the fresh world.
    SampleData {
        /// Optional name for a sample show and its initial draft.
        showfile_name: Option<String>,
    },
    /// Load persisted showfile data into the fresh world.
    Showfile {
        /// Logical showfile name used as the destination for explicit saves.
        name: Option<String>,
        /// Storage location to read while bootstrapping the world.
        source: std::path::PathBuf,
    },
}

/// What to put in the new world, including the show data already read from disk.
pub(super) enum ResolvedBootstrap {
    New {
        name: Option<String>,
        seeded: bool,
    },
    Load {
        name: Option<String>,
        show: Box<DecodedShowfile>,
    },
}

impl WorldBootstrap {
    /// Read the requested show first so a damaged file fails before any plugins start.
    pub(super) fn resolve(self) -> Result<ResolvedBootstrap, String> {
        Ok(match self {
            Self::Empty { showfile_name } => ResolvedBootstrap::New {
                name: showfile_name,
                seeded: false,
            },
            Self::SampleData { showfile_name } => ResolvedBootstrap::New {
                name: showfile_name,
                seeded: true,
            },
            Self::Showfile { name, source } => ResolvedBootstrap::Load {
                show: Box::new(read_and_validate_showfile(&source)?),
                name,
            },
        })
    }
}

/// Stop sending the old show's DMX when switching shows or returning to the welcome screen.
pub(super) fn activate_dmx_publishers(_app: &App) {
    #[cfg(feature = "artnet")]
    nightfall_output_artnet::activate_output(_app.world());
    #[cfg(feature = "sacn")]
    nightfall_output_sacn::activate_output(_app.world());
    #[cfg(feature = "usb")]
    nightfall_output_usb::activate_usb_output(_app.world());
}

/// A new world and its draft, ready to replace the open show if loading succeeds.
pub(super) struct StagedWorld {
    pub(super) app: App,
    draft_mount: Option<PendingDraftMount>,
    opens_show: bool,
}

impl StagedWorld {
    /// Start using the new draft and apply the backup settings before the new world
    /// can send DMX. Closing a show stops the old output and leaves no draft open.
    pub(super) fn activate(mut self, outgoing: Option<&mut App>) -> Result<App, String> {
        let opens_local_show = self
            .draft_mount
            .as_ref()
            .is_some_and(|draft_mount| !draft_mount.failover);
        if let Some(draft_mount) = self.draft_mount {
            let _draft_dir = draft_mount.mount()?;
            #[cfg(feature = "fixture-library")]
            if let Some(mut library) =
                self.app
                    .world_mut()
                    .get_resource_mut::<nightfall_fixture_library::manager::FixtureLibraryManager>()
            {
                library.follow_show(&_draft_dir);
            }
        } else if !self.opens_show {
            nightfall::pause_asset_uploads().switch_show_storage(None, false);
        }
        if opens_local_show
            && let Some(previous) = outgoing
            && let Some(notification) =
                crate::systems::backup_mirror::leave_for_committed_show(previous.world_mut())
        {
            queue_startup_ui_notifications(&mut self.app, vec![notification]);
        }
        nightfall_backup::apply_stored_backup_role(self.app.world_mut());
        activate_dmx_publishers(&self.app);
        self.app.insert_state(if self.opens_show {
            AppState::Ready
        } else {
            AppState::Initializing
        });
        Ok(self.app)
    }
}

/// Builds fresh app worlds with deterministic startup configuration.
///
/// A `WorldFactory` can be reused to create multiple isolated worlds that
/// share the same process-scoped transport permissions and client transport,
/// so clients stay connected while one world replaces another.
#[derive(Clone)]
pub struct WorldFactory {
    pub(super) log_config: LogConfig,
    pub(super) transport_policy: TransportRuntimePolicy,
    pub(super) runtime_config: RuntimeConfig,
    pub(super) client_transport: ClientTransport,
    /// Host telemetry preferences shared by every world; `None` for tests and offline tools,
    /// which must never read or write the operator's real choices.
    pub(super) telemetry: Option<crate::telemetry::TelemetryHost>,
}

impl WorldFactory {
    /// Builds a world factory from typed runtime configuration.
    pub fn for_config(log_config: LogConfig, runtime_config: RuntimeConfig) -> Self {
        Self {
            log_config,
            transport_policy: TransportRuntimePolicy::new(
                runtime_config.transports.network_output_enabled,
                runtime_config.transports.network_input_enabled,
                runtime_config.transports.usb_output_enabled,
            ),
            client_transport: ClientTransport::default()
                .with_engine_id(runtime_config.engine_id.clone()),
            runtime_config,
            telemetry: crate::telemetry::TelemetryHost::load(),
        }
    }

    /// Build a world factory with explicit process transport permissions.
    ///
    /// Tests and offline tools use this constructor, so timeline audio output stays
    /// muted: driving a sample-data timeline must never play through the host speakers.
    /// Saved accounts stay in memory for the same reason, so a test never reads the
    /// developer's keychain or raises its access prompt.
    pub fn new(
        log_config: LogConfig,
        network_output_enabled: bool,
        network_input_enabled: bool,
        usb_output_enabled: bool,
    ) -> Self {
        let runtime_config = RuntimeConfig {
            timeline_audio_enabled: false,
            system_keychain_enabled: false,
            ..RuntimeConfig::default()
        };
        Self {
            log_config,
            transport_policy: TransportRuntimePolicy::new(
                network_output_enabled,
                network_input_enabled,
                usb_output_enabled,
            ),
            runtime_config,
            client_transport: ClientTransport::default(),
            telemetry: None,
        }
    }

    /// Serves every world this factory builds on the port its host reserved.
    #[must_use]
    pub fn with_port_reservation(
        mut self,
        reservation: nightfall_websocket::PortReservation,
    ) -> Self {
        self.client_transport = self.client_transport.with_port_reservation(reservation);
        self
    }

    /// Serves the built web UI from the backend port of every world this factory builds.
    #[must_use]
    pub fn with_web_ui(mut self, assets: SharedWebUiAssets) -> Self {
        self.client_transport = self.client_transport.with_web_ui(assets);
        self
    }

    /// Build the first world and decide whether it may send DMX. For an unnamed
    /// sample show, the host installs its bundled media just before starting the app.
    pub fn build(&self, bootstrap: WorldBootstrap) -> Result<App, String> {
        self.stage(bootstrap.resolve()?)?.activate(None)
    }

    /// Load the new show and its I/O settings without starting listeners or changing DMX output.
    pub(super) fn stage(&self, bootstrap: ResolvedBootstrap) -> Result<StagedWorld, String> {
        let mut bevy_app = init_bevy_with_transport_policy(
            self.log_config.clone(),
            self.transport_policy,
            &self.runtime_config,
            &self.client_transport,
        );
        if let Some(host) = &self.telemetry {
            bevy_app.add_plugins(crate::telemetry::TelemetryPlugin { host: host.clone() });
        }

        bevy_app.insert_state(AppState::ShowLoading);
        let opens_show = !matches!(
            &bootstrap,
            ResolvedBootstrap::New {
                name: None,
                seeded: false
            }
        );
        let draft_mount = self.populate_world(&mut bevy_app, bootstrap)?;
        bevy_app
            .world_mut()
            .run_schedule(nightfall_io::ApplyIoSettings);
        Ok(StagedWorld {
            app: bevy_app,
            draft_mount,
            opens_show,
        })
    }

    /// Fill the new world and return the draft to use if the show opens.
    fn populate_world(
        &self,
        bevy_app: &mut App,
        bootstrap: ResolvedBootstrap,
    ) -> Result<Option<PendingDraftMount>, String> {
        match bootstrap {
            ResolvedBootstrap::New { name, seeded } => {
                if seeded {
                    sample_data::populate_sample_entities(bevy_app.world_mut());
                }
                initialize_new_show(
                    bevy_app,
                    name.as_deref(),
                    seeded,
                    self.runtime_config.resource_dir.as_deref(),
                )
            }
            ResolvedBootstrap::Load { name, show } => crate::showfiles::load_showfile_into_world(
                bevy_app.world_mut(),
                name.as_deref(),
                *show,
            )
            .map(Some),
        }
    }

    /// Repeat the I/O settings pass in tests without starting the shared HTTP host.
    #[cfg(test)]
    pub(crate) fn stage_for_test(
        &self,
        bootstrap: WorldBootstrap,
        extra_settings_passes: usize,
    ) -> Result<StagedWorld, String> {
        let mut staged = self.stage(bootstrap.resolve()?)?;
        for _ in 0..extra_settings_passes {
            staged
                .app
                .world_mut()
                .run_schedule(nightfall_io::ApplyIoSettings);
        }
        Ok(staged)
    }

    /// Run full update frames on an activated app. Each frame can start services and publish output.
    pub fn warm_up(&self, bevy_app: &mut App, update_ticks: usize) {
        for _ in 0..update_ticks {
            bevy_app.update();
        }
    }
}

/// Build the requested startup world and fall back to sample data after showfile failures.
pub(super) fn bootstrap_world_with_fallback(
    mut build: impl FnMut(WorldBootstrap) -> Result<App, String>,
    bootstrap: WorldBootstrap,
) -> Result<(App, Vec<UiNotification>), String> {
    match build(bootstrap.clone()) {
        Ok(bevy_app) => Ok((bevy_app, Vec::new())),
        Err(error) if matches!(bootstrap, WorldBootstrap::Showfile { .. }) => {
            let message = format!(
                "Failed to load showfile during startup; loaded sample data instead: {error}"
            );
            tracing::error!("{message}");

            let bevy_app = build(WorldBootstrap::SampleData {
                showfile_name: None,
            })
            .map_err(|fallback_error| {
                format!("{message}; sample data bootstrap also failed: {fallback_error}")
            })?;

            Ok((
                bevy_app,
                vec![UiNotification::toast(ToastLevel::Error, message)],
            ))
        }
        Err(error) => Err(error),
    }
}

/// Queue bootstrap notifications for delivery after the backend session starts.
pub(super) fn queue_startup_ui_notifications(
    bevy_app: &mut App,
    notifications: Vec<UiNotification>,
) {
    if notifications.is_empty() {
        return;
    }

    let Some(mut pending_ui_notifications) = bevy_app
        .world_mut()
        .get_resource_mut::<UiNotificationState>()
    else {
        tracing::error!("Failed to get UiNotificationState resource for startup UI notifications");
        return;
    };

    for notification in notifications {
        pending_ui_notifications.push(notification);
    }
}

/// Choose the initial world bootstrap for a fresh backend process.
pub(super) fn initial_world_bootstrap(should_seed_sample_data: bool) -> WorldBootstrap {
    if should_seed_sample_data {
        WorldBootstrap::SampleData {
            showfile_name: None,
        }
    } else {
        WorldBootstrap::Empty {
            showfile_name: None,
        }
    }
}

/// Add the default masters and prepare the first draft of a named show.
/// For an unnamed sample show, remember where to find the audio when the app starts.
fn initialize_new_show(
    app: &mut App,
    showfile_name: Option<&str>,
    seeded: bool,
    resource_dir: Option<&std::path::Path>,
) -> Result<Option<PendingDraftMount>, String> {
    add_default_show_masters(&mut app.world_mut().resource_mut::<DataProvider<Master>>())
        .map_err(|error| format!("failed to add default show masters: {error}"))?;
    app.world_mut()
        .resource_mut::<crate::showfiles::CurrentShowfile>()
        .set_name(showfile_name)?;
    let audio_directory = if seeded {
        Some(sample_data::sample_audio_directory(resource_dir)?)
    } else {
        None
    };
    if showfile_name.is_some() {
        let assets = audio_directory
            .as_deref()
            .map(sample_data::sample_audio_assets)
            .transpose()?
            .unwrap_or_default();
        return crate::showfiles::stage_new_show_draft(app.world_mut(), showfile_name, &assets)
            .map(Some);
    } else {
        if let Some(directory) = audio_directory {
            app.insert_resource(PendingSampleDraft(directory));
        }
        crate::showfiles::refresh_clean_snapshot_hash_from_world(app.world_mut())?;
    }
    Ok(None)
}

/// Installs a CLI/fallback sample world's draft before runtime services consume its media paths.
pub(super) fn persist_pending_sample_draft(app: &mut App) -> Result<(), String> {
    if let Some(pending) = app.world().get_resource::<PendingSampleDraft>() {
        let assets = sample_data::sample_audio_assets(&pending.0)?;
        crate::showfiles::stage_new_show_draft(app.world_mut(), None, &assets)?.mount()?;
        app.world_mut().remove_resource::<PendingSampleDraft>();
    }
    Ok(())
}
