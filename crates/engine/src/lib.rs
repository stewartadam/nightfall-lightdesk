// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Core of the Bevy app that every domain plugs into.
//!
//! [`EnginePlugin`] sets up the app states, the schedules and their ordering (including the
//! `Render` schedule), and the protocol for commands and updates: tracked commands with an
//! exact-once lifecycle, untracked high-frequency updates, and their dispatch to the domain that
//! registered each payload. It also owns the transport-neutral client bridge that the websocket
//! server and the browser demo both feed, full-state resyncs, the frame waker, object identity
//! lookups and reverse reference indexes, show variables, and runtime capabilities.

use bevy_app::prelude::*;
use bevy_ecs::prelude::*;
use bevy_ecs::system::SystemParam;
use bevy_state::app::StatesPlugin;
use bevy_state::prelude::*;
use nightfall_cmd_parse::prelude::*;

use crate::prelude::*;

pub mod assertions;
pub mod ast_conv;
mod client;
pub mod client_bridge;
pub mod client_feed;
pub mod client_ingress;
pub mod command_apply;
pub mod command_decoding;
pub mod command_forwarding;
pub mod command_lifecycle;
pub mod data_provider;
pub mod eval;
pub mod eval_action;
pub mod frame_waker;
pub mod live_state;
pub mod logging;
mod metrics;
pub mod object_changes;
pub mod object_crud;
pub mod object_registry;
#[cfg(not(target_arch = "wasm32"))]
pub mod process_shutdown;
pub mod protocol;
pub mod reference_index;
pub mod render_pass;
pub mod resync;
pub mod runtime_capabilities;
pub mod session_history;
pub mod settings;
pub mod ui_notification;
pub mod variables;

/// Backend lifecycle state for process initialization and showfile readiness.
#[derive(
    States, Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[typeshare::typeshare]
pub enum AppState {
    /// Process startup while plugins register and process-lifetime devices are probed.
    #[default]
    Initializing,
    /// Initial setup is done and no showfile is loaded.
    Initialized,
    /// A showfile world is being built and swapped into place.
    ShowLoading,
    /// Showfile data is loaded and the backend may process showfile commands.
    Ready,
}

/// Tracks startup frames to let initial plugin setup settle before initialization completes.
#[derive(Resource)]
pub struct StartupFrameCounter {
    frames_to_wait: u32,
    current_frame: u32,
}

impl Default for StartupFrameCounter {
    fn default() -> Self {
        Self {
            // Wait 2 frames:
            // Frame 1: Process spawned entities, populate indices
            // Frame 2: All systems run with complete data
            frames_to_wait: 2,
            current_frame: 0,
        }
    }
}

pub mod prelude {
    pub use nightfall_engine_derive::EnginePayload;

