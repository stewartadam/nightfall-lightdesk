// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use bevy_app::{App, AppExit, PostUpdate, Update};
use bevy_ecs::prelude::{IntoScheduleConfigs, MessageWriter, Messages};
use bevy_ecs::{
    component::ComponentId,
    schedule::{Schedule, ScheduleLabel, Schedules},
    system::{System, SystemAccess},
    world::World,
};
use bevy_state::{
    app::{AppExtStates, StatesPlugin},
    prelude::State,
};
use moonshine_kind::Instance;
use nightfall::prelude::{
    Blueprint, FixtureRef, Identifiers, PartialTransition, SelectionExpr, SpatialSelection,
    TransitionMode, ValueSource,
};
use nightfall_clips::{Clip, Source};
use nightfall_compositor::prelude::ReleaseMarker;
use nightfall_config::{RuntimeConfig, TransportConfig};
use nightfall_controls::prelude::{
    FixtureMasterTarget, InstanceMasterTarget, Master, MasterKind, MasterMode, MasterTarget,
    fader_level_action,
};
use nightfall_cues::prelude::{Cue, MaterializedSequence, Sequence};
use nightfall_dmx::prelude::{Attribute, ParameterValue};
use nightfall_engine::logging::{LogConfig, TracingTarget};
use nightfall_engine::prelude::{
    AppState, ApplyCommands, ClientEventSink, ClientFeedback, ClientOutput, CommandApplication,
    CommandEnvelope, CommandNoticeReply, CommandOrigin, CommandOutcome, CommandReply,
    CommandResult, CommandTracker, DISCRIMINATOR_NON_DROPPABLE, DataProvider, DmxOutput,
    EncodedClientMessage, EngineClientMessage, EngineOperationEnvelope, EventHandling,
    FinishedCommand, Render, RenderPass, ReplyTarget, ToastLevel, UiNotification,
    UiNotificationState, add_apply_commands,
};
use nightfall_engine::prelude::{AssertionSet, BoundAssertionSet};
use nightfall_fixture_model::prelude::*;
use nightfall_fixtures::prelude::{
    ConsoleDmxAddress, ConsoleDmxAddresses, Fixture, FixtureDataProviderExt, FixtureElement,
    InputRoutes, OutputRoutes, OutputTarget, Parameter, ParameterValues,
};
#[cfg(feature = "midi")]
use nightfall_input_midi::prelude::*;
use nightfall_instances::InstanceClock;
use nightfall_io::IoRuntimeSettings;
use nightfall_timecode::prelude::{
    Timecode, TimecodeCommand, TimecodeGenerator, TimecodeRate, TimecodeSource,
};
use nightfall_timeline::prelude::{
    Action, ActionKind, MaterializedTimeline, Timeline, TimelineOperation, Track,
};
use uuid::Uuid;

use super::{
    CommandProcessingState, PendingWorldSwap, RuntimeOutputState, SwapOrchestrator, WorldBootstrap,
    WorldFactory,
    composition::{PeriodicDraftAutosaveTimer, ShowfileHandling},
    session::{
        complete_and_publish_world_swap_success, publish_world_replaced,
        queue_current_showfile_changed, run_world_swap_session_loop, save_outgoing_show_draft,
    },
    startup_commands::{normalize_command_input, queue_startup_command},
    world_factory::{bootstrap_world_with_fallback, initial_world_bootstrap},
};

/// Build a no-op logging configuration suitable for isolated backend tests.
fn test_log_config() -> LogConfig {
    LogConfig::new(|_| Ok(()), Arc::new(RwLock::new(TracingTarget::default())))
}

/// Returns the current backend lifecycle state for assertions.
fn lifecycle_state(app: &App) -> AppState {
    *app.world().resource::<State<AppState>>().get()
}

#[test]
fn normalize_command_input_rejects_blank_values() {
    assert_eq!(normalize_command_input(String::new()), None);
    assert_eq!(normalize_command_input("  \n\t ".to_string()), None);
}

#[test]
fn normalize_command_input_trims_values() {
    assert_eq!(
        normalize_command_input("  fps 5  ".to_string()),
        Some("fps 5".to_string())
    );
}

