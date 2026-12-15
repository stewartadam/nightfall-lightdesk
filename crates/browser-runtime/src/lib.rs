// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The browser demo engine: a reduced Nightfall engine that runs in a web worker.
//!
//! [`BrowserEngine`] builds the engine from a sample showfile with the shared [`ShowPlugins`]
//! and a built-in fixture library, leaving out native-only crates such as the network
//! transports. The worker calls [`BrowserEngine::tick_core`] at the engine's frame rate, queues client
//! commands and updates for the next tick, and drains the encoded messages that a websocket
//! would otherwise carry.

#![warn(missing_docs)]

#[cfg(target_os = "wasi")]
mod abi;
pub mod api;
pub mod fixture_library;

use std::path::PathBuf;
#[cfg(target_os = "wasi")]
use std::sync::atomic::{AtomicU8, Ordering};

use async_channel::{Receiver, Sender};
use bevy_app::{App, PluginGroup, Update};
use bevy_diagnostic::{EntityCountDiagnosticsPlugin, FrameCountPlugin, FrameTimeDiagnosticsPlugin};
use bevy_ecs::prelude::*;
use bevy_state::prelude::NextState;
use bevy_time::{TimePlugin, TimeUpdateStrategy};
use nightfall_composition::ShowPlugins;
use nightfall_engine::logging::LogConfig;
use nightfall_engine::prelude::{
    AppState, ClientBridgeHost, ClientFeedAppExt, ClientId, CommandApplication, CommandEnvelope,
    CommandError, CommandJsonEnvelope, CommandResponder, CommandSender, EngineCommand,
    ObjectChangePublication, OutboundFrame, ReplyTarget, RuntimeCapabilities, SettingsSync,
    UpdateJsonEnvelope, disk_storage_available,
};
use nightfall_fixtures::prelude::FixturePlugin;
use nightfall_framepace::prelude::{FramepaceSettings, Limiter};
use nightfall_showfile_storage::{CurrentShowfile, DraftSaveStatus, ShowfileCleanSnapshotHash};
use nightfall_timeline::prelude::TimelinePlugin;
use serde::Serialize;

use crate::fixture_library::BuiltinFixtureLibraryPlugin;

const MAX_TICK_DELTA_MS: f64 = 100.0;
/// Worker tick rate until an `fps` command changes it.
const DEFAULT_TICK_RATE_HZ: f64 = 60.0;
/// Slowest worker tick rate, matching the frame delta clamp.
const MIN_TICK_RATE_HZ: f64 = 1_000.0 / MAX_TICK_DELTA_MS;
/// Fastest worker tick rate, also used when an `fps 0` command turns the limit off.
const MAX_TICK_RATE_HZ: f64 = 120.0;
#[cfg(test)]
const TEST_SAMPLE_ID: &str = "nightfall-demo-v1";
#[cfg(test)]
const TEST_SHOWFILE_GZ: &[u8] =
    include_bytes!("../../../webui/public/nightfall-demo.nightfall-show/showfile.json.gz");
#[cfg(target_os = "wasi")]
static CONSTRUCTION_STAGE: AtomicU8 = AtomicU8::new(0);

/// Static and accumulated runtime information exposed to the worker host.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeInfo {
    /// Stable identifier for the deterministic sample loaded into this runtime.
    pub sample_id: String,
    /// Number of engine frames advanced since creation.
    pub tick_count: u64,
    /// Most recent caller-supplied frame delta in milliseconds.
    pub requested_delta_ms: f64,
    /// Most recent clamped frame delta in milliseconds.
    pub applied_delta_ms: f64,
    /// Upper bound applied to frame deltas after a suspended browser resumes.
    pub max_delta_ms: f64,
}

/// Browser-owned engine instance that runs entirely inside a dedicated worker.
///
/// The worker reaches it through the plain exports in the `abi` module, which hold the single
/// instance a demo page runs.
pub struct BrowserEngine {
    app: App,
    command_tx: CommandSender,
    update_tx: Sender<UpdateJsonEnvelope>,
    output_rx: Receiver<OutboundFrame>,
    runtime_info: RuntimeInfo,
}