    pub use crate::EnginePlugin;
    pub use crate::assertions::{AssertionSet, BoundAssertionSet, FixtureAttributeTransition};
    pub use crate::client::{Undo, register_client_command, submit_client_command};
    pub use crate::client_bridge::{
        Audience, ClientBridgeHost, ClientBridgePlugin, ClientDisconnectReport, ClientDisconnected,
        ClientEventSink, ClientPresenceSender, CommandJsonEnvelope, CommandSender,
        DISCRIMINATOR_DELTA, DISCRIMINATOR_DROPPABLE, DISCRIMINATOR_NON_DROPPABLE,
        EncodedClientMessage, LastClientDisconnected, OutboundFrame, PendingAudience,
        PendingReplies, SharedClientBridge, UpdateDeserializerRegistry, UpdateJsonEnvelope,
        encode_client_cbor,
    };
    pub use crate::client_feed::{
        ClientFeed, ClientFeedAppExt, ClientFeedBuilder, ResourceFeed, ResourceFeedParam, every,
        publish_client_feed, resync_client_feed,
    };
    pub use crate::client_ingress::{
        ClientIngressGate, READ_ONLY_COMMAND_ERROR, UpdateJsonEnvelopeReceiver,
        allow_command_while_read_only, allow_update_while_read_only,
    };
    pub use crate::command_apply::{
        ApplyCommands, CommandApplication, CommandRerun, add_apply_commands, run_apply_commands,
    };
    pub use crate::command_decoding::{
        CommandDecoderRegistry, QueuedCommand, SubmitCommand, decode_client_command,
    };
    pub use crate::command_forwarding::{
        CommandForwarding, CommandForwardingAppExt, FORWARDED_COMMAND_SOURCE, ForwardedEntry,
        RecordedEntry, apply_forwarded_entry, is_forwarded_origin, latest_forwarded_sequence,
    };
    pub use crate::command_lifecycle::{
        ActiveCommand, CommandLifecycleError, CommandNoticeReply, CommandRegistrationError,
        CommandReply, CommandResponder, CommandTracker, FinishedCommand, finish_command_in_world,
    };
    pub use crate::data_provider::{DataChanges, DataProvider, DataRevision, DataStoreError};
    pub use crate::eval::INTERNAL_ACTION_ORIGIN;
    pub use crate::eval_action::EvalOperation;
    pub use crate::frame_waker::FrameWaker;
    pub use crate::live_state::{
        LiveStateAppExt, LiveStateRegistry, LiveStateRestore, LiveStateSnapshot,
        capture_live_state, restore_live_state,
    };
    pub use crate::logging::{LogCommand, LogConfig, LogFilterError, LoggingPlugin, TracingTarget};
    pub use crate::object_changes::{ObjectChangePublication, ObjectChanged, ObjectChangesAppExt};
    pub use crate::object_crud::{ObjectCrud, apply_object_crud_command};
    pub use crate::parse_command_string;
    #[cfg(not(target_arch = "wasm32"))]
    pub use crate::process_shutdown::{
        DebugPanicTarget, FinalSave, cancel_graceful_exit, debug_panic_target_names,
        init_process_shutdown, is_graceful_exit_requested, is_process_shutdown_requested,
        maybe_trigger_debug_worker_panic, parse_debug_panic_target, process_shutdown_grace_period,
        process_shutdown_reason, request_debug_worker_panic, request_graceful_exit,
        request_process_shutdown, subscribe_process_shutdown,
    };
    pub use crate::protocol::client::EngineClientMessage;
    pub use crate::protocol::dispatch::{CommandIngressRouter, EngineOperationRouter};
    pub use crate::protocol::dispatch_ast::{AstConvert, DispatchError};
    pub use crate::protocol::engine_command::{
        ClientId, CommandEnvelope, CommandId, CommandOrigin, EngineIngressMeta, EngineOperation,
        EngineOperationEnvelope, EnginePayload, EventEnvelope, IngressCommand,
        NotificationEnvelope, OperationId, OperationResult, ReplyTarget, RequestEnvelope, UndoId,
    };
    pub use crate::protocol::erased::{
        DelayedCommandQueue, DynEngineOperation, DynEngineOperationEnvelope, DynEnginePayload,
        PayloadEnvelope, PendingCommandBuffer, PendingEngineOperationBuffer,
    };
    pub use crate::protocol::results::{
        CommandError, CommandNotice, CommandOutcome, CommandOutput, CommandResult, NoticeLevel,
    };
    pub use crate::reference_index::{
        BlueprintReferenceIndex, GroupReferenceIndex, ReferenceIndex,
    };
    pub use crate::register_command_decoder;
    pub use crate::register_ingress_command;
    pub use crate::render_pass::{Render, RenderPass, add_render_schedule, render_output_instant};
    pub use crate::resync::{ResyncReplies, ResyncRequested, resync_audience};
    pub use crate::runtime_capabilities::{
        FxModuleCapability, LibraryCapability, RuntimeCapabilities, RuntimeMode,
        TimelineAudioCapability, disk_storage_available,
    };
    pub use crate::session_history::{
        SessionHistoryCommand, SessionHistoryEntry, SessionHistoryKind, SessionHistoryOutcome,
        SessionHistoryPage, record_session_command, record_session_event,
    };
    pub use crate::settings::{
        SettingsAppExt, SettingsCommandHandling, SettingsPlugin, SettingsRegistry, SettingsSection,
        SettingsSync, SettingsUpdate, SettingsValue, SettingsValues, load_saved_settings,
        panel_layouts::{
            PanelLayoutArrangement, PanelLayoutCommand, PanelLayoutRename, PanelLayoutVisibility,
            PanelLayouts, StoredPanelLayout, StoredPanelLayoutPanel,
        },
        register_settings_section, sync_settings_values,
        ui_preferences::{
            SequenceReorderRenumberPolicy, TimeDisplayPreference, TimelinePlacementPreference,
            UiPreferences, UiPreferencesCommand,
        },
    };
    pub use crate::ui_notification::{
        ToastAction, ToastLevel, UiNotification, UiNotificationState,
    };
    pub use crate::variables::GlobalVariables;
    pub use crate::{
        AppState, ClientFeedback, ClientOutput, ClockUpdate, CommandFeedbackEgress, Compositing,
        DeskEventSet, DmxOutput, EventHandling, InputHandling, LayerGeneration, OutputProcessing,
        PendingCommandExpansion, PendingCommandProcessing, ResyncHandling, StartupFrameCounter,
    };
    pub use crate::{EngineCommand, QuitDecision, register_engine_operation};
    pub use crate::{register_client_update_deserializer, register_update_deserializer};
}