/// Verifies semicolon- and line-separated startup input saves every named showfile, as the
/// Playwright sample-data bootstrap relies on `save sample; save default` and piped stdin
/// keeps one command per line.
#[tokio::test]
async fn startup_commands_run_each_semicolon_and_line_separated_statement() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("startup command data root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();
    let mut app = WorldFactory::new(test_log_config(), false, false, false)
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("sample world");

    // Match session startup. A saved revision must include both referenced tracks.
    crate::world_factory::persist_pending_sample_draft(&mut app).expect("install sample audio");
    queue_startup_command(
        &mut app,
        "test",
        "save sample; save default\nsave piped".to_owned(),
    );
    for _ in 0..10 {
        app.update();
    }

    for name in ["sample", "default", "piped"] {
        assert!(
            root.path()
                .join("shows")
                .join(format!("{name}.nightfall-show/revisions"))
                .is_dir(),
            "startup statement `save {name}` should write its showfile"
        );
        let show = root
            .path()
            .join("shows")
            .join(format!("{name}.nightfall-show"));
        let history = nightfall_showfile_history::History::open(&show).unwrap();
        let (_, manifest) = history.newest().unwrap();
        for asset in crate::sample_data::SAMPLE_AUDIO {
            let stored = &manifest.assets[asset.relative_path];
            history.verify_asset(stored).unwrap();
        }
    }
    drop(app);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Builds a backend app through the same plugin groups used by the live application.
fn build_empty_backend_app() -> App {
    WorldFactory::new(test_log_config(), false, false, false)
        .build(WorldBootstrap::Empty {
            showfile_name: None,
        })
        .expect("empty backend app should initialize")
}

/// Creates one fixture intensity parameter and registers it with fixture lookup resources.
fn add_test_intensity_parameter(app: &mut App) -> FixtureRef {
    let fixture_uid = Uuid::new_v4();
    let fixture_ref = FixtureRef {
        fixture_uid,
        index: Some(1),
    };
    let parameter_metadata = ParameterMetadata {
        attribute: Attribute::Intensity,
        ..Default::default()
    };
    let parameter = unsafe {
        Instance::<Parameter>::from_entity_unchecked(
            app.world_mut()
                .spawn(Parameter {
                    metadata: parameter_metadata.clone(),
                    values: ParameterValues::default(),
                })
                .id(),
        )
    };
    let mut fixtures = app.world_mut().resource_mut::<FixtureDataProviderExt>();
    fixtures
        .inner
        .add(Fixture {
            identifiers: Identifiers {
                id: 1,
                uid: fixture_uid,
                label: "timeline-release-test-fixture".to_owned(),
            },
            elements: vec![FixtureElement {
                label: "main".to_owned(),
                parameters: vec![parameter_metadata],
            }],
            ..Default::default()
        })
        .expect("test fixture should be stored");
    fixtures.add_parameter(fixture_ref.clone(), Attribute::Intensity, parameter);
    fixture_ref
}

/// Builds a cue that asserts a single intensity value against the provided fixture.
fn test_intensity_cue(
    id: u32,
    label: &str,
    fixture_ref: &FixtureRef,
    value: f32,
    transitions: PartialTransition,
) -> Cue {
    Cue {
        identifiers: Identifiers {
            id,
            uid: Uuid::new_v4(),
            label: label.to_owned(),
        },
        transitions,
        instructions: vec![BoundAssertionSet {
            selection: SpatialSelection::identity(SelectionExpr::Resolved(vec![
                fixture_ref.clone(),
            ])),
            assertions: AssertionSet {
                blueprint_application: None,
                values: HashMap::from([(
                    Attribute::Intensity,
                    ValueSource::Inline(ParameterValue::Absolute { value }),
                )]),
                ..Default::default()
            },
        }],
        ..Default::default()
    }
}

/// Seeds a sequence-backed clip that is started by a live materialized timeline.
fn seed_timeline_started_sequence(app: &mut App) -> u32 {
    let fixture_ref = add_test_intensity_parameter(app);
    let cue = test_intensity_cue(
        1,
        "cue-1",
        &fixture_ref,
        100.0,
        PartialTransition::default(),
    );
    let cue_uid = cue.identifiers.uid;
    app.world_mut()
        .resource_mut::<DataProvider<Cue>>()
        .add(cue)
        .expect("test cue should be stored");

    let sequence_uid = Uuid::new_v4();
    app.world_mut()
        .resource_mut::<DataProvider<Sequence>>()
        .add(Sequence {
            identifiers: Identifiers {
                id: 1,
                uid: sequence_uid,
                label: "timeline-release-test-sequence".to_owned(),
            },
            steps: vec![cue_uid.into()],
            release_cue: test_intensity_cue(
                99,
                "release",
                &fixture_ref,
                0.0,
                PartialTransition {
                    fade_out: Some(TransitionMode::Fixed(Duration::from_secs(1))),
                    ..Default::default()
                },
            ),
            ..Default::default()
        })
        .expect("test sequence should be stored");

    let timeline_id = 314;
    let clip_uid = Uuid::new_v4();
    app.world_mut().spawn(Clip {
        identifiers: Identifiers {
            id: 31,
            uid: clip_uid,
            label: "timeline-release-test-clip".to_owned(),
        },
        source: Some(Source::Sequence(sequence_uid)),
        ..Default::default()
    });

    let timecode = Timecode {
        identifiers: Identifiers {
            id: timeline_id,
            uid: Uuid::new_v4(),
            label: "timeline-release-test-timecode".to_owned(),
        },
        rate: TimecodeRate::Fps30,
        source: TimecodeSource::Internal,
        freewheel: None,
        audio_input: None,
    };
    app.world_mut()
        .resource_mut::<DataProvider<Timecode>>()
        .add(timecode.clone())
        .expect("test timecode should be stored");
    let timecode_uid = timecode.identifiers.uid;
    app.world_mut().spawn(TimecodeGenerator::new(timecode));

    let timeline = Timeline {
        identifiers: Identifiers {
            id: timeline_id,
            uid: Uuid::new_v4(),
            label: "timeline-release-test-timeline".to_owned(),
        },
        timecode_uid,
        tracks: vec![Track {
            id: "track-1".to_owned(),
            label: "Track 1".to_owned(),
            muted: false,
            solo: false,
            actions: vec![Action {
                id: "start-sequence".to_owned(),
                label: "Start Sequence".to_owned(),
                position: Duration::from_millis(100),
                duration: Duration::ZERO,
                action: ActionKind::StartClip(clip_uid).to_reference(),
            }],
            automation_lanes: Vec::new(),
        }],
        ..Default::default()
    };
    app.world_mut()
        .resource_mut::<DataProvider<Timeline>>()
        .add(timeline.clone())
        .expect("test timeline should be stored");
    app.world_mut().spawn(MaterializedTimeline::new(timeline));
    app.world_mut()
        .write_message(EngineOperationEnvelope::detached(TimelineOperation::Start(
            timeline_id,
        )));
    app.update();
    timeline_id
}

/// Sets the only seeded timecode to a concrete transport state for timeline processing.
fn set_seeded_timecode(app: &mut App, position: Duration, active: bool) {
    let world = app.world_mut();
    let mut query = world.query::<&mut TimecodeGenerator>();
    let mut timecode = query
        .single_mut(world)
        .expect("test should seed one timecode generator");
    timecode.state.current_time = position;
    timecode.accumulated_time = position;
    timecode.state.is_active = active;
}

/// Submits a tracked timecode command through the backend's semantic ingress message.
fn submit_timecode_command(app: &mut App, command: TimecodeCommand) {
    let envelope = CommandEnvelope::new(command, CommandOrigin::Cli, ReplyTarget::Detached);
    app.world_mut()
        .resource_mut::<CommandTracker>()
        .register(&envelope)
        .expect("timecode command should register");
    app.world_mut().write_message(envelope);
}

/// Counts materialized sequence entities currently alive in the backend app.
fn materialized_sequence_count(app: &mut App) -> usize {
    app.world_mut()
        .query::<&MaterializedSequence>()
        .iter(app.world())
        .count()
}

/// Verifies a paused timeline-started sequence release clears in the live backend schedule.
#[tokio::test]
async fn live_backend_timeline_stop_clears_paused_sequence_release() {
    let mut app = build_empty_backend_app();
    let timeline_id = seed_timeline_started_sequence(&mut app);

    set_seeded_timecode(&mut app, Duration::from_millis(100), true);
    app.update();
    app.update();
    set_seeded_timecode(&mut app, Duration::from_millis(1600), true);
    app.update();
    app.update();
    assert_eq!(
        materialized_sequence_count(&mut app),
        1,
        "timeline should start one sequence playback through the backend schedule"
    );

    submit_timecode_command(&mut app, TimecodeCommand::PauseTimecode(timeline_id));
    app.update();
    app.update();
    {
        let mut clock_query = app.world_mut().query::<&InstanceClock>();
        let clock = clock_query
            .single(app.world())
            .expect("paused timeline sequence should keep one playback clock");
        assert!(
            clock.frozen,
            "paused timeline should freeze the timeline-started sequence clock"
        );
    }

    submit_timecode_command(&mut app, TimecodeCommand::StopTimecode(timeline_id));
    app.update();
    app.update();
    {
        let world = app.world_mut();
        let mut release_query = world.query::<(
            &MaterializedSequence,
            &mut ReleaseMarker,
            &mut InstanceClock,
        )>();
        let (sequence, mut release_marker, mut clock) = release_query
            .single_mut(world)
            .expect("stopped timeline sequence should enter release");
        let release_started = sequence
            .release_started_position()
            .expect("released timeline sequence should have a source-local release anchor");
        clock.position = release_started;
        clock.delta = Duration::from_millis(16);
        release_marker.start_time = Instant::now() - Duration::from_secs(10);
    }

    app.update();
    app.update();
    assert_eq!(
        materialized_sequence_count(&mut app),
        0,
        "aged paused timeline release should clear without resuming timecode"
    );
}

/// Verifies default typed configuration enables startup transport states.
#[test]
fn typed_config_defaults_to_enabled_transport_states() {
    let factory = WorldFactory::for_config(test_log_config(), RuntimeConfig::default());

    assert!(factory.transport_policy.allow_network_input);
    assert!(factory.transport_policy.allow_network_output);
    assert!(factory.transport_policy.allow_usb_output);
}

/// Verifies typed transport settings initialize panel-controlled runtime state.
#[test]
fn typed_config_sets_transport_states() {
    let runtime_config = RuntimeConfig {
        transports: TransportConfig {
            network_input_enabled: false,
            network_output_enabled: false,
            usb_output_enabled: false,
        },
        ..RuntimeConfig::default()
    };
    let factory = WorldFactory::for_config(test_log_config(), runtime_config);

    assert!(!factory.transport_policy.allow_network_input);
    assert!(!factory.transport_policy.allow_network_output);
    assert!(!factory.transport_policy.allow_usb_output);
}

/// Verifies startup transport states initialize settings without removing panel control.
#[test]
fn world_factory_build_propagates_usb_enabled_state() {
    let factory = WorldFactory::new(test_log_config(), true, true, false);

    let app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("world factory build");
    let settings = app.world().resource::<IoRuntimeSettings>();

    assert!(settings.network_output_enabled);
    assert!(settings.network_input_enabled);
    assert!(!settings.usb_output_enabled);
}

/// Verifies the default backend world starts without loaded show data.
#[test]
fn world_factory_empty_bootstrap_starts_initializing_without_showfile() {
    let factory = WorldFactory::new(test_log_config(), false, false, false);

    let app = factory
        .build(WorldBootstrap::Empty {
            showfile_name: None,
        })
        .expect("empty world factory build");

    assert_eq!(lifecycle_state(&app), AppState::Initializing);
    assert_eq!(
        app.world()
            .resource::<super::systems::showfile_events::CurrentShowfile>()
            .name(),
        None
    );
}

/// Verifies blank and sample new shows both start with one always-on global intensity master and
/// one always-on global speed master, each at 100% with the shared default UIDs, so neither
/// changes output until moved and merges between new shows match them up.
#[test]
fn world_factory_new_shows_start_with_global_masters() {
    let factory = WorldFactory::new(test_log_config(), false, false, false);
    for bootstrap in [
        WorldBootstrap::Empty {
            showfile_name: None,
        },
        WorldBootstrap::SampleData {
            showfile_name: None,
        },
    ] {
        let app = factory
            .build(bootstrap.clone())
            .expect("new world factory build");
        let masters = app.world().resource::<DataProvider<Master>>();
        let mut masters: Vec<_> = masters.iter().map(|entry| entry.value().clone()).collect();
        masters.sort_by_key(|master| master.identifiers.id);

        assert_eq!(masters.len(), 2, "{bootstrap:?} should add two masters");
        let [intensity, speed] = &masters[..] else {
            unreachable!()
        };
        assert_eq!(intensity.identifiers.id, 1);
        assert_eq!(
            intensity.identifiers.uid,
            nightfall_controls::masters::DEFAULT_INTENSITY_MASTER_UID
        );
        assert_eq!(intensity.kind, MasterKind::InhibitiveIntensity);
        assert_eq!(
            intensity.target,
            MasterTarget::Fixtures(FixtureMasterTarget::All)
        );
        assert_eq!(speed.identifiers.id, 2);
        assert_eq!(
            speed.identifiers.uid,
            nightfall_controls::masters::DEFAULT_SPEED_MASTER_UID
        );
        assert_eq!(speed.kind, MasterKind::PlaybackSpeed);
        assert_eq!(
            speed.target,
            MasterTarget::Instances(InstanceMasterTarget::All)
        );
        for master in [intensity, speed] {
            assert_eq!(master.mode, MasterMode::AlwaysOn);
            assert_eq!(master.level_percent, 100.0);
        }
    }
}

/// Verifies named empty bootstraps are command-ready after construction.
#[test]
fn world_factory_named_empty_bootstrap_starts_ready() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create showfile root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();

    let factory = WorldFactory::new(test_log_config(), false, false, false);

    let app = factory
        .build(WorldBootstrap::Empty {
            showfile_name: Some("demo".to_string()),
        })
        .expect("named empty world factory build");

    assert_eq!(lifecycle_state(&app), AppState::Ready);
    assert_eq!(
        app.world()
            .resource::<super::systems::showfile_events::CurrentShowfile>()
            .name(),
        Some("demo")
    );

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// New empty and sample worlds cannot replace saved shows or previously created drafts.
#[test]
fn new_world_preserves_existing_showfiles() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().unwrap();
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();
    let factory = WorldFactory::new(test_log_config(), false, false, false);
    for part in ["", "draft"] {
        let existing = root.path().join("shows").join("Tour.nightfall-show");
        std::fs::create_dir_all(existing.join(part)).unwrap();
        let snapshot = existing.join(part).join("showfile.json");
        std::fs::write(&snapshot, b"existing show contents").unwrap();
        for bootstrap in [
            WorldBootstrap::Empty {
                showfile_name: Some("Tour".to_string()),
            },
            WorldBootstrap::SampleData {
                showfile_name: Some(" tour ".to_string()),
            },
        ] {
            assert!(factory.build(bootstrap).is_err());
            assert_eq!(std::fs::read(&snapshot).unwrap(), b"existing show contents");
        }
        std::fs::remove_dir_all(existing).unwrap();
    }
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Verifies named empty bootstraps leave a recoverable draft for restart flows.
#[test]
fn world_factory_named_empty_bootstrap_persists_initial_draft() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create showfile root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();

    let factory = WorldFactory::new(test_log_config(), false, false, false);
    let app = factory
        .build(WorldBootstrap::Empty {
            showfile_name: Some("test2".to_string()),
        })
        .expect("named empty world factory build");

    assert_eq!(lifecycle_state(&app), AppState::Ready);
    assert!(
        root.path()
            .join("shows")
            .join("test2.nightfall-show")
            .join("draft")
            .join("showfile.json.gz")
            .is_file(),
        "expected initial draft snapshot for named showfile"
    );
    assert!(
        root.path()
            .join("shows")
            .join("test2.nightfall-show")
            .join("draft")
            .join("showfile-manifest.json")
            .is_file(),
        "expected initial draft manifest for named showfile"
    );
    let saves = std::fs::read_dir(
        root.path()
            .join("shows")
            .join("test2.nightfall-show")
            .join("revisions"),
    )
    .expect("a new show has a folder for its saves");
    assert_eq!(saves.count(), 0, "a new show should start without a save");

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Verifies unsaved work reaches the draft once the last client disconnects, and not before.
#[tokio::test]
async fn last_client_disconnect_saves_dirty_draft() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create showfile root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();
    let mut app = WorldFactory::new(test_log_config(), false, false, false)
        .build(WorldBootstrap::Empty {
            showfile_name: Some("tour".to_string()),
        })
        .expect("named empty world factory build");
    let draft_snapshot = root
        .path()
        .join("shows")
        .join("tour.nightfall-show")
        .join("draft")
        .join("showfile.json.gz");
    let initial_draft = std::fs::read(&draft_snapshot).expect("read initial draft");

    app.world()
        .resource::<nightfall_engine::prelude::GlobalVariables>()
        .set(
            "unsaved",
            nightfall::prelude::VariableValue::String("kept".to_string()),
        );
    app.update();
    assert_eq!(
        std::fs::read(&draft_snapshot).expect("read draft while clients remain"),
        initial_draft,
        "the draft should not change while a client is still connected"
    );

    app.world()
        .resource::<nightfall_engine::prelude::ClientBridgeHost>()
        .presence_sender()
        .client_disconnected(nightfall_engine::prelude::ClientId(1), true);
    app.update();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while app
        .world()
        .resource::<super::systems::showfile_events::BackgroundShowfileWrite>()
        .is_active()
    {
        assert!(std::time::Instant::now() < deadline, "the draft save ended");
        app.update();
    }
    assert_ne!(
        std::fs::read(&draft_snapshot).expect("read draft after last disconnect"),
        initial_draft,
        "the last disconnect should save the unsaved change into the draft"
    );

    drop(app);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Verifies the save that runs before a world swap writes the outgoing show's unsaved edits
/// into its draft, and leaves a clean draft alone.
#[tokio::test]
async fn world_swap_saves_the_outgoing_show_draft() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create showfile root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();
    let mut app = WorldFactory::new(test_log_config(), false, false, false)
        .build(WorldBootstrap::Empty {
            showfile_name: Some("tour".to_string()),
        })
        .expect("named empty world factory build");
    let draft_snapshot = root
        .path()
        .join("shows")
        .join("tour.nightfall-show")
        .join("draft")
        .join("showfile.json.gz");
    let initial_draft = std::fs::read(&draft_snapshot).expect("read initial draft");

    assert_eq!(save_outgoing_show_draft(&mut app), None);
    assert_eq!(
        std::fs::read(&draft_snapshot).expect("read draft of a clean show"),
        initial_draft,
        "a clean show should keep its draft"
    );

    app.world()
        .resource::<nightfall_engine::prelude::GlobalVariables>()
        .set(
            "unsaved",
            nightfall::prelude::VariableValue::String("kept".to_string()),
        );
    assert_eq!(save_outgoing_show_draft(&mut app), None);
    assert_ne!(
        std::fs::read(&draft_snapshot).expect("read draft after the swap save"),
        initial_draft,
        "the swap save should write the unsaved change into the draft"
    );
    assert_eq!(
        app.world()
            .resource::<super::systems::showfile_events::DraftSaveStatus>()
            .error,
        None
    );

    drop(app);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Verifies a swap save that cannot write the drafts folder records the failure in the draft
/// save status clients follow.
#[tokio::test]
async fn world_swap_records_a_failed_outgoing_draft_save() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create showfile root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();
    let mut app = WorldFactory::new(test_log_config(), false, false, false)
        .build(WorldBootstrap::Empty {
            showfile_name: Some("tour".to_string()),
        })
        .expect("named empty world factory build");
    app.world()
        .resource::<nightfall_engine::prelude::GlobalVariables>()
        .set(
            "unsaved",
            nightfall::prelude::VariableValue::String("lost".to_string()),
        );
    let draft = root
        .path()
        .join("shows")
        .join("tour.nightfall-show")
        .join("draft");
    std::fs::remove_dir_all(&draft).expect("remove draft folder");
    std::fs::write(&draft, b"not a folder").expect("block draft folder");

    let error = save_outgoing_show_draft(&mut app);
    assert!(
        error.is_some(),
        "the failure should be returned for the swap to report"
    );

    assert!(
        app.world()
            .resource::<super::systems::showfile_events::DraftSaveStatus>()
            .error
            .is_some(),
        "a failed swap save should be recorded for clients"
    );

    drop(app);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Verifies new-show UI notifications use the normalized active showfile name.
#[test]
fn new_showfile_current_showfile_notification_uses_normalized_name() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create showfile root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();

    let correlation_id = uuid::Uuid::new_v4();
    let request = PendingWorldSwap::NewShowfile {
        correlation_id,
        showfile_name: Some("demo.nightfall-show".to_string()),
        include_sample_data: false,
    };
    let factory = WorldFactory::new(test_log_config(), false, false, false);
    let mut app = factory
        .build(request.bootstrap())
        .expect("named empty world factory build");

    queue_current_showfile_changed(&mut app, &request);

    let notifications: Vec<_> = app
        .world_mut()
        .resource_mut::<UiNotificationState>()
        .take_for_resync()
        .collect();
    assert_eq!(notifications.len(), 1);
    let UiNotification::CurrentShowfileChanged { name, .. } = &notifications[0] else {
        panic!("expected current showfile changed command");
    };
    assert_eq!(name.as_deref(), Some("demo"));

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Verifies explicit sample-data bootstraps are command-ready after construction.
#[test]
fn world_factory_sample_data_bootstrap_starts_ready() {
    let factory = WorldFactory::new(test_log_config(), false, false, false);

    let app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("sample data world factory build");

    assert_eq!(lifecycle_state(&app), AppState::Ready);
}

/// Verifies closing a show swaps in an empty, unnamed world that starts up like a fresh process
/// and waits for a show, so clients prompt for one instead of keeping a show open.
#[test]
fn close_showfile_swap_leaves_a_world_waiting_for_a_show() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create showfile root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();

    let factory = WorldFactory::new(test_log_config(), false, false, false);
    let active_app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("active app build");
    let mut orchestrator = SwapOrchestrator::new(active_app);
    let request = PendingWorldSwap::CloseShowfile {
        correlation_id: uuid::Uuid::new_v4(),
    };

    let _previous_app = orchestrator
        .stage_and_swap_with_before_commit(&factory, request.bootstrap(), 0, |_| {})
        .expect("close swap");

    // The engine's startup check moves it on to Initialized, as for a fresh process.
    let app = orchestrator.active_app();
    assert_eq!(lifecycle_state(app), AppState::Initializing);
    assert_eq!(
        app.world()
            .resource::<super::systems::showfile_events::CurrentShowfile>()
            .name(),
        None
    );

    drop(orchestrator);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Verify sample faders reference the intended clips and survive the portable snapshot path.
#[test]
fn world_factory_sample_data_seeds_fader_assignments() {
    use nightfall_controls::prelude::{FaderAssignment, FaderConfig, Faders};
    let factory = WorldFactory::new(test_log_config(), false, false, false);
    let mut app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("sample world");
    let assignments = app.world().resource::<Faders>().fader_configs();
    assert_eq!(
        &assignments[..5],
        &[1, 2, 100, 102, 30].map(|id| FaderConfig::assigned(FaderAssignment::Clip(id)))
    );
    assert!(
        assignments[5..]
            .iter()
            .all(|config| config.assignment.is_none())
    );
    let snapshot = nightfall_showfile::snapshot_from_world(app.world_mut()).unwrap();
    for id in [1, 2, 100, 102, 30] {
        assert!(snapshot.clips.iter().any(|clip| clip.identifiers.id == id));
    }
    assert_eq!(snapshot.faders, assignments);
}

/// Verifies every seeded cue stores resolved fixture refs, since the cue editor only
/// displays values for instructions whose selection source is resolved.
#[test]
fn world_factory_sample_cues_store_resolved_selections() {
    let factory = WorldFactory::new(test_log_config(), false, false, false);
    let mut app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("sample world");
    let snapshot = nightfall_showfile::snapshot_from_world(app.world_mut()).unwrap();
    let cues = snapshot.cues.iter().chain(
        snapshot
            .sequences
            .iter()
            .flat_map(|sequence| [&sequence.setup_cue, &sequence.release_cue]),
    );
    for cue in cues {
        for instruction in &cue.instructions {
            let SelectionExpr::Resolved(refs) = &instruction.selection.source else {
                panic!(
                    "cue {} stores an unresolved selection {:?}",
                    cue.identifiers.label, instruction.selection.source
                );
            };
            assert!(
                !refs.is_empty(),
                "cue {} selects nothing",
                cue.identifiers.label
            );
        }
    }
}

/// Verifies every clip a sample timeline drives is seeded, and that clips which do not end
/// on their own are stopped again later on the same timeline.
#[test]
fn world_factory_sample_timelines_drive_seeded_clips() {
    use nightfall_timeline::prelude::{ActionKind, Timeline};
    let factory = WorldFactory::new(test_log_config(), false, false, false);
    let mut app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("sample world");
    let snapshot = nightfall_showfile::snapshot_from_world(app.world_mut()).unwrap();
    let clip_by_uid: HashMap<_, _> = snapshot
        .clips
        .iter()
        .map(|clip| (clip.identifiers.uid, clip))
        .collect();
    let timelines = app.world().resource::<DataProvider<Timeline>>();
    let registry = app
        .world()
        .get_resource::<nightfall_actions::ActionRegistry>();

    for timeline in timelines.iter() {
        let lanes = if timeline.identifiers.label == "Rap" {
            5
        } else {
            4
        };
        assert_eq!(
            timeline.tracks.len(),
            lanes,
            "{} lanes",
            timeline.identifiers.label
        );
        let actions: Vec<_> = timeline
            .tracks
            .iter()
            .flat_map(|track| &track.actions)
            .map(|action| (action, ActionKind::resolve(&action.action, registry)))
            .collect();
        for (action, kind) in &actions {
            let (ActionKind::StartClip(uid)
            | ActionKind::StopClip(uid)
            | ActionKind::SetClipSpeed { uid, .. }) = kind
            else {
                panic!("unexpected sample action {:?}", action.action);
            };
            let clip = clip_by_uid
                .get(uid)
                .unwrap_or_else(|| panic!("{} targets unknown clip {uid}", action.label));
            if let ActionKind::StartClip(_) = kind
                && !clip.options.deactivate_on_sequence_end
            {
                assert!(
                    actions.iter().any(|(stop, stop_kind)| matches!(
                        stop_kind,
                        ActionKind::StopClip(stop_uid) if stop_uid == uid
                    ) && stop.position > action.position),
                    "{} on {} is never stopped",
                    action.label,
                    timeline.identifiers.label
                );
            }
        }
    }
}

/// Verifies sample startup exposes populated Color and Position Blueprints.
#[test]
fn world_factory_sample_data_bootstrap_seeds_blueprints() {
    let factory = WorldFactory::new(test_log_config(), false, false, false);
    let app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("sample data world factory build");
    let blueprints = app.world().resource::<DataProvider<Blueprint>>();

    let warm_amber = blueprints.from_id(1).expect("Color Blueprint should exist");
    assert_eq!(warm_amber.identifiers.label, "Warm Amber");
    assert!(matches!(
        warm_amber.values.get(&Attribute::Red),
        Some(ValueSource::Inline(ParameterValue::AbsolutePercent { value }))
            if (value.as_f32() - 1.0).abs() < f32::EPSILON
    ));
    assert!(matches!(
        warm_amber.values.get(&Attribute::Green),
        Some(ValueSource::Inline(ParameterValue::AbsolutePercent { value }))
            if (value.as_f32() - 0.627).abs() < f32::EPSILON
    ));
    assert!(matches!(
        warm_amber.values.get(&Attribute::Blue),
        Some(ValueSource::Inline(ParameterValue::AbsolutePercent { value }))
            if (value.as_f32() - 0.094).abs() < f32::EPSILON
    ));

    let position = blueprints
        .from_id(2)
        .expect("Position Blueprint should exist");
    assert_eq!(position.identifiers.label, "Pan 25 Tilt 75");
    assert!(matches!(
        position.values.get(&Attribute::Pan),
        Some(ValueSource::Inline(ParameterValue::AbsolutePercent { value }))
            if (value.as_f32() - 0.25).abs() < f32::EPSILON
    ));
    assert!(matches!(
        position.values.get(&Attribute::Tilt),
        Some(ValueSource::Inline(ParameterValue::AbsolutePercent { value }))
            if (value.as_f32() - 0.75).abs() < f32::EPSILON
    ));
}

/// Verifies normal process startup does not implicitly load the saved default showfile.
#[test]
fn initial_world_bootstrap_defaults_to_empty_world() {
    assert_eq!(
        initial_world_bootstrap(false),
        WorldBootstrap::Empty {
            showfile_name: None,
        }
    );
}

/// Verifies explicit sample-data startup remains available for development fixtures.
#[test]
fn initial_world_bootstrap_can_seed_sample_data_explicitly() {
    assert_eq!(
        initial_world_bootstrap(true),
        WorldBootstrap::SampleData {
            showfile_name: None
        }
    );
}

#[test]
fn world_factory_build_propagates_network_enabled_states() {
    let factory = WorldFactory::new(test_log_config(), false, true, true);

    let app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("world factory build");
    let settings = app.world().resource::<IoRuntimeSettings>();
    assert!(!settings.network_output_enabled);
    assert!(settings.network_input_enabled);
    assert!(settings.usb_output_enabled);
}

/// Verifies the inner wash arc is seeded with its profile and placement.
#[test]
fn sample_data_build_seeds_rotating_wash_beam() {
    let factory = WorldFactory::new(test_log_config(), false, false, true);

    let app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("world factory build");
    let fixture_provider = app.world().resource::<FixtureDataProviderExt>();
    let fixture = fixture_provider
        .inner
        .iter()
        .find(|fixture| fixture.identifiers.id == 1010)
        .expect("sample data should include Generic wash beam");

    assert_eq!(fixture.make, "Generic");
    assert_eq!(fixture.model, "12-segment Rotating Wash Beam");
    assert_eq!(fixture.elements.len(), 38);
    assert_eq!(fixture.placement.position.x, -2.25);
    assert_eq!(fixture.placement.position.y, 0.25);
    assert_eq!(fixture.placement.position.z, -2.5);
}

/// Verifies every sample fixture is patched once to console universes without overlaps or
/// universe overflow, and that nothing is routed to a transport.
#[tokio::test]
async fn sample_data_build_patches_every_fixture_to_console_only() {
    let factory = WorldFactory::new(test_log_config(), false, false, true);
    let mut app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("world factory build");
    app.update();
    let world = app.world();
    let fixtures = world.resource::<FixtureDataProviderExt>();
    let output = world.resource::<OutputRoutes>();

    let mut patched: Vec<Uuid> = Vec::new();
    for route in &output.routes {
        assert!(
            matches!(route.target, OutputTarget::Console { .. }),
            "sample show must not route output to a transport: {route:?}"
        );
        patched.extend(route.source.fixture_uids().expect("fixture source"));
    }
    let mut every_fixture: Vec<_> = fixtures.inner.iter().map(|f| f.identifiers.uid).collect();
    patched.sort();
    every_fixture.sort();
    assert_eq!(patched, every_fixture);

    let issues = nightfall_fixtures::route_validation::validate_routes(
        &Default::default(),
        world.resource::<InputRoutes>(),
        output,
        world.resource::<nightfall_fixtures::prelude::DisabledRoutes>(),
        fixtures,
    );
    assert!(issues.is_empty(), "{issues:?}");

    let addresses = world.resource::<ConsoleDmxAddresses>();
    assert_eq!(addresses.universes(), (1..=20).collect::<Vec<_>>());
    assert!(
        addresses
            .parameters
            .values()
            .flat_map(|parameter| &parameter.addresses)
            .all(|address| (1..=512).contains(address))
    );
    let first_tape = fixtures.inner.from_id(310).unwrap().identifiers.uid;
    assert_eq!(
        addresses.addresses[&first_tape],
        ConsoleDmxAddress {
            universe: 1,
            address: 1
        }
    );
}

/// Verifies fixture 601's first white strobe segment is a dimmer that intensity drives to full
/// output and back to dark.
#[tokio::test]
async fn sample_data_fixture_601_white_segment_follows_intensity() {
    let factory = WorldFactory::new(test_log_config(), false, false, true);

    let mut app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("world factory build");
    let fixture_uid = {
        let fixture_provider = app.world().resource::<FixtureDataProviderExt>();
        fixture_provider
            .inner
            .iter()
            .find(|fixture| fixture.identifiers.id == 601)
            .expect("sample data should include fixture 601")
            .identifiers
            .uid
    };
    let first_white_element = FixtureRef {
        fixture_uid,
        index: Some(4),
    };

    queue_startup_command(&mut app, "test", "fix 601 int @ 100".to_owned());
    for _ in 0..10 {
        app.update();
    }

    let first_white_value = {
        let fixture_provider = app.world().resource::<FixtureDataProviderExt>();
        let white_parameter = fixture_provider
            .try_parameter_for_element_attribute(&first_white_element, &Attribute::Intensity)
            .expect("fixture 601 first white segment should expose a dimmer");
        app.world()
            .get::<Parameter>(white_parameter.entity())
            .expect("segment dimmer parameter entity should exist")
            .values
            .current_value
    };
    assert_eq!(
        first_white_value, 255.0,
        "fixture 601 first white segment should reach full output"
    );

    queue_startup_command(&mut app, "test", "fix 601 int @ 0".to_owned());
    for _ in 0..10 {
        app.update();
    }

    let first_white_value = {
        let fixture_provider = app.world().resource::<FixtureDataProviderExt>();
        let white_parameter = fixture_provider
            .try_parameter_for_element_attribute(&first_white_element, &Attribute::Intensity)
            .expect("fixture 601 first white segment should expose a dimmer");
        app.world()
            .get::<Parameter>(white_parameter.entity())
            .expect("segment dimmer parameter entity should exist")
            .values
            .current_value
    };
    assert_eq!(
        first_white_value, 0.0,
        "fixture 601 first white segment should go dark at zero intensity"
    );
}

/// Verifies the sample "Fanned Timing" cue and its release leave the matrix strobes' white
/// segment dimmers out of their selection, so the cue's full intensity does not flash them
/// while it still reaches the RGB pixels.
#[tokio::test]
async fn sample_data_fanned_timing_skips_white_strobe_segments() {
    let factory = WorldFactory::new(test_log_config(), false, false, true);
    let mut app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("sample world");
    let snapshot = nightfall_showfile::snapshot_from_world(app.world_mut()).unwrap();
    let fixtures = app.world().resource::<FixtureDataProviderExt>();
    let label_of = |fixture_ref: &FixtureRef| {
        let fixture = fixtures
            .inner
            .get(fixture_ref.fixture_uid)
            .expect("fanned timing selects patched fixtures");
        let index = fixture_ref.index.expect("fanned timing selects elements") as usize;
        fixture.elements[index - 1].label.clone()
    };
    let sequence = snapshot
        .sequences
        .iter()
        .find(|sequence| sequence.identifiers.label == "Fanned Timing")
        .expect("sample data should include the Fanned Timing sequence");
    let cue = snapshot
        .cues
        .iter()
        .find(|cue| cue.identifiers.label == "Fanned Timing")
        .expect("sample data should include the Fanned Timing cue");
    for cue in [cue, &sequence.release_cue] {
        let SelectionExpr::Resolved(refs) = &cue.instructions[0].selection.source else {
            panic!("{} stores an unresolved selection", cue.identifiers.label);
        };
        let labels: Vec<String> = refs.iter().map(label_of).collect();
        assert!(
            labels.iter().any(|label| label.starts_with("RGB Pixel")),
            "{} should still select the RGB pixels",
            cue.identifiers.label
        );
        assert!(
            !labels
                .iter()
                .any(|label| label.starts_with("Strobe Dimmer")),
            "{} should leave the white strobe segments out",
            cue.identifiers.label
        );
    }
}

/// Verifies a command handled in input-only updates reaches fixture output at the next render,
/// and that input-only updates leave output untouched.
#[tokio::test]
async fn input_only_updates_handle_commands_and_the_next_render_applies_them() {
    let factory = WorldFactory::new(test_log_config(), false, false, true);
    let mut app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("world factory build");
    for _ in 0..10 {
        app.update();
    }
    let white_parameter = {
        let fixture_provider = app.world().resource::<FixtureDataProviderExt>();
        let fixture_uid = fixture_provider
            .inner
            .iter()
            .find(|fixture| fixture.identifiers.id == 601)
            .expect("sample data should include fixture 601")
            .identifiers
            .uid;
        fixture_provider
            .try_parameter_for_element_attribute(
                &FixtureRef {
                    fixture_uid,
                    index: Some(4),
                },
                &Attribute::Intensity,
            )
            .expect("fixture 601 first white segment should expose a dimmer")
    };
    let white_value = |app: &App| {
        app.world()
            .get::<Parameter>(white_parameter.entity())
            .expect("white parameter entity should exist")
            .values
            .current_value
    };
    let before = white_value(&app);

    app.world_mut()
        .resource_mut::<RenderPass>()
        .set_renders(false);
    queue_startup_command(&mut app, "test", "fix 601 int @ 100".to_owned());
    for _ in 0..10 {
        app.update();
    }
    assert_eq!(
        white_value(&app),
        before,
        "input-only updates should not render fixture output"
    );

    app.world_mut()
        .resource_mut::<RenderPass>()
        .set_renders(true);
    app.update();
    assert_eq!(
        white_value(&app),
        255.0,
        "the first render after the command should apply it"
    );
}

/// Verifies an element-level intensity edit on a white strobe segment overrides a broader
/// fixture intensity assertion.
#[tokio::test]
async fn sample_data_element_virtual_dimmer_overrides_parent_fixture_intensity() {
    let factory = WorldFactory::new(test_log_config(), false, false, true);

    let mut app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("world factory build");
    let fixture_uid = {
        let fixture_provider = app.world().resource::<FixtureDataProviderExt>();
        fixture_provider
            .inner
            .iter()
            .find(|fixture| fixture.identifiers.id == 601)
            .expect("sample data should include fixture 601")
            .identifiers
            .uid
    };
    let first_white_element = FixtureRef {
        fixture_uid,
        index: Some(4),
    };

    queue_startup_command(&mut app, "test", "fix 601 int @ 100".to_owned());
    for _ in 0..10 {
        app.update();
    }

    queue_startup_command(&mut app, "test", "fix 601.4 int @ 80".to_owned());
    for _ in 0..10 {
        app.update();
    }

    let element_dimmer_value = {
        let fixture_provider = app.world().resource::<FixtureDataProviderExt>();
        let dimmer_parameter = fixture_provider
            .try_parameter_for_element_attribute(&first_white_element, &Attribute::Intensity)
            .expect("fixture 601 first white segment should expose a dimmer");
        app.world()
            .get::<Parameter>(dimmer_parameter.entity())
            .expect("segment dimmer parameter entity should exist")
            .values
            .current_value
    };
    assert!(
        (element_dimmer_value - 204.0).abs() < f32::EPSILON,
        "element dimmer should be 80%, got {element_dimmer_value}"
    );
}

/// Verifies wash-beam LED strip elements expose virtual dimmers for visualizer output.
#[tokio::test]
async fn sample_data_generic_strip_element_intensity_scales_red_output() {
    let factory = WorldFactory::new(test_log_config(), false, false, true);

    let mut app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("world factory build");
    let fixture_uid = {
        let fixture_provider = app.world().resource::<FixtureDataProviderExt>();
        fixture_provider
            .inner
            .iter()
            .find(|fixture| fixture.identifiers.id == 1010)
            .expect("sample data should include fixture 1010")
            .identifiers
            .uid
    };
    let first_top_strip_pixel = FixtureRef {
        fixture_uid,
        index: Some(14),
    };
    let last_top_strip_pixel = FixtureRef {
        fixture_uid,
        index: Some(25),
    };

    queue_startup_command(
        &mut app,
        "test",
        "fix 1010.(14>25) red @ 100 int @ 0".to_owned(),
    );
    for _ in 0..10 {
        app.update();
    }

    let red_at_zero_intensity_start = {
        let fixture_provider = app.world().resource::<FixtureDataProviderExt>();
        let red_parameter = fixture_provider
            .try_parameter_for_element_attribute(&first_top_strip_pixel, &Attribute::Red)
            .expect("fixture 1010 top strip pixel should expose red");
        app.world()
            .get::<Parameter>(red_parameter.entity())
            .expect("red parameter entity should exist")
            .values
            .current_value
    };
    let red_at_zero_intensity_end = {
        let fixture_provider = app.world().resource::<FixtureDataProviderExt>();
        let red_parameter = fixture_provider
            .try_parameter_for_element_attribute(&last_top_strip_pixel, &Attribute::Red)
            .expect("fixture 1010 top strip pixel should expose red");
        app.world()
            .get::<Parameter>(red_parameter.entity())
            .expect("red parameter entity should exist")
            .values
            .current_value
    };
    assert_eq!(
        red_at_zero_intensity_start, 0.0,
        "first strip red output should be scaled down by element virtual dimmer"
    );
    assert_eq!(
        red_at_zero_intensity_end, 0.0,
        "last strip red output should be scaled down by element virtual dimmer"
    );

    queue_startup_command(
        &mut app,
        "test",
        "fix 1010.(14>25) int @ 100 red @ 100".to_owned(),
    );
    for _ in 0..10 {
        app.update();
    }

    let vdim_at_full_intensity_start = {
        let fixture_provider = app.world().resource::<FixtureDataProviderExt>();
        let vdim_parameter = fixture_provider
            .try_parameter_for_logical_attribute(&first_top_strip_pixel, &Attribute::Intensity)
            .expect("fixture 1010 top strip pixel should resolve intensity to virtual dimmer");
        app.world()
            .get::<Parameter>(vdim_parameter.instance.entity())
            .expect("virtual dimmer parameter entity should exist")
            .values
            .current_value
    };
    assert_eq!(
        vdim_at_full_intensity_start, 255.0,
        "first strip should hold a full element virtual dimmer value"
    );

    let red_at_full_intensity_start = {
        let fixture_provider = app.world().resource::<FixtureDataProviderExt>();
        let red_parameter = fixture_provider
            .try_parameter_for_element_attribute(&first_top_strip_pixel, &Attribute::Red)
            .expect("fixture 1010 top strip pixel should expose red");
        app.world()
            .get::<Parameter>(red_parameter.entity())
            .expect("red parameter entity should exist")
            .values
            .current_value
    };
    let red_at_full_intensity_end = {
        let fixture_provider = app.world().resource::<FixtureDataProviderExt>();
        let red_parameter = fixture_provider
            .try_parameter_for_element_attribute(&last_top_strip_pixel, &Attribute::Red)
            .expect("fixture 1010 top strip pixel should expose red");
        app.world()
            .get::<Parameter>(red_parameter.entity())
            .expect("red parameter entity should exist")
            .values
            .current_value
    };
    assert_eq!(
        red_at_full_intensity_start, 255.0,
        "first strip red output should be visible when element virtual dimmer is full"
    );
    assert_eq!(
        red_at_full_intensity_end, 255.0,
        "last strip red output should be visible when element virtual dimmer is full"
    );
}

#[cfg(feature = "midi")]
#[test]
fn sample_data_build_seeds_default_midi_mapping() {
    let factory = WorldFactory::new(test_log_config(), false, false, true);

    let app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("world factory build");
    let stored = app.world().resource::<MidiMappings>();
    let mappings = stored.mappings();

    assert!(mappings.iter().any(|mapping| {
        stored
            .devices()
            .get(mapping.device)
            .is_some_and(|device| device.display_name() == "Grid")
            && mapping.source
                == MidiSource::ControlChange {
                    channel: 0,
                    controller: 36,
                }
            && mapping.action == fader_level_action(1)
    }));
}

/// Test resource used to count update frames run by `WorldFactory::warm_up`.
#[derive(bevy_ecs::prelude::Resource)]
struct TickCounter(usize);

#[test]
fn world_factory_warm_up_runs_requested_updates() {
    let factory = WorldFactory::new(test_log_config(), false, false, true);

    let mut app = App::new();
    app.insert_resource(TickCounter(0));
    app.add_systems(
        Update,
        |mut counter: bevy_ecs::prelude::ResMut<TickCounter>| {
            counter.0 += 1;
        },
    );

    factory.warm_up(&mut app, 3);
    let counter = app.world().resource::<TickCounter>();
    assert_eq!(counter.0, 3);
}

#[test]
fn bootstrap_world_with_fallback_uses_sample_data_after_showfile_error() {
    let mut attempts = Vec::new();
    let (_app, ui_notifications) = bootstrap_world_with_fallback(
        |bootstrap| {
            attempts.push(bootstrap.clone());
            match bootstrap {
                WorldBootstrap::Empty { .. } => Ok(App::new()),
                WorldBootstrap::Showfile { .. } => Err("missing showfile".to_string()),
                WorldBootstrap::SampleData { .. } => Ok(App::new()),
            }
        },
        WorldBootstrap::Showfile {
            name: None,
            source: std::path::PathBuf::from("default.nightfall-show"),
        },
    )
    .expect("bootstrap with fallback");

    assert_eq!(
        attempts,
        vec![
            WorldBootstrap::Showfile {
                name: None,
                source: std::path::PathBuf::from("default.nightfall-show"),
            },
            WorldBootstrap::SampleData {
                showfile_name: None
            }
        ]
    );
    assert_eq!(ui_notifications.len(), 1);
    assert!(matches!(
        &ui_notifications[0],
        UiNotification::ShowToast {
            level: ToastLevel::Error,
            message,
            ..
        } if message.contains("missing showfile")
            && message.contains("loaded sample data instead")
    ));
}

#[test]
fn bootstrap_world_with_fallback_reports_secondary_failure() {
    let mut attempts = Vec::new();
    let error = bootstrap_world_with_fallback(
        |bootstrap| {
            attempts.push(bootstrap.clone());
            match bootstrap {
                WorldBootstrap::Empty { .. } => Ok(App::new()),
                WorldBootstrap::Showfile { .. } => Err("bad showfile".to_string()),
                WorldBootstrap::SampleData { .. } => Err("sample data unavailable".to_string()),
            }
        },
        WorldBootstrap::Showfile {
            name: None,
            source: std::path::PathBuf::from("default.nightfall-show"),
        },
    )
    .expect_err("fallback should fail when sample data bootstrap fails");

    assert_eq!(
        attempts,
        vec![
            WorldBootstrap::Showfile {
                name: None,
                source: std::path::PathBuf::from("default.nightfall-show"),
            },
            WorldBootstrap::SampleData {
                showfile_name: None
            }
        ]
    );
    assert!(error.contains("bad showfile"), "unexpected error: {error}");
    assert!(
        error.contains("sample data unavailable"),
        "unexpected error: {error}"
    );
}

#[test]
fn world_swap_runner_returns_on_app_exit() {
    let factory = WorldFactory::new(test_log_config(), false, false, true);
    let mut app = App::new();
    app.add_systems(Update, |mut app_exit: MessageWriter<AppExit>| {
        app_exit.write(AppExit::Success);
    });

    let exit = run_world_swap_session_loop(app, factory);
    assert!(matches!(exit, AppExit::Success));
}

/// Verifies a completed world swap tells clients to resynchronize over their existing connection.
#[test]
fn publish_world_replaced_notifies_clients() {
    let (tx, rx) = async_channel::unbounded();
    let mut app = App::new();
    app.insert_resource(ClientEventSink::new(tx));

    publish_world_replaced(&app);

    let expected = EncodedClientMessage::new(
        DISCRIMINATOR_NON_DROPPABLE,
        &EngineClientMessage::WorldReplaced,
    )
    .expect("world replacement should encode")
    .to_bytes();
    assert_eq!(rx.try_recv().ok().map(|frame| frame.bytes), Some(expected));
    assert!(rx.try_recv().is_err());
}

#[test]
fn world_swap_success_emits_command_result_for_original_request() {
    let correlation_id = uuid::Uuid::new_v4();
    let request = PendingWorldSwap::LoadShowfile {
        correlation_id,
        showfile_name: Some("demo".to_string()),
        source: std::path::PathBuf::from("default.nightfall-show"),
    };
    let mut app = App::new();
    app.add_message::<CommandResult>();
    app.add_message::<CommandReply>();
    app.add_message::<FinishedCommand>();
    app.add_message::<CommandNoticeReply>();
    app.init_resource::<CommandTracker>();
    app.world_mut()
        .resource_mut::<CommandTracker>()
        .register_context(
            correlation_id.into(),
            correlation_id.into(),
            CommandOrigin::WebUi,
            ReplyTarget::ClientBroadcast,
        )
        .expect("world swap command should register");

    complete_and_publish_world_swap_success(&mut app, &request);

    let messages: Vec<_> = app
        .world_mut()
        .resource_mut::<Messages<CommandResult>>()
        .drain()
        .collect();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].command_id, correlation_id.into());
    assert!(matches!(
        messages[0].outcome,
        CommandOutcome::Succeeded { .. }
    ));
}