/// Record the current runtime construction stage for browser panic diagnostics.
fn set_construction_stage(stage: u8) {
    #[cfg(target_os = "wasi")]
    CONSTRUCTION_STAGE.store(stage, Ordering::Relaxed);
    #[cfg(not(target_os = "wasi"))]
    let _ = stage;
}

/// Describe the runtime construction stage active when a browser panic occurred.
#[cfg(target_os = "wasi")]
fn construction_stage_name(stage: u8) -> &'static str {
    match stage {
        1 => "adding the show plugins",
        2 => "loading the demo showfile",
        3 => "attaching the client bridge host",
        4 => "running startup frame one",
        5 => "running startup frame two",
        6 => "running startup frame three",
        7 => "applying the ready-state frame",
        _ => "outside runtime construction",
    }
}

/// Where a new demo engine gets its show.
pub enum DemoShowSource<'a> {
    /// Canonical showfile JSON applied without storage, for browsers that cannot give the
    /// engine persistent storage. Saving and opening shows fail fast.
    Json(&'a str),
    /// A named show folder in the data directory, which the engine loads, saves and backs up
    /// through `std::fs` like the desktop app.
    Stored {
        /// Data directory holding show folders, drafts and backups.
        data_dir: PathBuf,
        /// Name of the show folder to open.
        show_name: &'a str,
    },
}

impl BrowserEngine {
    /// Build the engine core independently of JavaScript bindings for native verification.
    pub fn create_core(sample_id: String, source: DemoShowSource<'_>) -> Result<Self, String> {
        if sample_id.trim().is_empty() {
            return Err("Browser demo sample ID must not be empty".to_owned());
        }

        let mut app = App::new();
        app.insert_resource(RuntimeCapabilities::embedded_demo(matches!(
            source,
            DemoShowSource::Stored { .. }
        )));
        app.add_plugins(TimePlugin);
        app.insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::ZERO,
        ));
        // Real time advances by the host tick delta, so these report the worker's engine rate.
        app.add_plugins((
            FrameCountPlugin,
            FrameTimeDiagnosticsPlugin::default(),
            EntityCountDiagnosticsPlugin::default(),
        ));
        // The worker paces ticks itself, so only the `fps` command handling is shared with the
        // native frame limiter, whose sleeping limiter cannot run in a browser.
        app.insert_resource(
            FramepaceSettings::default()
                .with_limiter(Limiter::from_framerate(DEFAULT_TICK_RATE_HZ)),
        );
        app.add_systems(
            nightfall_engine::prelude::ApplyCommands,
            (nightfall_framepace::handle_events, reject_quit_commands)
                .in_set(nightfall_engine::prelude::EventHandling),
        );
        set_construction_stage(1);
        app.add_plugins(
            ShowPlugins {
                log_config: LogConfig::disconnected(),
                timeline: TimelinePlugin::browser_demo(),
            }
            .build()
            .add_after::<FixturePlugin>(BuiltinFixtureLibraryPlugin),
        );
        add_showfile_storage(&mut app);
        set_construction_stage(2);
        match source {
            DemoShowSource::Json(showfile_json) => {
                let snapshot = nightfall_showfile::parse_showfile_snapshot_json(
                    showfile_json,
                    &format!("embedded browser sample {sample_id}"),
                )?;
                nightfall_showfile::apply_showfile_snapshot_to_world(app.world_mut(), snapshot)?;
            }
            DemoShowSource::Stored {
                data_dir,
                show_name,
            } => load_stored_show(&mut app, data_dir, show_name)?,
        }

        set_construction_stage(3);
        let (command_tx, update_tx, output_rx) = {
            let mut host = app.world_mut().resource_mut::<ClientBridgeHost>();
            let output_rx = host
                .take_output_receiver()
                .ok_or_else(|| "Browser runtime output receiver was already attached".to_owned())?;
            (host.command_sender(), host.update_sender(), output_rx)
        };
        settle_loaded_runtime(&mut app);
        set_construction_stage(0);

        Ok(Self {
            app,
            command_tx,
            update_tx,
            output_rx,
            runtime_info: RuntimeInfo {
                sample_id,
                tick_count: 0,
                requested_delta_ms: 0.0,
                applied_delta_ms: 0.0,
                max_delta_ms: MAX_TICK_DELTA_MS,
            },
        })
    }

    /// Queue one parsed command envelope without entering an async executor.
    ///
    /// Commands are attributed to the runtime's single embedded client session.
    pub fn enqueue_command_core(&self, mut envelope: CommandJsonEnvelope) -> Result<(), String> {
        envelope.reply_target = ReplyTarget::Client(ClientId::EMBEDDED);
        self.command_tx
            .try_send(envelope)
            .map_err(|error| format!("Unable to enqueue browser command: {error}"))
    }

    /// Queue one parsed update envelope without entering an async executor.
    pub fn enqueue_update_core(&self, envelope: UpdateJsonEnvelope) -> Result<(), String> {
        self.update_tx
            .try_send(envelope)
            .map_err(|error| format!("Unable to enqueue browser update: {error}"))
    }

    /// Advance one Bevy frame and retain the host delta used for feasibility telemetry.
    pub fn tick_core(&mut self, delta_ms: f64) -> f64 {
        let requested_delta_ms = if delta_ms.is_finite() {
            delta_ms.max(0.0)
        } else {
            0.0
        };
        let applied_delta_ms = requested_delta_ms.min(MAX_TICK_DELTA_MS);
        self.runtime_info.requested_delta_ms = requested_delta_ms;
        self.runtime_info.applied_delta_ms = applied_delta_ms;
        self.runtime_info.tick_count += 1;
        *self.app.world_mut().resource_mut::<TimeUpdateStrategy>() =
            TimeUpdateStrategy::ManualDuration(std::time::Duration::from_secs_f64(
                applied_delta_ms / 1_000.0,
            ));
        self.app.update();
        applied_delta_ms
    }

    /// Resolve the `fps` frame limit into the worker's tick rate.
    ///
    /// A disabled limit runs at the fastest supported rate, and requested rates are clamped to
    /// what the worker timer and the frame delta clamp support.
    pub fn tick_rate_hz_core(&self) -> f64 {
        match self.app.world().resource::<FramepaceSettings>().limiter {
            Limiter::Manual(interval) if !interval.is_zero() => {
                (1.0 / interval.as_secs_f64()).clamp(MIN_TICK_RATE_HZ, MAX_TICK_RATE_HZ)
            }
            _ => MAX_TICK_RATE_HZ,
        }
    }

    /// Copy all pending encoded messages into host-owned byte buffers.
    ///
    /// The embedded page is the runtime's only client, so every frame is delivered
    /// whatever its audience.
    pub fn drain_output_core(&self) -> Vec<Vec<u8>> {
        let mut output = Vec::new();
        while let Ok(frame) = self.output_rx.try_recv() {
            output.push(frame.bytes);
        }
        output
    }
}