/// Plugin for fixtures
pub struct EnginePlugin;
impl Plugin for EnginePlugin {
    fn build(&self, app: &mut App) {
        tracing::debug!("Registering EnginePlugin");
        // Add StatesPlugin to enable state transitions
        app.add_plugins(StatesPlugin);

        // Initialize app state
        app.init_state::<AppState>();
        app.init_resource::<StartupFrameCounter>();
        app.init_resource::<RuntimeCapabilities>();
        render_pass::add_render_schedule(app);
        command_apply::add_apply_commands(app);
        app.configure_sets(Update, ResyncHandling.after(CommandApplication));
        app.configure_sets(
            Render,
            (
                ClockUpdate,
                LayerGeneration.after(ClockUpdate),
                Compositing.after(LayerGeneration),
                OutputProcessing.after(Compositing),
                ClientOutput.after(OutputProcessing),
                DmxOutput.after(OutputProcessing),
            ),
        );
        app.init_resource::<ClientIngressGate>();
        app.configure_sets(PostUpdate, ClientFeedback.before(CommandFeedbackEgress));
        app.init_resource::<CommandDecoderRegistry>();
        app.init_resource::<UpdateDeserializerRegistry>();
        app.init_resource::<CommandTracker>();
        app.init_resource::<CommandIngressRouter>();
        app.init_resource::<EngineOperationRouter>();
        app.add_message::<CommandResult>();
        app.add_message::<command_lifecycle::CommandReply>();
        app.add_message::<command_lifecycle::FinishedCommand>();
        app.add_message::<CommandNoticeReply>();
        session_history::register(app);
        // Add startup transition system
        app.add_systems(
            Update,
            check_startup_complete
                .run_if(in_state(AppState::Initializing))
                .in_set(InputHandling),
        );

        // Resync completes before clock and layer work so a heavy first frame after a
        // world swap does not hold the client's readiness boundary.
        app.add_systems(
            Update,
            (
                resync_client_feed::<AppStateFeed>.before(ResyncHandling),
                send_runtime_capabilities_on_resync.before(ResyncHandling),
                send_attribute_metadata_on_resync.before(ResyncHandling),
                send_resync_complete.after(ResyncHandling),
            ),
        );
        app.add_systems(
            PostUpdate,
            publish_client_feed::<AppStateFeed>
                .run_if(state_changed::<AppState>)
                .in_set(ClientFeedback),
        );
        app.add_client_feed::<metrics::MetricsFeed>()
            .on_interval(metrics::SEND_INTERVAL);
        app.init_resource::<GlobalVariables>();
        app.register_live_state(
            variables::VARIABLES_LIVE_STATE,
            variables::capture_live_variables,
            variables::follow_live_variables,
        );

        register_ingress_command::<EngineCommand>(app);
        register_command_decoder::<EngineCommand>(app, eval::submit_engine_command);
        allow_command_while_read_only(app, EngineCommand::COMMAND_MODULE, "ResyncState");
        protocol::dispatch_ast::register_converter::<ast_conv::EngineAstConverter>();
        app.add_message::<ResyncRequested>();
        app.add_systems(Update, resync::begin_resync.in_set(InputHandling));

        app.add_plugins(settings::SettingsPlugin);
        settings::register_engine_sections(app);

        app.add_message::<UiNotification>();
        app.init_resource::<UiNotificationState>();
        app.add_systems(
            PostUpdate,
            ui_notification::forward_ui_notifications.in_set(ClientFeedback),
        );
        // The retained showfile identity follows the state it describes.
        app.add_systems(
            Update,
            ui_notification::send_pending_ui_notifications_on_resync
                .after(ResyncHandling)
                .before(send_resync_complete),
        );

        register_engine_operation::<EvalOperation>(app);
        app.init_resource::<PendingCommandBuffer>();
        app.init_resource::<DelayedCommandQueue>();
        // Delayed commands coming due are input for this update, so they queue once per update
        // and never between two reruns of the command schedule.
        app.add_systems(
            Update,
            eval::process_scheduled_commands
                .after(InputHandling)
                .before(CommandApplication),
        );
        app.add_systems(
            ApplyCommands,
            eval::expand_pending_eval_commands
                .in_set(DeskEventSet::EvalExpansion)
                .in_set(PendingCommandExpansion),
        );
        app.add_systems(ApplyCommands, eval::handle_eval.in_set(EventHandling));
    }
}