#[test]
fn staged_world_keeps_runtime_states_paused_until_commit() {
    let factory = WorldFactory::new(test_log_config(), false, false, true);
    let active_app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("active app build");
    let orchestrator = SwapOrchestrator::new(active_app);

    let staged_app = orchestrator
        .stage_world(
            &factory,
            WorldBootstrap::SampleData {
                showfile_name: None,
            },
            0,
        )
        .expect("staged app build");
    let command_state = staged_app
        .world()
        .resource::<State<CommandProcessingState>>();
    assert_eq!(*command_state.get(), CommandProcessingState::Paused);
    let output_state = staged_app.world().resource::<State<RuntimeOutputState>>();
    assert_eq!(*output_state.get(), RuntimeOutputState::Paused);
}

/// Test resource that records system-set execution order within one update.
#[derive(bevy_ecs::prelude::Resource, Default)]
struct HandlingOrderLog(Vec<&'static str>);

/// Verifies periodic draft autosave waits for the full configured interval.
#[test]
fn periodic_draft_autosave_timer_waits_for_one_minute() {
    let mut timer = PeriodicDraftAutosaveTimer::default();

    assert!(!timer.tick(Duration::from_secs(59)));
    assert!(timer.tick(Duration::from_secs(1)));
}

/// Verifies periodic draft autosave repeats after each configured interval.
#[test]
fn periodic_draft_autosave_timer_repeats_after_interval() {
    let mut timer = PeriodicDraftAutosaveTimer::default();

    assert!(timer.tick(Duration::from_secs(60)));
    assert!(!timer.tick(Duration::from_secs(30)));
    assert!(timer.tick(Duration::from_secs(30)));
}

/// Ensures showfile commands collect snapshots after same-frame domain mutations.
#[test]
fn showfile_handling_runs_after_event_handling() {
    let mut app = App::new();
    app.add_plugins(StatesPlugin);
    app.insert_state(CommandProcessingState::Running);
    app.insert_state(RuntimeOutputState::Running);
    app.insert_resource(HandlingOrderLog::default());
    add_apply_commands(&mut app);
    app.configure_sets(
        Update,
        ShowfileHandling
            .run_if(bevy_state::condition::in_state(
                super::CommandProcessingState::Running,
            ))
            .after(CommandApplication),
    );
    app.add_systems(
        ApplyCommands,
        (|mut log: bevy_ecs::prelude::ResMut<HandlingOrderLog>| {
            log.0.push("event");
        })
        .in_set(EventHandling),
    );
    app.add_systems(
        Update,
        (|mut log: bevy_ecs::prelude::ResMut<HandlingOrderLog>| {
            log.0.push("showfile");
        })
        .in_set(ShowfileHandling),
    );

    app.update();

    let log = app.world().resource::<HandlingOrderLog>();
    assert_eq!(log.0, vec!["event", "showfile"]);
}

/// Test resource counting runs of client output, client feedback and DMX output systems.
#[derive(bevy_ecs::prelude::Resource, Default)]
struct OutputTickCounter {
    client_output: usize,
    client_feedback: usize,
    dmx_output: usize,
}

/// Verifies the backend's client output, client feedback and DMX output sets stop while runtime
/// output is paused and resume when it runs again.
#[tokio::test]
async fn output_sets_respect_runtime_output_state() {
    let mut app = build_empty_backend_app();
    app.insert_resource(OutputTickCounter::default());
    app.add_systems(
        Render,
        (
            (|mut counter: bevy_ecs::prelude::ResMut<OutputTickCounter>| {
                counter.client_output += 1
            })
            .in_set(ClientOutput),
            (|mut counter: bevy_ecs::prelude::ResMut<OutputTickCounter>| counter.dmx_output += 1)
                .in_set(DmxOutput),
        ),
    );
    app.add_systems(
        PostUpdate,
        (|mut counter: bevy_ecs::prelude::ResMut<OutputTickCounter>| counter.client_feedback += 1)
            .in_set(ClientFeedback),
    );

    app.insert_state(RuntimeOutputState::Paused);
    app.update();
    let counter = app.world().resource::<OutputTickCounter>();
    assert_eq!(
        (
            counter.client_output,
            counter.client_feedback,
            counter.dmx_output
        ),
        (0, 0, 0)
    );

    app.insert_state(RuntimeOutputState::Running);
    app.update();
    let counter = app.world().resource::<OutputTickCounter>();
    assert_eq!(
        (
            counter.client_output,
            counter.client_feedback,
            counter.dmx_output
        ),
        (1, 1, 1)
    );
}

/// Ensures the default rig contains the six built-in fixture families, drawn from their GDTF
/// geometry, and that they survive serialization.
#[test]
fn sample_fixtures_are_generic_and_self_contained() {
    let factory = WorldFactory::new(test_log_config(), false, false, true);
    let app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("sample world");
    let provider = app.world().resource::<FixtureDataProviderExt>();
    for fixture in provider.inner.iter() {
        assert_eq!(
            fixture.make, "Generic",
            "fixture {}",
            fixture.identifiers.id
        );
        let text = format!("{} {}", fixture.model, fixture.identifiers.label).to_lowercase();
        for brand in ["valava", "yuer", "martin", "chauvet"] {
            assert!(
                !text.contains(brand),
                "fixture {} contains {brand}",
                fixture.identifiers.id
            );
        }
    }
    assert_eq!(provider.inner.iter().count(), 56);
    for (id, count) in [
        (310, 40),
        (501, 2),
        (601, 115),
        (602, 123),
        (1004, 72),
        (1010, 38),
    ] {
        let fixture = provider
            .inner
            .iter()
            .find(|fixture| fixture.identifiers.id == id)
            .expect("built-in sample fixture");
        assert_eq!(fixture.elements.len(), count);
        let serialized = serde_json::to_string(&fixture).unwrap();
        let restored: nightfall_fixtures::fixture::Fixture =
            serde_json::from_str(&serialized).unwrap();
        assert_eq!(restored.elements, fixture.elements);
    }
}

/// The world a fresh process starts with, before any show is opened, never writes over the
/// draft of the show named "default", which shares its unset showfile name. Opening that draft
/// from the welcome screen saves the outgoing world first, and quitting saves the open show's
/// draft; neither touches the draft while no show is open.
#[test]
fn startup_world_leaves_the_default_show_draft_alone() {
    use bevy_ecs::system::RunSystemOnce;
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("empty data root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();

    let factory = WorldFactory::new(test_log_config(), false, false, false);
    let mut app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("create default sample show");
    crate::world_factory::persist_pending_sample_draft(&mut app).expect("persist sample draft");
    drop(app);
    let draft = root
        .path()
        .join("shows")
        .join("default.nightfall-show/draft");
    let fixture_count = crate::systems::showfile_events::read_showfile_snapshot_from_path(&draft)
        .expect("decode default draft")
        .fixtures
        .len();
    assert!(fixture_count > 0);

    nightfall::clear_active_show_data_dir();
    let mut startup = factory
        .build(initial_world_bootstrap(false))
        .expect("startup world");
    assert_eq!(save_outgoing_show_draft(&mut startup), None);
    let outcome = startup
        .world_mut()
        .run_system_once(
            |mut draft: crate::systems::showfile_events::OpenShowDraft| draft.save_if_dirty(),
        )
        .expect("run draft save");
    assert_eq!(
        outcome,
        Ok(crate::systems::showfile_events::DraftSaveOutcome::NoShowOpen)
    );
    let after = crate::systems::showfile_events::read_showfile_snapshot_from_path(&draft)
        .expect("decode default draft after startup save");
    assert_eq!(
        after.fixtures.len(),
        fixture_count,
        "fixtures in default draft"
    );

    drop(startup);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Creates and reloads a complete sample draft with no installed fixture or media assets.
#[test]
fn named_sample_show_is_standalone_and_recoverable() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("empty data root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();

    let factory = WorldFactory::new(test_log_config(), false, false, false);
    let request = PendingWorldSwap::NewShowfile {
        correlation_id: Uuid::new_v4(),
        showfile_name: Some("Sample Tour.nightfall-show".to_string()),
        include_sample_data: true,
    };
    let mut app = factory
        .build(request.bootstrap())
        .expect("create named sample show");
    assert_eq!(lifecycle_state(&app), AppState::Ready);
    assert_eq!(
        app.world()
            .resource::<super::systems::showfile_events::CurrentShowfile>()
            .name(),
        Some("Sample Tour")
    );
    assert!(
        app.world_mut()
            .query::<&TimecodeGenerator>()
            .iter(app.world())
            .all(|generator| !generator.state.is_active)
    );
    let draft = root
        .path()
        .join("shows")
        .join("Sample Tour.nightfall-show/draft");
    let snapshot = crate::systems::showfile_events::read_showfile_snapshot_from_path(&draft)
        .expect("decode sample draft");
    assert!(!snapshot.fixtures.is_empty());
    assert!(!snapshot.cues.is_empty());
    assert!(!snapshot.clips.is_empty());
    assert!(!snapshot.timelines.is_empty());
    assert!(
        snapshot
            .fixtures
            .iter()
            .all(|fixture| fixture.library_asset_etag.is_none())
    );
    assert_eq!(snapshot.timelines.len(), 2);
    for (timeline, asset) in snapshot
        .timelines
        .iter()
        .zip(crate::sample_data::SAMPLE_AUDIO)
    {
        assert!(timeline.audio_enabled);
        assert_eq!(timeline.audio_path, asset.relative_path);
        assert_eq!(
            std::fs::read(draft.join(&timeline.audio_path)).expect("installed bundled audio"),
            std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("assets/sample-audio")
                    .join(asset.filename)
            )
            .expect("source audio")
        );
    }
    assert!(
        snapshot.fx_module.is_empty(),
        "sample effects must not require installed WASM modules"
    );
    assert_eq!(snapshot.scene_objects.len(), 3);
    assert!(
        snapshot.scene_objects.iter().all(|object| matches!(
            &object.properties,
            nightfall_scene_objects::SceneObjectProperties::StageElement(properties)
                if properties.model_path.is_empty()
        )),
        "sample stage must use built-in primitives"
    );
    assert_eq!(snapshot.routes.output.len(), 15);
    assert!(
        snapshot
            .routes
            .output
            .iter()
            .all(|route| matches!(route.target, OutputTarget::Console { .. }))
    );
    assert!(snapshot.routes.disabled.is_empty());

    // Resolve every programmed selection against the generated inventory, including cue parts.
    let mut selections: Vec<_> = snapshot
        .groups
        .iter()
        .map(|group| group.selection.clone())
        .collect();
    selections.extend(snapshot.fx.iter().map(|fx| fx.selection.clone()));
    selections.extend(snapshot.step_fx.iter().map(|fx| fx.selection.clone()));
    for cue in &snapshot.cues {
        selections.extend(
            cue.clone()
                .flatten_instructions()
                .instructions
                .into_iter()
                .map(|instruction| instruction.selection),
        );
    }
    for flow in &snapshot.flows {
        for node in &flow.nodes {
            for port in &node.ports {
                if let Some(nightfall_flow::prelude::FlowValue::Selection(selection)) =
                    &port.default_value
                {
                    // Connected flow inputs use an empty fallback until their upstream node supplies a selection.
                    if selection != &SpatialSelection::default() {
                        selections.push(selection.clone());
                    }
                }
            }
        }
    }
    let mut state = bevy_ecs::system::SystemState::<
        nightfall_selection_runtime::SpatialSelectionResolver,
    >::new(app.world_mut());
    let resolver = state.get(app.world()).expect("selection resolver");
    let strobe_uids: std::collections::BTreeSet<_> = snapshot
        .fixtures
        .iter()
        .filter(|fixture| {
            (601..=606).contains(&fixture.identifiers.id)
                || (1004..=1009).contains(&fixture.identifiers.id)
        })
        .map(|fixture| fixture.identifiers.uid)
        .collect();
    for cue in snapshot.cues.iter().filter(|cue| {
        [
            "Red 100%",
            "Red Fade Out",
            "Green 100%",
            "Green Fade Out",
            "Blue 100%",
            "Blue Fade Out",
        ]
        .contains(&cue.identifiers.label.as_str())
    }) {
        for instruction in &cue.instructions {
            let selected: std::collections::BTreeSet<_> = resolver
                .resolve(&instruction.selection)
                .value
                .canonical
                .into_iter()
                .map(|fixture| fixture.fixture_uid)
                .collect();
            assert_eq!(
                selected, strobe_uids,
                "{} must target all strobes",
                cue.identifiers.label
            );
        }
    }
    let fanned_cue = snapshot
        .cues
        .iter()
        .find(|cue| cue.identifiers.id == 30)
        .expect("cue 30.30");
    assert_eq!(
        fanned_cue.instructions[0]
            .assertions
            .values
            .get(&Attribute::Tilt),
        Some(&ValueSource::Inline(ParameterValue::AbsolutePercent {
            value: (-0.3).into()
        }))
    );
    for selection in selections {
        let resolved = resolver.resolve(&selection);
        assert!(
            !resolved.is_partial(),
            "sample selection {selection:?}: {:?}",
            resolved.issues
        );
        assert!(
            !resolved.value.canonical.is_empty(),
            "sample selection must not be empty: {selection:?}"
        );
    }
    let saves = std::fs::read_dir(
        root.path()
            .join("shows")
            .join("Sample Tour.nightfall-show")
            .join("revisions"),
    )
    .expect("a new show has a folder for its saves");
    assert_eq!(saves.count(), 0);
    let fixture_count = snapshot.fixtures.len();
    drop(app);
    nightfall::clear_active_show_data_dir();
    let recovered = factory
        .build(WorldBootstrap::Showfile {
            name: Some("Sample Tour".to_string()),
            source: draft,
        })
        .expect("recover standalone sample draft");
    assert_eq!(
        recovered
            .world()
            .resource::<FixtureDataProviderExt>()
            .inner
            .iter()
            .count(),
        fixture_count
    );
    assert_eq!(
        recovered
            .world()
            .resource::<DataProvider<Timeline>>()
            .iter()
            .count(),
        snapshot.timelines.len()
    );
    assert_eq!(
        recovered
            .world()
            .resource::<nightfall_scene_objects::prelude::SceneObjectDataProvider>()
            .iter()
            .count(),
        3
    );
    assert_eq!(
        recovered.world().resource::<OutputRoutes>().routes.len(),
        15
    );
    for asset in crate::sample_data::SAMPLE_AUDIO {
        assert_eq!(
            std::fs::read(
                nightfall::active_show_data_dir()
                    .unwrap()
                    .join(asset.relative_path)
            )
            .expect("recovered bundled audio"),
            std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("assets/sample-audio")
                    .join(asset.filename)
            )
            .expect("source audio")
        );
    }
    drop(recovered);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Installs bundled audio for unnamed CLI/fallback samples before the runtime starts.
#[test]
fn unnamed_sample_show_installs_bundled_audio_before_runtime() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("empty sample data root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();
    let factory = WorldFactory::new(test_log_config(), false, false, false);
    let mut app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("in-memory sample world");
    assert!(
        !root
            .path()
            .join("shows")
            .join("default.nightfall-show/draft")
            .exists()
    );
    crate::world_factory::persist_pending_sample_draft(&mut app)
        .expect("install runtime sample assets");
    let draft = root
        .path()
        .join("shows")
        .join("default.nightfall-show/draft");
    assert!(draft.join("showfile.json.gz").is_file());
    for asset in crate::sample_data::SAMPLE_AUDIO {
        assert_eq!(
            std::fs::read(draft.join(asset.relative_path)).expect("installed sample audio"),
            std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("assets/sample-audio")
                    .join(asset.filename)
            )
            .expect("source audio")
        );
    }
    drop(app);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// External resource updates affect new shows without altering existing show-owned audio.
#[test]
fn sample_audio_resources_can_change_without_recompilation() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().unwrap();
    let resources = tempfile::tempdir().unwrap();
    let audio = resources.path().join("sample-audio");
    std::fs::create_dir(&audio).unwrap();
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();
    let config = RuntimeConfig {
        resource_dir: Some(resources.path().to_path_buf()),
        ..RuntimeConfig::default()
    };
    let factory = WorldFactory::for_config(test_log_config(), config);
    for name in ["First", "Second"] {
        for asset in crate::sample_data::SAMPLE_AUDIO {
            std::fs::write(
                audio.join(asset.filename),
                format!("ID3 {name} {}", asset.filename),
            )
            .unwrap();
        }
        let _ = factory
            .build(WorldBootstrap::SampleData {
                showfile_name: Some(name.to_string()),
            })
            .unwrap();
    }
    for name in ["First", "Second"] {
        for asset in crate::sample_data::SAMPLE_AUDIO {
            assert_eq!(
                std::fs::read(
                    root.path()
                        .join("shows")
                        .join(format!("{name}.nightfall-show/draft"))
                        .join(asset.relative_path)
                )
                .unwrap(),
                format!("ID3 {name} {}", asset.filename).as_bytes()
            );
        }
    }
    std::fs::write(
        audio.join("lofi.mp3"),
        b"version https://git-lfs.github.com/spec/v1\n",
    )
    .unwrap();
    assert!(
        factory
            .build(WorldBootstrap::SampleData {
                showfile_name: Some("Pointer".into())
            })
            .is_err()
    );
    assert!(
        !root
            .path()
            .join("shows")
            .join("Pointer.nightfall-show/draft")
            .exists()
    );
    std::fs::remove_dir_all(&audio).unwrap();
    assert!(
        factory
            .build(WorldBootstrap::SampleData {
                showfile_name: Some("Missing".into())
            })
            .is_err()
    );
    assert!(
        !root
            .path()
            .join("shows")
            .join("Missing.nightfall-show/draft")
            .exists()
    );
    let _ = factory
        .build(WorldBootstrap::Empty {
            showfile_name: Some("Empty".into()),
        })
        .unwrap();
    let _ = factory
        .build(WorldBootstrap::Showfile {
            name: Some("First".into()),
            source: root.path().join("shows").join("First.nightfall-show/draft"),
        })
        .unwrap();
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Returns the IDs of every running clip and every running or releasing sequence.
///
/// Sample flash sequences share their clip's ID. A flash despawns its clip when its last
/// cue fires, while its sequence lives on through the release fade, so the sequence keeps
/// a short flash observable to a frame-sampling test.
fn active_clip_and_sequence_ids(app: &mut App) -> Vec<u32> {
    use nightfall_clips::MaterializedClip;
    use nightfall_cues::prelude::MaterializedSequence;
    let mut ids: Vec<u32> = app
        .world_mut()
        .query::<&MaterializedClip>()
        .iter(app.world())
        .map(|clip| clip.clip_id)
        .collect();
    ids.extend(
        app.world_mut()
            .query::<&MaterializedSequence>()
            .iter(app.world())
            .map(|sequence| sequence.sequence.identifiers.id),
    );
    ids
}

/// Plays the Rap timeline in real time into bar 5 and verifies each lane's one-shot clips:
/// a snap on every bar line, the bass line loop from its first note, the synth rows loop
/// from the start of playback, the running hat dot, and the wash pulse on the vocal into
/// bar 5.
#[tokio::test]
async fn world_factory_sample_rap_timeline_fires_one_shot_clips() {
    use nightfall_timecode::prelude::TimecodeGenerator;
    let factory = WorldFactory::new(test_log_config(), false, false, false);
    let mut app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("sample world");
    queue_startup_command(&mut app, "test", "timecode 2 start".to_owned());

    let mut snap_starts = 0;
    let mut snap_was_active = false;
    let mut first_seen: HashMap<u32, Duration> = HashMap::new();
    let mut position = Duration::ZERO;
    let deadline = Instant::now() + Duration::from_secs(30);
    while position < Duration::from_millis(6_000) && Instant::now() < deadline {
        app.update();
        position = app
            .world_mut()
            .query::<&TimecodeGenerator>()
            .iter(app.world())
            .find(|generator| generator.timecode.identifiers.id == 2)
            .map(|generator| generator.state.current_time)
            .unwrap_or_default();
        let active = active_clip_and_sequence_ids(&mut app);
        let snap_active = active.contains(&16);
        snap_starts += usize::from(snap_active && !snap_was_active);
        snap_was_active = snap_active;
        for clip_id in active {
            first_seen.entry(clip_id).or_insert(position);
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(
        position >= Duration::from_millis(6_000),
        "timecode 2 stalled at {position:?}"
    );
    // Bar lines at 0.01, 1.43, 2.86, 4.29, and 5.72 s.
    assert_eq!(snap_starts, 5, "snap should flash once per bar");
    let seen = |clip_id: u32, what: &str| {
        *first_seen
            .get(&clip_id)
            .unwrap_or_else(|| panic!("{what} (clip {clip_id}) never fired"))
    };
    assert!(
        seen(410, "bass line") >= Duration::from_millis(600),
        "the bass line starts on its first note at bar 1 beat 2.875 (0.68 s)"
    );
    // The loop starts at SMPTE frame 4 (0.13 s), but the first polled frame can land a
    // few hundred milliseconds in.
    assert!(
        seen(412, "synth rows") < Duration::from_millis(500),
        "the synth starts with playback"
    );
    seen(416, "hat run");
    assert!(
        seen(417, "vocal pulse") >= Duration::from_millis(5_600),
        "the wash pulse waits for the vocal into bar 5"
    );
    assert!(
        seen(34, "vocal sparkle") >= Duration::from_millis(5_600),
        "the sparkle waits for the vocal into bar 5"
    );
}

/// Plays the Lo-fi timeline in real time through bar 4 and verifies the phrase-ending
/// accents: a full bstrip flash on bar 2's repeated note, then top-then-bottom flashes on
/// bar 4's falling note, all over the restarting rainbow pulse.
#[tokio::test]
async fn world_factory_sample_lofi_timeline_flashes_phrase_endings() {
    use nightfall_timecode::prelude::TimecodeGenerator;
    let factory = WorldFactory::new(test_log_config(), false, false, false);
    let mut app = factory
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("sample world");
    queue_startup_command(&mut app, "test", "timecode 1 start".to_owned());

    let mut first_seen: HashMap<u32, Duration> = HashMap::new();
    let mut position = Duration::ZERO;
    let deadline = Instant::now() + Duration::from_secs(30);
    while position < Duration::from_millis(8_900) && Instant::now() < deadline {
        app.update();
        position = app
            .world_mut()
            .query::<&TimecodeGenerator>()
            .iter(app.world())
            .find(|generator| generator.timecode.identifiers.id == 1)
            .map(|generator| generator.state.current_time)
            .unwrap_or_default();
        for clip_id in active_clip_and_sequence_ids(&mut app) {
            first_seen.entry(clip_id).or_insert(position);
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(
        position >= Duration::from_millis(8_900),
        "timecode 1 stalled at {position:?}"
    );
    assert!(
        first_seen.contains_key(&406),
        "rainbow pulse should run in the groove"
    );
    assert!(
        first_seen.contains_key(&418),
        "the wash strips should flash on the beat 1 snare"
    );
    let flash = first_seen
        .get(&407)
        .expect("bar 2 should flash every bstrip");
    let top = first_seen
        .get(&408)
        .expect("bar 4 should flash the top tiers");
    let bottom = first_seen
        .get(&409)
        .expect("bar 4 should flash the bottom tiers");
    assert!(
        flash < top && top < bottom,
        "flash {flash:?}, top {top:?}, bottom {bottom:?}"
    );
}

/// Returns the names of the message types each system in `schedule` reads without writing, and
/// of the message types it writes, keyed by system name.
fn schedule_message_access(
    world: &mut World,
    schedule: &mut Schedule,
    message_ids: &[(ComponentId, String)],
) -> Vec<(String, Vec<String>, Vec<String>)> {
    let graph = schedule.graph_mut();
    let keys: Vec<_> = graph.systems.iter().map(|(key, _, _)| key).collect();
    keys.into_iter()
        .filter_map(|key| {
            let system = graph.systems.get_mut(key)?;
            let name = system.name().to_string();
            let SystemAccess::Shared(access) = system.initialize(world) else {
                return None;
            };
            let access = access.combined_access();
            if access.has_read_all() {
                return None;
            }
            let reads = message_ids
                .iter()
                .filter(|(id, _)| access.has_read(*id) && !access.has_write(*id))
                .map(|(_, message)| message.clone())
                .collect();
            let writes = message_ids
                .iter()
                .filter(|(id, _)| access.has_write(*id))
                .map(|(_, message)| message.clone())
                .collect();
            Some((name, reads, writes))
        })
        .collect()
}

/// Verifies render systems only read messages written by other render systems.
///
/// Input-only updates can run between two render passes, and messages expire after two buffer
/// swaps, so a render system reading a message written outside the render schedule can miss it.
/// Input that render systems depend on must be applied to world state in the input sets instead.
///
/// Exclusive systems and systems reading the whole world are skipped because their access covers
/// every message, and the order of
/// writers and readers inside the render schedule is not checked.
#[test]
fn render_systems_only_read_messages_written_in_render() {
    let mut app = build_empty_backend_app();
    let world = app.world_mut();
    let message_ids: Vec<_> = world
        .components()
        .iter_registered()
        .map(|(id, info)| (id, info.name().to_string()))
        .filter(|(_, name)| name.starts_with("bevy_ecs::message::messages::Messages<"))
        .collect();
    assert!(
        !message_ids.is_empty(),
        "message resources should be registered"
    );

    let mut schedules = world
        .remove_resource::<Schedules>()
        .expect("app should have schedules");
    let mut render_access = Vec::new();
    let mut other_writers: HashMap<String, Vec<String>> = HashMap::new();
    for (_, schedule) in schedules.iter_mut() {
        let is_render = schedule.label() == Render.intern();
        let access = schedule_message_access(world, schedule, &message_ids);
        if is_render {
            render_access = access;
        } else {
            for (system, _, writes) in access {
                for message in writes {
                    other_writers
                        .entry(message)
                        .or_default()
                        .push(system.clone());
                }
            }
        }
    }
    world.insert_resource(schedules);
    assert!(
        !render_access.is_empty(),
        "render schedule should have systems"
    );

    let render_writes: std::collections::HashSet<_> = render_access
        .iter()
        .flat_map(|(_, _, writes)| writes.iter().cloned())
        .collect();
    let violations: Vec<_> = render_access
        .iter()
        .flat_map(|(system, reads, _)| reads.iter().map(move |message| (system, message)))
        .filter(|(_, message)| {
            !render_writes.contains(*message) || other_writers.contains_key(*message)
        })
        .map(|(system, message)| match other_writers.get(message) {
            Some(writers) => {
                format!(
                    "{system} reads {message}, written outside the render schedule by {writers:?}"
                )
            }
            None => format!("{system} reads {message}, which no render system writes"),
        })
        .collect();
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

/// Builds a sample-data world with seeded clips, faders, and timelines.
fn sample_app() -> App {
    WorldFactory::new(test_log_config(), false, false, false)
        .build(WorldBootstrap::SampleData {
            showfile_name: None,
        })
        .expect("sample world")
}

/// Invokes one action in a fresh sample world and returns its submitted command's result.
fn run_sample_action(invocation: nightfall_actions::ActionInvocation) -> Option<CommandOutcome> {
    run_action(&mut sample_app(), invocation)
}

/// Invokes one action and returns the terminal result of the command it submitted.
fn run_action(
    app: &mut App,
    invocation: nightfall_actions::ActionInvocation,
) -> Option<CommandOutcome> {
    use nightfall_actions::{InvocationOutcome, InvocationResult};

    app.world_mut().write_message(invocation);

    let mut submitted = None;
    let mut outcome = None;
    for _ in 0..5 {
        app.update();
        if submitted.is_none() {
            submitted = app
                .world_mut()
                .resource_mut::<Messages<InvocationResult>>()
                .drain()
                .find_map(|result| match result.outcome {
                    InvocationOutcome::Submitted { command_id } => Some(command_id),
                    _ => None,
                });
        }
        if let Some(command_id) = submitted {
            outcome = app
                .world_mut()
                .resource_mut::<Messages<CommandResult>>()
                .drain()
                .find(|result| result.command_id == command_id)
                .map(|result| result.outcome);
        }
        if outcome.is_some() {
            break;
        }
    }

    assert!(submitted.is_some(), "action should submit a command");
    outcome
}

/// Verifies a hardware-triggered clip action runs through tracked command dispatch end to end.
#[tokio::test]
async fn automation_clip_action_completes_tracked_command() {
    use nightfall_actions::{ActionInvocation, ActionSurface};
    use nightfall_clips::start_clip_action;

    let mut app = sample_app();
    let clip_uid = app
        .world_mut()
        .query::<&Clip>()
        .iter(app.world())
        .find(|clip| clip.identifiers.id == 1)
        .map(|clip| clip.identifiers.uid)
        .expect("sample data should seed clip 1");
    let outcome = run_action(
        &mut app,
        ActionInvocation::trigger(start_clip_action(clip_uid), ActionSurface::Midi)
            .with_source("MIDI test device"),
    );

    assert_eq!(outcome, Some(CommandOutcome::succeeded()));
}

/// Verifies an OSC-triggered eval action expands and completes in the pending command stage.
#[tokio::test]
async fn automation_eval_action_expands_and_completes() {
    use nightfall_actions::desk_eval_action;
    use nightfall_actions::{ActionInvocation, ActionSurface};

    let outcome = run_sample_action(ActionInvocation::trigger(
        desk_eval_action("clip 1 start"),
        ActionSurface::Osc,
    ));

    assert_eq!(outcome, Some(CommandOutcome::succeeded()));
}

/// Verifies a mapped fader Go starts the fader's assigned clip like the UI Go button.
#[tokio::test]
async fn automation_control_go_starts_assigned_clip() {
    use nightfall_actions::{ActionInvocation, ActionSurface};
    use nightfall_clips::MaterializedClip;
    use nightfall_controls::prelude::fader_go_action;

    let mut app = sample_app();
    let outcome = run_action(
        &mut app,
        ActionInvocation::trigger(fader_go_action(1), ActionSurface::Midi),
    );
    app.update();

    assert_eq!(outcome, Some(CommandOutcome::succeeded()));
    let mut clips = app.world_mut().query::<&MaterializedClip>();
    assert!(
        clips.iter(app.world()).any(|clip| clip.clip_id == 1),
        "fader 1's clip should be running after Go"
    );
}

/// Verifies the timeline toggle action starts and then pauses the linked timecode.
#[tokio::test]
async fn automation_timeline_toggle_starts_then_pauses_timecode() {
    use nightfall_actions::{ActionInvocation, ActionSurface};
    use nightfall_timeline::prelude::{
        TIMELINE_TOGGLE_PLAYBACK_ACTION_ID, Timeline, timeline_transport_action,
    };

    let mut app = sample_app();
    let timeline = app
        .world()
        .resource::<DataProvider<Timeline>>()
        .iter()
        .next()
        .map(|entry| entry.value().clone())
        .expect("sample data should seed a timeline");
    let toggle = || {
        ActionInvocation::trigger(
            timeline_transport_action(TIMELINE_TOGGLE_PLAYBACK_ACTION_ID, timeline.identifiers.uid),
            ActionSurface::Midi,
        )
    };
    let is_running = |app: &mut App| {
        let mut generators = app.world_mut().query::<&TimecodeGenerator>();
        generators.iter(app.world()).any(|generator| {
            generator.timecode.identifiers.uid == timeline.timecode_uid && generator.state.is_active
        })
    };

    let started = run_action(&mut app, toggle());
    let running_after_start = is_running(&mut app);
    let paused = run_action(&mut app, toggle());

    assert_eq!(started, Some(CommandOutcome::succeeded()));
    assert!(
        running_after_start,
        "toggle should start the linked timecode"
    );
    assert_eq!(paused, Some(CommandOutcome::succeeded()));
    assert!(
        !is_running(&mut app),
        "second toggle should pause the timecode"
    );
}

/// Verifies the programmer clear action completes through its tracked command.
#[tokio::test]
async fn automation_programmer_clear_completes() {
    use nightfall_actions::{ActionInvocation, ActionReference, ActionSurface};

    let outcome = run_sample_action(ActionInvocation::trigger(
        ActionReference::new("programmer.clear", serde_json::json!({})),
        ActionSurface::Osc,
    ));

    assert_eq!(outcome, Some(CommandOutcome::succeeded()));
}

mod cue_undo;
mod desk_harness;
mod macros;
#[cfg(all(feature = "artnet", feature = "sacn"))]
mod packet_timing;
mod park;
mod rerun_safety;
mod schedule_split;
mod timeline_undo;
mod undo_groups;
