// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use bevy_app::prelude::*;
use bevy_ecs::prelude::*;
use bevy_state::{
    app::{AppExtStates, StatesPlugin},
    prelude::State,
};
use nightfall_engine::prelude::AppState;
use uuid::Uuid;

use crate::{WorldBootstrap, WorldFactory, world_factory::StagedWorld};

/// Revoke the old publishers even if the new world never renders a frame.
pub(super) fn activate_publishers(_app: &App) {
    #[cfg(feature = "artnet")]
    nightfall_output_artnet::activate_output(_app.world());
    #[cfg(feature = "sacn")]
    nightfall_output_sacn::activate_output(_app.world());
    #[cfg(feature = "usb")]
    nightfall_output_usb::activate_usb_output(_app.world());
}

/// Deferred world swap requests produced by in-world systems.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingWorldSwap {
    NewShowfile {
        correlation_id: Uuid,
        showfile_name: Option<String>,
        include_sample_data: bool,
    },
    LoadShowfile {
        correlation_id: Uuid,
        showfile_name: Option<String>,
        source: std::path::PathBuf,
    },
    /// Closes the open show, leaving an empty world that waits for a show like a freshly started
    /// one, so clients return to the welcome screen.
    CloseShowfile { correlation_id: Uuid },
}

impl PendingWorldSwap {
    /// Return the command correlation ID that requested this swap.
    pub fn correlation_id(&self) -> Uuid {
        match self {
            Self::NewShowfile { correlation_id, .. } => *correlation_id,
            Self::LoadShowfile { correlation_id, .. } => *correlation_id,
            Self::CloseShowfile { correlation_id } => *correlation_id,
        }
    }

    /// Build the world bootstrap requested by this swap.
    pub fn bootstrap(&self) -> WorldBootstrap {
        match self {
            Self::NewShowfile {
                showfile_name,
                include_sample_data,
                ..
            } => {
                if *include_sample_data {
                    WorldBootstrap::SampleData {
                        showfile_name: Some(
                            showfile_name
                                .clone()
                                .unwrap_or_else(|| "default".to_string()),
                        ),
                    }
                } else {
                    WorldBootstrap::Empty {
                        showfile_name: Some(
                            showfile_name
                                .clone()
                                .unwrap_or_else(|| "default".to_string()),
                        ),
                    }
                }
            }
            Self::LoadShowfile {
                showfile_name,
                source,
                ..
            } => WorldBootstrap::Showfile {
                name: showfile_name.clone(),
                source: source.clone(),
            },
            Self::CloseShowfile { .. } => WorldBootstrap::Empty {
                showfile_name: None,
            },
        }
    }

    /// Return a short description for logs and error messages.
    pub fn description(&self) -> &'static str {
        match self {
            Self::NewShowfile { .. } => "new showfile",
            Self::LoadShowfile { .. } => "showfile load",
            Self::CloseShowfile { .. } => "showfile close",
        }
    }
}

/// Deferred world swap requests produced by in-world systems.
#[derive(Resource, Debug, Clone, Default)]
pub struct PendingWorldSwapRequest {
    requests: Vec<PendingWorldSwap>,
}

impl PendingWorldSwapRequest {
    /// Queue a fresh-showfile world swap request for a command correlation id.
    pub fn request_new_showfile(
        &mut self,
        correlation_id: Uuid,
        showfile_name: Option<&str>,
        include_sample_data: bool,
    ) {
        self.requests.push(PendingWorldSwap::NewShowfile {
            correlation_id,
            showfile_name: showfile_name.map(str::to_string),
            include_sample_data,
        });
    }

    /// Queue a showfile world swap request for a command correlation id.
    pub fn request_load_showfile(
        &mut self,
        correlation_id: Uuid,
        showfile_name: Option<&str>,
        source: std::path::PathBuf,
    ) {
        self.requests.push(PendingWorldSwap::LoadShowfile {
            correlation_id,
            showfile_name: showfile_name.map(str::to_string),
            source,
        });
    }