/// System set for ingesting external commands and input messages.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct InputHandling;

/// [`ApplyCommands`] system set for systems that rewrite queued commands before undo capture and
/// dispatch.
///
/// Expanders replace wrapper commands in the pending buffer with the concrete commands they
/// stand for, such as command-line eval text or context-dependent transport commands, so the
/// concrete commands are captured and dispatched in the same frame.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct PendingCommandExpansion;

/// [`ApplyCommands`] system set that drains queued ingress commands and engine operations for undo
/// capture.
///
/// Runs before [`EventHandling`]. Producers in [`Update`] that queue commands outside input
/// handling order themselves before [`CommandApplication`] to dispatch in the same update.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct PendingCommandProcessing;

/// [`ApplyCommands`] system set for turning ingested events into engine operations.
///
/// Command handlers register here, in the [`ApplyCommands`] schedule. Ordering an [`Update`]
/// system against this set has no effect; order it against [`CommandApplication`] instead.
///
/// A handler can run several times in one update and must be safe to rerun: it acts on each
/// message it reads once and does nothing on a run with no new input. See [`ApplyCommands`].
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct EventHandling;

/// [`Render`] system set for advancing clocks before producing frame layers.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ClockUpdate;

/// [`Render`] system set for producing layer outputs before compositing.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct LayerGeneration;

/// [`Render`] system set for combining generated layers into fixture output values.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Compositing;

/// [`Render`] system set for processing composited values before they are sent: masters,
/// park and virtual relations.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct OutputProcessing;

/// [`Render`] system set for publishing render-derived engine state to attached clients.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ClientOutput;

/// [`PostUpdate`] system set for forwarding input-derived client messages, such as command echoes,
/// notifications and state changes made by commands, in every update so they do not wait for the
/// next render. Runs after [`Render`], so it also sees changes made by a render pass.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ClientFeedback;

/// `PostUpdate` system set that publishes command feedback produced during the frame.
///
/// Frame pacing sleeps after this set, so terminal results reach clients before the
/// frame limiter waits for the next frame instead of one frame later.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct CommandFeedbackEgress;