/// Registers the desktop showfile lifecycle: the open show's identity, draft status, and the
/// command handler that saves, opens, imports and exports shows when the engine has storage.
///
/// Showfile commands run after this frame's commands and settings changes, as on desktop, so a
/// save sees what the same frame changed.
fn add_showfile_storage(app: &mut App) {
    // Save and load borrow every show store, including ones for input plugins the demo leaves
    // out, such as MIDI and OSC mappings when another crate in the build enables them.
    nightfall_showfile::initialize_showfile_resources(app.world_mut());
    app.insert_resource(CurrentShowfile::default());
    app.init_resource::<ShowfileCleanSnapshotHash>();
    app.init_resource::<DraftSaveStatus>();
    app.add_resource_feed::<DraftSaveStatus>();
    app.add_systems(
        Update,
        (
            nightfall_showfile_storage::handle_events.run_if(disk_storage_available),
            ApplyDeferred,
            nightfall_showfile_storage::mirror_draft_save_status
                .run_if(resource_changed::<DraftSaveStatus>),
        )
            .chain()
            .after(CommandApplication)
            .after(SettingsSync)
            .before(ObjectChangePublication),
    );
}

/// Opens the named show folder in `data_dir` through the same loader the desktop app uses at
/// startup, so the demo's show comes from storage rather than from the page.
fn load_stored_show(app: &mut App, data_dir: PathBuf, show_name: &str) -> Result<(), String> {
    nightfall::set_nightfall_data_dir(Some(data_dir));
    nightfall_showfile_storage::select_library_show_storage();
    let source = nightfall_showfile_storage::paths::library_showfile_dir_path(Some(show_name))?;
    nightfall_showfile_storage::load_showfile_into_world(
        app.world_mut(),
        Some(show_name),
        source.clone(),
    )?;
    nightfall_showfile_storage::refresh_clean_snapshot_hash_after_showfile_bootstrap(
        app.world_mut(),
        Some(show_name),
        &source,
    )
}