    /// Queue a world swap that closes the open show for a command correlation id.
    pub fn request_close_showfile(&mut self, correlation_id: Uuid) {
        self.requests
            .push(PendingWorldSwap::CloseShowfile { correlation_id });
    }

    /// Drain queued world swap requests in FIFO order.
    pub fn take_requests(&mut self) -> Vec<PendingWorldSwap> {
        std::mem::take(&mut self.requests)
    }
}

/// Owns the active Bevy app and performs atomic world cutovers.
pub struct SwapOrchestrator {
    active_app: App,
}

impl SwapOrchestrator {
    /// Create a new orchestrator with an initial active app.
    pub fn new(mut active_app: App) -> Self {
        ensure_runtime_resources(&mut active_app);
        activate_publishers(&active_app);
        Self { active_app }
    }

    /// Borrow the active app.
    pub fn active_app(&self) -> &App {
        &self.active_app
    }

    /// Borrow the active app mutably.
    pub fn active_app_mut(&mut self) -> &mut App {
        &mut self.active_app
    }

    /// Warm only local preparation systems. A normal startup would attach the shared HTTP host.
    pub(crate) fn stage_world(
        &self,
        factory: &WorldFactory,
        bootstrap: WorldBootstrap,
        warm_up_ticks: usize,
    ) -> Result<StagedWorld, String> {
        let mut staged = factory.build_prepared(bootstrap.preflight()?)?;
        for _ in 0..warm_up_ticks {
            staged
                .app
                .world_mut()
                .run_schedule(nightfall_io::PrepareShow);
        }
        Ok(staged)
    }

    /// Finish all fallible work before acknowledging the command through the outgoing world.
    pub fn stage_and_swap_with_before_commit<F>(
        &mut self,
        factory: &WorldFactory,
        bootstrap: WorldBootstrap,
        warm_up_ticks: usize,
        before_commit: F,
    ) -> Result<App, String>
    where
        F: FnOnce(&mut App),
    {
        let staged = self.stage_world(factory, bootstrap, warm_up_ticks)?;
        self.commit(staged, before_commit)
    }

    /// A rejected checkout leaves the outgoing world untouched, including its lifecycle state.
    pub(crate) fn commit(
        &mut self,
        staged: StagedWorld,
        acknowledge: impl FnOnce(&mut App),
    ) -> Result<App, String> {
        let incoming = staged.commit(Some(&mut self.active_app))?;
        Ok(self.replace(incoming, acknowledge))
    }

    /// Keep command resources alive through acknowledgement, then return the retired world.
    fn replace(&mut self, mut incoming: App, acknowledge: impl FnOnce(&mut App)) -> App {
        ensure_runtime_resources(&mut incoming);
        let mut previous = std::mem::replace(&mut self.active_app, incoming);
        acknowledge(&mut previous);
        previous
    }

    /// Exercise replacement with minimal test apps that have no show storage.
    #[cfg(test)]
    fn stage_and_swap_with(
        &mut self,
        stage: impl FnOnce() -> Result<App, String>,
    ) -> Result<App, String> {
        let app = stage()?;
        activate_publishers(&app);
        Ok(self.replace(app, |_| {}))
    }
}