/// [`Update`] system set for plugin state resend handlers during a resync. Runs after
/// [`CommandApplication`].
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResyncHandling;

/// [`Render`] system set for sending finalized DMX frames to output transports.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct DmxOutput;

/// Desk event handlers that domain plugins order their own handlers against.
///
/// Domains name these sets instead of desk system functions, so ordering against desk work does
/// not require depending on the desk crate.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum DeskEventSet {
    /// Forwards clip ingress actions and playback requests into clip actions.
    ClipForwarding,
    /// Routes clip playback actions to the domain that owns each clip source.
    ClipRouting,
    /// Applies instance playback commands.
    InstancePlayback,
    /// Replaces queued command-line eval commands with the concrete commands they evaluate to.
    EvalExpansion,
}

/// Registers one user-facing command for semantic envelope dispatch.
pub fn register_ingress_command<T: IngressCommand + Clone>(app: &mut App) {
    app.add_message::<CommandEnvelope<T>>();
    app.world_mut()
        .resource_mut::<CommandIngressRouter>()
        .register_ingress::<T>();
}

/// Registers a domain-owned engine action for erased queue and typed message dispatch.
pub fn register_engine_operation<T: EngineOperation + Clone>(app: &mut App) {
    app.add_message::<EngineOperationEnvelope<T>>();
    app.world_mut()
        .resource_mut::<EngineOperationRouter>()
        .register::<T>();
}

/// Registers client command `T` under its module, `T::COMMAND_MODULE`.
///
/// The command is decoded on the thread that submits it. `submit` then hands it to its domain on
/// the engine thread.
pub fn register_command_decoder<T>(app: &mut App, submit: fn(&mut World, CommandId, UndoId, T))
where
    T: EnginePayload + EngineIngressMeta + serde::de::DeserializeOwned,
{
    app.world_mut()
        .resource_mut::<CommandDecoderRegistry>()
        .register::<T>(submit);
}

/// Registers an untracked, domain-owned update deserializer.
pub fn register_update_deserializer(
    app: &mut App,
    module: &'static str,
    deserializer: fn(&mut World, serde_json::Value) -> Result<(), String>,
) {
    app.world_mut()
        .resource_mut::<UpdateDeserializerRegistry>()
        .register(module, move |world, update, _sender| {
            deserializer(world, update)
        });
}

/// Registers an untracked update deserializer that also receives the clients that sent the
/// update, for domains that keep per-session state such as subscriptions.
pub fn register_client_update_deserializer(
    app: &mut App,
    module: &'static str,
    deserializer: fn(&mut World, serde_json::Value, Audience) -> Result<(), String>,
) {
    app.world_mut()
        .resource_mut::<UpdateDeserializerRegistry>()
        .register(module, deserializer);
}

/// An operator's answer to a failed final draft save.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[typeshare::typeshare]
pub enum QuitDecision {
    /// Save the current edits again before exiting.
    Retry,
    /// Keep the show open and resume permitted output.
    Cancel,
    /// Quit without writing again, leaving the last good draft intact.
    Discard,
}

/// User-facing commands owned by engine infrastructure.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", content = "data")]
#[typeshare::typeshare]
#[serde(deny_unknown_fields)]
pub enum EngineCommand {
    /// Quit the application
    Quit,
    /// Answer only the failed write shown in the client's prompt.
    ResolveQuit {
        /// Identifies a single failed write, including retries.
        attempt: String,
        /// Action the operator chose.
        decision: QuitDecision,
    },
    /// Request that all plugins resend their full state
    ResyncState,
    /// Set the FPS upper-bound
    SetFps(u32),
    /// Parse one command-language statement and run the commands it produces.
    Eval(String),
    /// Wait for a duration before the command that requested it completes.
    Sleep(std::time::Duration),
}

impl EnginePayload for EngineCommand {}

impl IngressCommand for EngineCommand {}

impl EngineIngressMeta for EngineCommand {
    const COMMAND_MODULE: &'static str = "EngineCommand";
}