/// Run startup systems to completion and expose the loaded showfile as ready.
fn settle_loaded_runtime(app: &mut App) {
    set_construction_stage(4);
    app.update();
    set_construction_stage(5);
    app.update();
    set_construction_stage(6);
    app.update();
    app.world_mut()
        .resource_mut::<NextState<AppState>>()
        .set(AppState::Ready);
    set_construction_stage(7);
    app.update();
}

/// Fails `quit` commands, since the page hosting the demo, not the engine, decides when it
/// closes; without this the command would never finish.
fn reject_quit_commands(
    mut events: MessageReader<CommandEnvelope<EngineCommand>>,
    mut responder: CommandResponder,
) {
    for event in events
        .read()
        .filter(|event| matches!(event.command, EngineCommand::Quit))
    {
        if let Err(error) = responder.fail(
            event.command_id,
            CommandError::new(
                "browser.quit_unavailable",
                "The browser demo cannot quit; close its tab instead.",
            ),
        ) {
            tracing::error!(command_id = %event.command_id, %error, "quit_command_failure_failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::sync::OnceLock;

    use flate2::read::GzDecoder;
    use serde_json::{Value, json};
    use uuid::Uuid;

    use super::*;

    /// Inflate the packaged gzip demo show once and share its JSON text across tests.
    pub(crate) fn test_showfile_json() -> &'static str {
        static JSON: OnceLock<String> = OnceLock::new();
        JSON.get_or_init(|| {
            let mut json = String::new();
            GzDecoder::new(TEST_SHOWFILE_GZ)
                .read_to_string(&mut json)
                .expect("demo showfile should be valid gzip-compressed UTF-8");
            json
        })
    }

    /// Build the packaged demo show through the canonical JSON load boundary.
    pub(crate) fn sample_engine() -> BrowserEngine {
        BrowserEngine::create_core(
            TEST_SAMPLE_ID.to_owned(),
            DemoShowSource::Json(test_showfile_json()),
        )
        .expect("runtime should initialize from the demo showfile")
    }

    /// Decode one discriminator-prefixed engine publication into JSON.
    ///
    /// Returns `None` for publications carrying CBOR byte strings (such as DMX output
    /// buffers), which have no JSON representation and are not inspected by these tests.
    pub(crate) fn decode_publication(bytes: &[u8]) -> Option<Value> {
        assert!(
            !bytes.is_empty(),
            "publication must contain a discriminator"
        );
        minicbor_serde::from_slice(&bytes[1..]).ok()
    }

    /// Verify resync publishes the complete deterministic demo before its completion fence.
    #[test]
    fn resync_command_runs_through_browser_composition() {
        let mut engine = sample_engine();
        let command_id = Uuid::from_u128(0x8df0_f914_1491_4c43_a5e7_b53c_2fd2_0001);
        let envelope = serde_json::from_value(json!({
            "command_id": command_id,
            "module": "EngineCommand",
            "command": { "type": "ResyncState" }
        }))
        .expect("command envelope should deserialize");

        engine
            .enqueue_command_core(envelope)
            .expect("command should enqueue");
        engine.tick_core(16.0);
        engine.tick_core(16.0);
        let messages = engine
            .drain_output_core()
            .iter()
            .filter_map(|bytes| decode_publication(bytes))
            .collect::<Vec<_>>();
        let types = messages
            .iter()
            .filter_map(|message| message.get("type").and_then(Value::as_str))
            .collect::<Vec<_>>();
        let command_id_text = command_id.simple().to_string();

        assert!(types.contains(&"FixtureDefinitions"));
        assert!(types.contains(&"ParameterLayout"));
        assert!(types.contains(&"ResyncComplete"));
        assert!(types.contains(&"CommandResult"));
        let capability_index = types
            .iter()
            .position(|message_type| *message_type == "RuntimeCapabilities")
            .expect("resync should publish runtime capabilities");
        let completion_index = types
            .iter()
            .position(|message_type| *message_type == "ResyncComplete")
            .expect("resync should publish its completion fence");
        assert!(capability_index < completion_index);
        let capabilities = &messages[capability_index]["data"];
        assert_eq!(capabilities["runtime_mode"], "EmbeddedDemo");
        assert_eq!(capabilities["timeline_audio"], "BundledBrowser");
        assert_eq!(capabilities["fx_modules"], "Unavailable");
        assert_eq!(capabilities["fixture_library"], "BuiltInOnly");
        let fixtures = messages
            .iter()
            .find(|message| message["type"] == "FixtureDefinitions")
            .and_then(|message| message["data"].as_array())
            .expect("fixture snapshot should be an array");
        let showfile: Value =
            serde_json::from_str(test_showfile_json()).expect("demo showfile should be JSON");
        let showfile_len = |key: &str| showfile[key].as_array().map(Vec::len);
        assert_eq!(Some(fixtures.len()), showfile_len("fixtures"));
        let timelines = messages
            .iter()
            .find(|message| message["type"] == "TimelineDefinitions")
            .and_then(|message| message["data"].as_array())
            .expect("timeline snapshot should be an array");
        assert_eq!(Some(timelines.len()), showfile_len("timelines"));
        for timeline in timelines {
            let timeline_uid = timeline["identifiers"]["uid"]
                .as_str()
                .expect("timeline should have a UID");
            let audio_path = timeline["audio_path"]
                .as_str()
                .expect("timeline should have an audio path");
            assert!(
                audio_path.starts_with(&format!("timeline-audio/{timeline_uid}/")),
                "bundled audio should be keyed by timeline UID: {audio_path}"
            );
        }
        assert!(
            messages.iter().any(|message| {
                message.get("type") == Some(&Value::String("CommandResult".to_owned()))
                    && message.pointer("/data/command_id").and_then(Value::as_str)
                        == Some(command_id_text.as_str())
            }),
            "publications did not preserve command correlation: {messages:#?}"
        );
    }

    /// Verify timecode playback emits browser media effects through the shared output bridge.
    #[test]
    fn timecode_playback_emits_browser_audio_directives() {
        let mut engine = sample_engine();
        let envelope = serde_json::from_value(json!({
            "command_id": Uuid::new_v4(),
            "module": "TimecodeCommand",
            "command": { "type": "StartTimecode", "data": 1 }
        }))
        .expect("timecode command should deserialize");

        engine
            .enqueue_command_core(envelope)
            .expect("timecode command should enqueue");
        for _ in 0..4 {
            engine.tick_core(16.0);
        }
        let messages = engine
            .drain_output_core()
            .iter()
            .filter_map(|bytes| decode_publication(bytes))
            .collect::<Vec<_>>();
        let directives = messages
            .iter()
            .filter(|message| message["type"] == "TimelineAudioDirective")
            .map(|message| message["data"]["type"].as_str().unwrap_or_default())
            .collect::<Vec<_>>();

        assert!(directives.contains(&"Load"), "directives: {directives:?}");
        assert!(directives.contains(&"Seek"), "directives: {directives:?}");
        assert!(directives.contains(&"Play"), "directives: {directives:?}");

        for _ in 0..60 {
            engine.tick_core(16.0);
        }
        let repeated_directives = engine
            .drain_output_core()
            .iter()
            .filter(|bytes| {
                bytes.first() == Some(&nightfall_engine::prelude::DISCRIMINATOR_NON_DROPPABLE)
            })
            .filter_map(|bytes| decode_publication(bytes))
            .filter(|message| message["type"] == "TimelineAudioDirective")
            .filter(|message| message["data"]["type"] != "Sync")
            .collect::<Vec<_>>();
        assert!(
            repeated_directives.is_empty(),
            "steady playback must not repeatedly seek browser media: {repeated_directives:#?}"
        );
    }

    /// Verify playing browser media receives engine clock reports once per second of playback.
    #[test]
    fn timecode_playback_reports_engine_clock_to_browser_audio() {
        let mut engine = sample_engine();
        let envelope = serde_json::from_value(json!({
            "command_id": Uuid::new_v4(),
            "module": "TimecodeCommand",
            "command": { "type": "StartTimecode", "data": 1 }
        }))
        .expect("timecode command should deserialize");
        engine
            .enqueue_command_core(envelope)
            .expect("timecode command should enqueue");

        // 2.5 seconds of engine playback, in 50 ms frames.
        for _ in 0..50 {
            engine.tick_core(50.0);
        }
        let sync_offsets = engine
            .drain_output_core()
            .iter()
            .filter_map(|bytes| decode_publication(bytes))
            .filter(|message| {
                message["type"] == "TimelineAudioDirective" && message["data"]["type"] == "Sync"
            })
            .map(|message| {
                serde_json::from_value::<std::time::Duration>(
                    message["data"]["data"]["offset"].clone(),
                )
                .expect("sync offset should be a duration")
            })
            .collect::<Vec<_>>();

        assert_eq!(sync_offsets.len(), 2, "sync offsets: {sync_offsets:?}");
        assert!(
            sync_offsets
                .windows(2)
                .all(|pair| pair[1] - pair[0] >= std::time::Duration::from_secs(1)),
            "sync offsets: {sync_offsets:?}"
        );
    }

    /// Verify suspended-frame deltas cannot advance the runtime by an unbounded amount.
    #[test]
    fn tick_delta_is_clamped() {
        let mut engine = sample_engine();
        assert_eq!(engine.tick_core(5_000.0), MAX_TICK_DELTA_MS);
        assert_eq!(engine.runtime_info.requested_delta_ms, 5_000.0);
        assert_eq!(engine.runtime_info.applied_delta_ms, MAX_TICK_DELTA_MS);
    }

    /// Verify host tick deltas feed the frame-rate diagnostics published as engine metrics.
    #[test]
    fn tick_delta_drives_frame_rate_diagnostics() {
        let mut engine = sample_engine();
        for _ in 0..10 {
            engine.tick_core(25.0);
        }
        let diagnostics = engine
            .app
            .world()
            .resource::<bevy_diagnostic::DiagnosticsStore>();
        let fps = diagnostics
            .get(&FrameTimeDiagnosticsPlugin::FPS)
            .and_then(|diagnostic| diagnostic.smoothed())
            .expect("ticking should record a frame rate");
        assert!((fps - 40.0).abs() < 0.5, "fps: {fps}");
    }

    /// Verify `fps` commands complete and retarget the worker tick rate within its bounds.
    #[test]
    fn fps_command_completes_and_sets_tick_rate() {
        let mut engine = sample_engine();
        assert!((engine.tick_rate_hz_core() - DEFAULT_TICK_RATE_HZ).abs() < 1e-3);

        for (fps, expected_hz) in [(44, 44.0), (0, MAX_TICK_RATE_HZ), (2, MIN_TICK_RATE_HZ)] {
            let command_id = Uuid::new_v4();
            let envelope = serde_json::from_value(json!({
                "command_id": command_id,
                "module": "EngineCommand",
                "command": { "type": "SetFps", "data": fps }
            }))
            .expect("fps command should deserialize");
            engine
                .enqueue_command_core(envelope)
                .expect("fps command should enqueue");
            engine.tick_core(16.0);

            let command_id_text = command_id.simple().to_string();
            let result = engine
                .drain_output_core()
                .iter()
                .filter_map(|bytes| decode_publication(bytes))
                .find(|message| {
                    message["type"] == "CommandResult"
                        && message.pointer("/data/command_id").and_then(Value::as_str)
                            == Some(command_id_text.as_str())
                })
                .unwrap_or_else(|| panic!("fps {fps} should complete"));
            assert_eq!(
                result["data"]["outcome"]["type"], "Succeeded",
                "{result:#?}"
            );
            assert!(
                (engine.tick_rate_hz_core() - expected_hz).abs() < 1e-3,
                "fps {fps} gave {} Hz",
                engine.tick_rate_hz_core()
            );
        }
    }

    /// Verify the demo answers showfile save and load commands, which need disk storage, and
    /// quit, which the hosting page owns, with a failure on the next tick instead of leaving
    /// them pending forever.
    #[test]
    fn unsupported_commands_fail_fast() {
        let mut engine = sample_engine();

        for (module, command, code) in [
            (
                "ShowfileCommand",
                json!({ "type": "SaveShowfile" }),
                "showfile.disk_storage_unavailable",
            ),
            (
                "ShowfileCommand",
                json!({ "type": "LoadNamedShowfile", "data": "tour" }),
                "showfile.disk_storage_unavailable",
            ),
            (
                "EngineCommand",
                json!({ "type": "Quit" }),
                "browser.quit_unavailable",
            ),
        ] {
            let command_id = Uuid::new_v4();
            let envelope = serde_json::from_value(json!({
                "command_id": command_id,
                "module": module,
                "command": command,
            }))
            .expect("command should deserialize");
            engine
                .enqueue_command_core(envelope)
                .expect("command should enqueue");
            engine.tick_core(16.0);

            let command_id_text = command_id.simple().to_string();
            let result = engine
                .drain_output_core()
                .iter()
                .filter_map(|bytes| decode_publication(bytes))
                .find(|message| {
                    message["type"] == "CommandResult"
                        && message.pointer("/data/command_id").and_then(Value::as_str)
                            == Some(command_id_text.as_str())
                })
                .unwrap_or_else(|| panic!("{command} should complete within one tick"));
            assert_eq!(result["data"]["outcome"]["type"], "Failed", "{result:#?}");
            assert_eq!(
                result["data"]["outcome"]["data"]["code"], code,
                "{result:#?}"
            );
        }
    }

    /// Verify a demo started from a stored show folder reports disk storage and saves the show
    /// back through the desktop showfile code, instead of failing the command fast.
    #[test]
    fn stored_show_saves_to_its_folder() {
        let data_dir = tempfile::tempdir().expect("temp data dir");
        let show_dir = data_dir.path().join("nightfall-demo.nightfall-show");
        std::fs::create_dir_all(&show_dir).expect("show folder");
        std::fs::write(show_dir.join("showfile.json.gz"), TEST_SHOWFILE_GZ).expect("seed show");
        let mut engine = BrowserEngine::create_core(
            TEST_SAMPLE_ID.to_owned(),
            DemoShowSource::Stored {
                data_dir: data_dir.path().to_path_buf(),
                show_name: "nightfall-demo",
            },
        )
        .expect("runtime should open the stored demo show");
        engine.drain_output_core();
        // The engine holds the show in memory now, so only the save can bring this back.
        std::fs::remove_file(show_dir.join("showfile.json.gz")).expect("remove seeded show");

        let command_id = Uuid::new_v4();
        let envelope = serde_json::from_value(json!({
            "command_id": command_id,
            "module": "ShowfileCommand",
            "command": { "type": "SaveShowfile" },
        }))
        .expect("command should deserialize");
        engine
            .enqueue_command_core(envelope)
            .expect("command should enqueue");
        let command_id_text = command_id.simple().to_string();
        let mut result = None;
        for _ in 0..4 {
            engine.tick_core(16.0);
            result = engine
                .drain_output_core()
                .iter()
                .filter_map(|bytes| decode_publication(bytes))
                .find(|message| {
                    message["type"] == "CommandResult"
                        && message.pointer("/data/command_id").and_then(Value::as_str)
                            == Some(command_id_text.as_str())
                });
            if result.is_some() {
                break;
            }
        }
        let result = result.expect("save should complete");
        assert_eq!(
            result["data"]["outcome"]["type"], "Succeeded",
            "{result:#?}"
        );
        let entries = std::fs::read_dir(&show_dir)
            .expect("show folder should list")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            entries.iter().any(|name| name == "showfile.json.gz"),
            "{entries:?}"
        );
    }

    /// Reject malformed showfile bytes before the embedded runtime becomes ready.
    #[test]
    fn malformed_showfile_fails_construction() {
        let error = match BrowserEngine::create_core(
            TEST_SAMPLE_ID.to_owned(),
            DemoShowSource::Json("not-json"),
        ) {
            Ok(_) => panic!("invalid showfile JSON should fail"),
            Err(error) => error,
        };
        assert!(error.contains("failed to parse showfile"), "{error}");
    }
}