/// Ensure runtime state/resources required by swap orchestration exist in the app world.
fn ensure_runtime_resources(app: &mut App) {
    if !app.is_plugin_added::<StatesPlugin>() {
        app.add_plugins(StatesPlugin);
    }
    if !app.world().contains_resource::<State<AppState>>() {
        app.init_state::<AppState>();
    }
    if app
        .world()
        .get_resource::<PendingWorldSwapRequest>()
        .is_none()
    {
        app.insert_resource(PendingWorldSwapRequest::default());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use nightfall_framepace::prelude::{FramepaceSettings, Limiter};

    use super::*;

    /// Test marker resource used to confirm which app world is active after a swap.
    #[derive(Resource)]
    struct Marker(&'static str);

    fn lifecycle_state(app: &App) -> AppState {
        *app.world().resource::<State<AppState>>().get()
    }

    fn marker_value(app: &App) -> &'static str {
        app.world().resource::<Marker>().0
    }

    /// Returns the manual frame rate configured on the app, if frame limiting is enabled.
    fn manual_framerate(app: &App) -> Option<f64> {
        let settings = app.world().resource::<FramepaceSettings>();
        match &settings.limiter {
            Limiter::Manual(duration) => Some(1.0 / duration.as_secs_f64()),
            Limiter::Off => None,
        }
    }

    /// A failed stage leaves the current publisher in control through the next commit.
    #[cfg(feature = "usb")]
    #[test]
    fn usb_publication_changes_only_at_commit() {
        let active = nightfall_output_usb::UsbDmxOutputClient::default();
        let staged = active.for_world();
        let mut app = App::new();
        app.insert_resource(active.clone());
        let mut orchestrator = SwapOrchestrator::new(app);
        assert!(active.is_active());
        assert!(
            orchestrator
                .stage_and_swap_with(|| Err("failed staging".into()))
                .is_err()
        );
        assert!(active.is_active());
        assert!(!staged.is_active());

        let mut incoming = App::new();
        incoming.insert_resource(staged.clone());
        let _previous = orchestrator.stage_and_swap_with(|| Ok(incoming)).unwrap();
        assert!(!active.is_active());
        assert!(staged.is_active());
    }

    #[test]
    fn stage_and_swap_success_replaces_active_app() {
        let mut active = App::new();
        active.insert_resource(Marker("active"));

        let mut orchestrator = SwapOrchestrator::new(active);
        let previous_app = orchestrator
            .stage_and_swap_with(|| {
                let mut staged = App::new();
                staged.insert_resource(Marker("staged"));
                Ok(staged)
            })
            .expect("stage and swap");

        assert_eq!(marker_value(&previous_app), "active");
        assert_eq!(marker_value(orchestrator.active_app()), "staged");
        // The staged world keeps the lifecycle state its factory gave it.
        assert_eq!(
            lifecycle_state(orchestrator.active_app()),
            AppState::Initializing
        );
    }

    /// Verifies the staged world keeps its own frame limiter, which follows the incoming
    /// showfile's DMX output rate, instead of inheriting the outgoing world's.
    #[test]
    fn stage_and_swap_keeps_staged_frame_rate() {
        let mut active = App::new();
        active.insert_resource(Marker("active"));
        active.insert_resource(
            FramepaceSettings::default().with_limiter(Limiter::from_framerate(5.0)),
        );

        let mut orchestrator = SwapOrchestrator::new(active);
        let _previous_app = orchestrator
            .stage_and_swap_with(|| {
                let mut staged = App::new();
                staged.insert_resource(Marker("staged"));
                staged.insert_resource(
                    FramepaceSettings::default().with_limiter(Limiter::from_framerate(44.0)),
                );
                Ok(staged)
            })
            .expect("stage and swap");

        let Some(frame_rate) = manual_framerate(orchestrator.active_app()) else {
            panic!("expected the staged manual frame limiter");
        };
        assert!((frame_rate - 44.0).abs() < 1e-6);
    }

    /// Successful swaps acknowledge the command through the outgoing world's resources.
    #[test]
    fn swap_acknowledges_through_the_retired_world() {
        let mut active = App::new();
        active.insert_resource(Marker("active"));

        let mut orchestrator = SwapOrchestrator::new(active);
        let callback_marker = std::cell::Cell::new(None);
        let callback_state = std::cell::Cell::new(None);
        let mut staged = App::new();
        staged.insert_resource(Marker("staged"));
        let _previous_app = orchestrator.replace(staged, |active_app| {
            callback_marker.set(Some(marker_value(active_app)));
            callback_state.set(Some(lifecycle_state(active_app)));
        });

        assert_eq!(callback_marker.get(), Some("active"));
        assert_eq!(callback_state.get(), Some(AppState::Initializing));
        assert_eq!(marker_value(orchestrator.active_app()), "staged");
    }

    #[test]
    fn stage_and_swap_failure_keeps_active_app() {
        let mut active = App::new();
        active.insert_resource(Marker("active"));

        let mut orchestrator = SwapOrchestrator::new(active);
        let result = orchestrator.stage_and_swap_with(|| Err("stage failed".to_string()));

        assert_eq!(result.err().as_deref(), Some("stage failed"));
        assert_eq!(marker_value(orchestrator.active_app()), "active");
        assert_eq!(
            lifecycle_state(orchestrator.active_app()),
            AppState::Initializing
        );
    }

    #[test]
    fn pending_world_swap_request_roundtrip() {
        let correlation_new = Uuid::new_v4();
        let correlation_a = Uuid::new_v4();
        let correlation_b = Uuid::new_v4();
        let mut pending = PendingWorldSwapRequest::default();
        pending.request_new_showfile(correlation_new, Some("fresh"), false);
        pending.request_load_showfile(
            correlation_a,
            None,
            std::path::PathBuf::from("default.nightfall-show"),
        );
        pending.request_load_showfile(
            correlation_b,
            Some("demo"),
            std::path::PathBuf::from("drafts/demo.nightfall-show"),
        );

        let queued = pending.take_requests();
        assert_eq!(
            queued,
            vec![
                PendingWorldSwap::NewShowfile {
                    correlation_id: correlation_new,
                    showfile_name: Some("fresh".to_string()),
                    include_sample_data: false,
                },
                PendingWorldSwap::LoadShowfile {
                    correlation_id: correlation_a,
                    showfile_name: None,
                    source: std::path::PathBuf::from("default.nightfall-show"),
                },
                PendingWorldSwap::LoadShowfile {
                    correlation_id: correlation_b,
                    showfile_name: Some("demo".to_string()),
                    source: std::path::PathBuf::from("drafts/demo.nightfall-show"),
                },
            ]
        );
        assert!(pending.take_requests().is_empty());
    }

    #[test]
    fn ensure_runtime_resources_initializes_support_resources() {
        let mut app = App::new();
        ensure_runtime_resources(&mut app);
        assert!(app.world().contains_resource::<PendingWorldSwapRequest>());
        assert_eq!(lifecycle_state(&app), AppState::Initializing);
    }

    /// Test resource that increments a shared counter when an app world is dropped.
    #[derive(Resource)]
    struct DropCounter(Arc<AtomicUsize>);

    impl Drop for DropCounter {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn swap_drops_previous_active_world_deterministically() {
        let drop_count = Arc::new(AtomicUsize::new(0));
        let mut active = App::new();
        active.insert_resource(DropCounter(drop_count.clone()));

        let mut orchestrator = SwapOrchestrator::new(active);
        let staged = App::new();
        drop(orchestrator.stage_and_swap_with(|| Ok(staged)).unwrap());

        assert_eq!(drop_count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn repeated_swaps_drop_each_replaced_world_once() {
        let drop_count = Arc::new(AtomicUsize::new(0));

        let make_app = |label: &'static str| {
            let mut app = App::new();
            app.insert_resource(Marker(label));
            app.insert_resource(DropCounter(drop_count.clone()));
            app
        };

        let mut orchestrator = SwapOrchestrator::new(make_app("active"));
        assert_eq!(drop_count.load(Ordering::SeqCst), 0);

        let _ = orchestrator
            .stage_and_swap_with(|| Ok(make_app("staged-1")))
            .expect("first swap");
        assert_eq!(marker_value(orchestrator.active_app()), "staged-1");
        assert_eq!(drop_count.load(Ordering::SeqCst), 1);

        let _ = orchestrator
            .stage_and_swap_with(|| Ok(make_app("staged-2")))
            .expect("second swap");
        assert_eq!(marker_value(orchestrator.active_app()), "staged-2");
        assert_eq!(drop_count.load(Ordering::SeqCst), 2);

        let _ = orchestrator
            .stage_and_swap_with(|| Ok(make_app("staged-3")))
            .expect("third swap");
        assert_eq!(marker_value(orchestrator.active_app()), "staged-3");
        assert_eq!(drop_count.load(Ordering::SeqCst), 3);

        drop(orchestrator);
        assert_eq!(drop_count.load(Ordering::SeqCst), 4);
    }
}