/// This parses top-level command expressions using AST-based dispatch.
/// The AST is converted to engine commands via registered domain-specific converters.
pub fn parse_command_string(cmd_str: &str) -> Result<Vec<DynEnginePayload>, ParseError> {
    // Parse AST and dispatch via registered converters in plugin crates
    let ast = nightfall_cmd_parse::generate_ast(cmd_str)
        .map_err(|e| ParseError::Failure(format!("Parsing command to AST failed: {}", e)))?;

    tracing::trace!(?ast, "Generated AST");

    let events = crate::protocol::dispatch_ast::dispatch_ast(&ast);
    tracing::trace!(?events, "Generated events");

    events.map_err(|e| ParseError::Failure(format!("Command dispatch failed: {}", e)))
}

/// System that checks if initial setup is complete and transitions to Initialized state.
fn check_startup_complete(
    mut counter: ResMut<StartupFrameCounter>,
    mut next_state: ResMut<NextState<AppState>>,
) {
    counter.current_frame += 1;

    if counter.current_frame >= counter.frames_to_wait {
        tracing::info!("Startup complete, transitioning to Initialized state");
        next_state.set(AppState::Initialized);
    } else {
        tracing::debug!(
            "Initializing: frame {}/{}",
            counter.current_frame,
            counter.frames_to_wait
        );
    }
}

/// The backend lifecycle state feed, sent on every transition and before plugin state on resync.
#[derive(SystemParam)]
struct AppStateFeed<'w> {
    app_state: Res<'w, State<AppState>>,
}

impl ClientFeed for AppStateFeed<'static> {
    /// Publishes the lifecycle state in order, so a client sees every transition.
    fn publish(feed: &AppStateFeed<'_>, sink: &ClientEventSink) {
        sink.publish(
            DISCRIMINATOR_NON_DROPPABLE,
            &EngineClientMessage::AppState(feed.app_state.get()),
        );
    }
}

/// System that sends static attribute metadata to resyncing clients before plugin resync handlers.
fn send_attribute_metadata_on_resync(mut resync: ResyncReplies) {
    let Some(sink) = resync.sink() else {
        return;
    };

    let attribute_metadata = nightfall_dmx::prelude::standard_attribute_metadata();
    sink.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &EngineClientMessage::AttributeMetadata(&attribute_metadata),
    );
}

/// System that sends the host-authored runtime capability snapshot to resyncing clients.
fn send_runtime_capabilities_on_resync(
    mut resync: ResyncReplies,
    capabilities: Res<RuntimeCapabilities>,
) {
    let Some(sink) = resync.sink() else {
        return;
    };

    sink.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &EngineClientMessage::RuntimeCapabilities(&capabilities),
    );
}

/// System that sends ResyncComplete to the resyncing clients after all plugin resync handlers
/// have run, then completes the resync commands.
fn send_resync_complete(
    mut events: MessageReader<ResyncRequested>,
    broadcaster: Res<ClientEventSink>,
    mut responder: CommandResponder,
) {
    let requests = events.read().cloned().collect::<Vec<_>>();
    let Some(audience) = resync_audience(&requests) else {
        return;
    };

    broadcaster.narrowed_to(audience.into_audiences()).publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &EngineClientMessage::ResyncComplete,
    );
    for request in requests {
        let Some(command_id) = request.command_id else {
            continue;
        };
        if let Err(error) = responder.succeed(command_id) {
            tracing::error!(%command_id, %error, "resync_command_completion_failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use async_channel::unbounded;
    use bevy_state::app::StatesPlugin;
    use bevy_state::prelude::State;

    use super::*;

    /// Verifies initial setup settles into Initialized rather than Ready.
    #[test]
    fn startup_frame_gate_transitions_to_initialized() {
        let mut app = App::new();
        app.add_plugins(StatesPlugin);
        app.init_state::<AppState>();
        app.init_resource::<StartupFrameCounter>();
        app.add_systems(
            Update,
            check_startup_complete.run_if(in_state(AppState::Initializing)),
        );

        assert_eq!(
            *app.world().resource::<State<AppState>>().get(),
            AppState::Initializing
        );

        app.update();
        app.update();
        app.update();

        assert_eq!(
            *app.world().resource::<State<AppState>>().get(),
            AppState::Initialized
        );
    }

    /// Verifies that resync fans out as an event and completes only at the finalizer, with its
    /// completion notification sent only to the client that asked.
    #[test]
    fn resync_command_completes_after_resync_event_is_processed() {
        let mut app = App::new();
        app.init_resource::<CommandTracker>();
        app.add_message::<CommandEnvelope<EngineCommand>>();
        app.add_message::<ResyncRequested>();
        app.add_message::<CommandResult>();
        app.add_message::<CommandReply>();
        app.add_message::<FinishedCommand>();
        app.add_message::<CommandNoticeReply>();
        let (sender, receiver) = unbounded();
        app.insert_resource(ClientEventSink::new(sender));
        app.add_systems(Update, (resync::begin_resync, send_resync_complete).chain());
        let command = CommandEnvelope::new(
            EngineCommand::ResyncState,
            CommandOrigin::WebUi,
            ReplyTarget::Client(ClientId(3)),
        );
        let command_id = command.command_id;
        app.world_mut()
            .resource_mut::<CommandTracker>()
            .register(&command)
            .unwrap();
        app.world_mut().write_message(command);

        app.update();

        assert!(
            !app.world()
                .resource::<CommandTracker>()
                .is_active(command_id)
        );
        let result = app
            .world_mut()
            .resource_mut::<Messages<CommandResult>>()
            .drain()
            .next()
            .expect("resync should publish one terminal result");
        assert_eq!(result.command_id, command_id);
        assert_eq!(result.outcome, CommandOutcome::succeeded());
        let notification = receiver
            .try_recv()
            .expect("resync should publish its completion notification");
        assert_eq!(notification.audience, Audience::Client(ClientId(3)));
        let decoded: serde_json::Value =
            minicbor_serde::from_slice(&notification.bytes[1..]).unwrap();
        assert_eq!(decoded["type"], "ResyncComplete");
    }

    /// Receiving end of the client sink, readable from systems under test.
    #[derive(Resource)]
    struct PublishedPayloads(async_channel::Receiver<OutboundFrame>);

    /// Whether ResyncComplete had already been published when clock work started.
    #[derive(Resource, Default)]
    struct ResyncCompleteBeforeClock(Option<bool>);

    /// Records whether ResyncComplete was published before this frame's clock update ran.
    fn record_resync_complete_before_clock(
        payloads: Res<PublishedPayloads>,
        mut seen: ResMut<ResyncCompleteBeforeClock>,
    ) {
        let published = std::iter::from_fn(|| payloads.0.try_recv().ok()).any(|payload| {
            minicbor_serde::from_slice::<serde_json::Value>(&payload.bytes[1..])
                .is_ok_and(|decoded| decoded["type"] == "ResyncComplete")
        });
        seen.0.get_or_insert(published);
    }

    /// Verifies ResyncComplete goes out before clock and layer work, so a heavy first frame
    /// after a world swap does not hold the client's readiness boundary.
    #[test]
    fn resync_complete_publishes_before_clock_update() {
        let mut app = App::new();
        let (sender, receiver) = unbounded();
        app.insert_resource(ClientEventSink::new(sender));
        app.insert_resource(PublishedPayloads(receiver));
        app.init_resource::<ResyncCompleteBeforeClock>();
        app.add_plugins(EnginePlugin);
        app.add_systems(
            Render,
            record_resync_complete_before_clock.in_set(ClockUpdate),
        );
        app.world_mut().write_message(ResyncRequested {
            command_id: None,
            audience: Audience::All,
        });

        app.update();

        assert_eq!(
            app.world().resource::<ResyncCompleteBeforeClock>().0,
            Some(true)
        );
    }
}
