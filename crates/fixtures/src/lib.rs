// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Patched fixtures, their parameters, and the DMX frames they produce.
//!
//! [`FixturePlugin`] spawns a parameter entity for each attribute of each patched fixture and
//! keeps the indexes between them. It owns universes, patch bindings and DMX routes with their
//! validation, the built-in fixture profiles, DMX input applied to parameters, and the
//! composition of the output frames that the output transports send. It also publishes
//! parameter state and universe streams to clients.

#![warn(missing_docs)]

pub mod ast_conv;
pub mod compositor;
pub mod data_provider_ext;
pub mod events;
pub mod fixture;
pub mod fixture_events;
pub mod fixtures_by_type;
pub mod geometry;
pub mod input_apply;
mod input_universe_settings;
pub mod layer_stack;
pub mod library;
pub mod lookahead_assertions;
pub mod output_frames;
pub mod parameter;
pub mod parameter_index;
pub mod parameter_state;
pub mod parameter_stream_settings;
pub mod physical;
pub mod placement;
pub mod relations;
pub mod route_overlap;
pub mod route_resolution;
pub mod route_validation;
pub mod routes;
mod selection_source;
pub mod stale_inputs;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod trace;
pub mod transport_holds;
pub mod undo;
pub mod universe;
pub mod universe_stream;
pub mod websocket;
pub mod wire_layout;

use bevy_app::prelude::*;
use bevy_diagnostic::{Diagnostic, RegisterDiagnostic};
use bevy_ecs::prelude::*;
use nightfall::command_types::{DmxChannelExpr, DmxChannelRef};
use nightfall::prelude::{ColorPathId, FixtureRef};
use nightfall_dmx::ChannelDmxValue;
use nightfall_dmx::prelude::{Attribute, ParameterValue};
use nightfall_engine::prelude::*;
use nightfall_io::OutputTransport;
use nightfall_undo::prelude::*;
use serde::{Deserialize, Serialize};

use crate::placement::{PlacementPosition, PlacementRotation};
use crate::routes::DmxRange;

/// Runtime actions owned by fixture-level DMX processing.
#[derive(Debug, Clone, PartialEq)]
pub enum DmxOperation {
    /// Release manual writes on DMX channels, returning each slot to whatever else feeds it.
    ReleaseChannels {
        /// Channels to release.
        channels: DmxChannelExpr,
    },
    /// Put DMX channels back into a previously captured manual state (used by undo).
    RestoreChannels {
        /// Per-channel manual state to restore.
        channels: Vec<ManualDmxChannelState>,
    },
    /// Release values held on an output transport's wire universes, so the slots carry
    /// whatever is patched to them again.
    ReleaseTransportChannels {
        /// Output transport target ID, as used by patch commands.
        target: String,
        /// Wire channels to release.
        channels: DmxChannelExpr,
    },
    /// Put wire channels back into a previously captured hold state (used by undo).
    RestoreTransportChannels {
        /// Per-channel hold state to restore.
        channels: Vec<HeldTransportDmxChannelState>,
    },
}

/// Manual write state of one console DMX channel, captured for undo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManualDmxChannelState {
    /// Console channel the state belongs to.
    pub channel: DmxChannelRef,
    /// Manually written value, or `None` when no manual write owned the channel.
    pub manual_value: Option<ChannelDmxValue>,
}

/// Hold state of one wire channel of an output transport, captured for undo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldTransportDmxChannelState {
    /// Output transport target ID, as used by patch commands.
    pub target: String,
    /// Wire channel the state belongs to.
    pub channel: DmxChannelRef,
    /// Held value, or `None` when no hold owned the channel.
    pub held_value: Option<ChannelDmxValue>,
}

impl EnginePayload for DmxOperation {}
impl EngineOperation for DmxOperation {}

/// Prelude for ergonomic imports
pub mod prelude {
    pub use nightfall::data::RigSource;
    pub use nightfall_dmx::prelude::ParameterValuePolarity;

    pub use crate::compositor::{
        FixtureCompositorPlugin, MANUAL_ASSERTION_LAYER_PRIORITY, ManualAssertionLayer,
        TRANSPORT_INPUT_LAYER_PRIORITY, TransportInputAssertionOwners, TransportInputLayer,
        clear_stale_parameter_assertions, clear_unbound_parameter_assertions,
    };
    pub use crate::data_provider_ext::{FixtureDataProviderExt, ResolvedElementParameter};
    pub use crate::fixture::{Fixture, FixtureElement};
    pub use crate::fixtures_by_type::FixturesByType;
    pub use crate::geometry::{
        AxisType, FixtureGeometry, FixtureTypeKey, GeometryModel, GeometryNode, GeometryProvider,
        GeometryProviderResource, GeometryType, MeshFormat, MeshResource, PrimitiveType,
        ShowFixtureGeometries, Transform,
    };
    pub use crate::input_apply::{ParameterAssertion, ParameterAssertionSource};
    pub use crate::output_frames::{
        ChannelWindow, OutputDmxFrame, OutputDmxFrames, OutputFrameFeed, OutputFrameKey,
        OutputRouting, output_transport_label,
    };
    pub use crate::parameter::{Parameter, ParameterValues};
    pub use crate::parameter_index::{ParameterIndex, ParameterLocation};
    pub use crate::parameter_state::ParameterStateProjection;
    pub use crate::parameter_stream_settings::{
        ParameterStreamSettings, ParameterStreamSettingsCommand,
    };
    pub use crate::physical::{BeamOptics, BeamType, DEFAULT_LUMENS, FixturePhysical};
    pub use crate::placement::FixturePlacement;
    pub use crate::route_validation::{
        RouteValidationCommand, RouteValidationIssue, RouteValidationMode, RouteValidationSettings,
    };
    pub use crate::routes::{
        ConsoleDmxAddress, ConsoleDmxAddresses, ConsoleParameterAddress, DisabledRoute,
        DisabledRoutes, DmxRange, InputRoute, InputRoutes, InputSource, InputTarget,
        OutputDestination, OutputRoute, OutputRoutes, OutputSource, OutputTarget,
        ResolvedConsoleDestination, ResolvedConsoleTarget, ResolvedInputDestination,
        ResolvedInputRoute, ResolvedInputRoutes, ResolvedInputSource, ResolvedInputTarget,
        ResolvedOutputDestinations, ResolvedTransportTarget, retain_route_fixtures,
    };
    pub use crate::universe::{
        ConsoleChannelOrigin, ConsoleDmxUniverses, DEFAULT_INPUT_UNIVERSE_STALE_TIMEOUT_MS,
        InputDmxUniverses, InputUniverseStaleTimeout,
    };
    pub use crate::wire_layout::{PlacedParameter, WireLayout};
    pub use crate::{
        DmxOperation, FixtureCommand, FixturePlacementPositionUpdate,
        FixturePlacementRotationUpdate, FixturePlugin, HeldTransportDmxChannelState,
        ManualDmxChannelState, ParkedOutput, ParkedVirtualParameters, RouteEndpoint,
        VirtualRelations,
    };
}

/// `Render` system set, inside [`OutputProcessing`], in which virtual relation masters, virtual
/// dimmers included, scale the composited values of the parameters that follow them.
///
/// Systems that must see the values before that scaling, such as inhibit masters, order
/// themselves before this set.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct VirtualRelations;

/// `Render` system set, inside [`OutputProcessing`] and just before [`VirtualRelations`], in which
/// parked virtual parameters (those with no DMX slot) replace the composited ones.
///
/// Virtual dimmers and virtual relation masters then apply the parked level to the parameters
/// they control. Inhibit masters order themselves before this set, so they never scale a parked
/// value.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ParkedVirtualParameters;

/// `Render` system set, last in [`OutputProcessing`], in which parked parameters replace whatever
/// compositing, masters, virtual dimmers and relations produced, so a parked value is exactly the
/// value that goes out.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ParkedOutput;

/// Plugin for fixtures
pub struct FixturePlugin;
impl Plugin for FixturePlugin {
    fn build(&self, app: &mut App) {
        tracing::debug!("Registering FixturePlugin");
        assert!(
            app.is_plugin_added::<nightfall_io::IoPlugin>(),
            "FixturePlugin requires IoPlugin (provides the IO settings and output targets)"
        );
        app.add_plugins(input_apply::TransportInputPlugin);
        register_client_command::<FixtureCommand>(app, Undo::Captured);
        register_engine_operation::<DmxOperation>(app);
        nightfall_engine::protocol::dispatch_ast::register_converter::<ast_conv::FixtureAstConverter>(
        );
        register_client_update_deserializer(
            app,
            parameter_state::PARAMETER_KEYFRAME_REQUEST_MODULE,
            websocket::deserialize_parameter_keyframe_request,
        );
        register_client_update_deserializer(
            app,
            universe_stream::DMX_UNIVERSE_WATCH_MODULE,
            universe_stream::deserialize_dmx_universe_watch,
        );
        allow_update_while_read_only(app, parameter_state::PARAMETER_KEYFRAME_REQUEST_MODULE);
        allow_update_while_read_only(app, universe_stream::DMX_UNIVERSE_WATCH_MODULE);

        app.init_resource::<data_provider_ext::FixtureDataProviderExt>();
        app.publish_object_changes_from::<prelude::FixtureDataProviderExt, prelude::Fixture>(
            |fixtures| &fixtures.inner,
        );
        app.init_resource::<geometry::ShowFixtureGeometries>();
        app.init_resource::<routes::InputRoutes>();
        app.init_resource::<routes::OutputRoutes>();
        app.init_resource::<routes::DisabledRoutes>();
        app.init_resource::<routes::ResolvedInputRoutes>();
        app.init_resource::<routes::ConsoleDmxAddresses>();
        app.init_resource::<route_validation::RouteValidationSettings>();
        app.init_resource::<parameter_state::ParameterStateProjection>();
        app.register_settings_section(parameter_stream_settings::ParameterStreamSettings::SECTION);
        app.add_settings_command(parameter_stream_settings::apply);
        app.add_systems(
            ApplyCommands,
            parameter_stream_settings::sync_parameter_stream
                .in_set(EventHandling)
                .after(SettingsCommandHandling),
        );
        app.init_resource::<websocket::ParameterStateRequests>();
        app.init_resource::<universe::ConsoleDmxUniverses>();
        app.init_resource::<universe::InputDmxUniverses>();
        app.init_resource::<universe::InputUniverseStaleTimeout>();
        app.init_resource::<universe_stream::DmxUniverseStream>();
        app.init_resource::<output_frames::OutputRouting>();
        app.init_resource::<output_frames::OutputDmxFrames>();
        app.add_message::<websocket::SuppressFixtureChangedSnapshot>();
        websocket::register_fixture_websocket_diagnostics(app);
        layer_stack::register_diagnostics(app);
        // A count reports its latest value rather than an average that lags behind it.
        app.register_diagnostic(
            Diagnostic::new(output_frames::OUTPUT_UNIVERSES)
                .with_smoothing_factor(f64::MIN_POSITIVE),
        );
        app.init_resource::<layer_stack::LayerStackPublication>();
        register_client_command::<trace::FixtureTraceCommand>(app, Undo::Skipped);
        app.add_systems(
            ApplyCommands,
            trace::handle_trace_fixture.in_set(EventHandling),
        );
        register_client_command::<route_validation::RouteValidationCommand>(app, Undo::Skipped);
        app.add_systems(
            ApplyCommands,
            (
                route_validation::handle_route_validation_commands,
                input_universe_settings::sync_input_universes_from_io_settings
                    .after(nightfall_io::IoStateSync),
            )
                .in_set(EventHandling),
        );

        // Register undoable commands
        {
            let mut registry = app.world_mut().resource_mut::<UndoRegistry>();
            registry.register::<FixtureCommand>();
            registry.register_operation::<undo::RestoreFixtureSnapshot>();
            registry.register_operation::<undo::RestoreFixtureRoutesSnapshot>();
            registry.register_operation::<undo::RestoreDmxRoutesSnapshot>();
            registry.register_operation::<undo::RestorePatchedFixtures>();
            registry.register_operation::<undo::RestoreOffsetSnapshot>();
            registry.register_operation::<undo::RestoreColorPathDefaultsSnapshot>();
            registry.register_operation::<DmxOperation>();
        }

        // Register event dispatchers for undo helper commands
        register_engine_operation::<undo::RestoreFixtureSnapshot>(app);
        register_engine_operation::<undo::RestoreFixtureRoutesSnapshot>(app);
        register_engine_operation::<undo::RestoreDmxRoutesSnapshot>(app);
        register_engine_operation::<undo::RestorePatchedFixtures>(app);
        register_engine_operation::<undo::RestoreOffsetSnapshot>(app);
        register_engine_operation::<undo::RestoreColorPathDefaultsSnapshot>(app);

        app.add_systems(
            ApplyCommands,
            (
                events::handle_set_dmx_channels,
                transport_holds::handle_set_transport_dmx_channels,
                events::handle_restore_fixture_snapshot
                    .after(nightfall_undo::systems::handle_undo_commands),
                events::handle_restore_fixture_routes_snapshot,
                events::handle_restore_dmx_routes_snapshot,
                events::handle_restore_patched_fixtures,
                events::handle_restore_offset_snapshot,
                events::handle_restore_color_path_defaults_snapshot,
            )
                .chain()
                .in_set(EventHandling),
        );

        app.add_systems(
            ApplyCommands,
            fixture_events::crud_events.in_set(EventHandling),
        );
        // Expiring stale DMX input is time-driven, so it runs once per update, not per rerun.
        app.add_systems(
            Update,
            stale_inputs::clear_stale_input_channels.after(CommandApplication),
        );

        app.configure_sets(
            Render,
            (
                ParkedVirtualParameters
                    .in_set(OutputProcessing)
                    .before(VirtualRelations),
                ParkedOutput
                    .in_set(OutputProcessing)
                    .after(VirtualRelations),
            ),
        );
        // Virtual relation masters, virtual dimmers included, scale the composited values before
        // output.
        app.add_systems(
            Render,
            relations::apply_virtual_relations
                .in_set(OutputProcessing)
                .in_set(VirtualRelations),
        );

        // Runs after every event handler, like the console manual layer, so releases planned
        // by user commands in this update apply before the next render.
        app.add_systems(
            ApplyCommands,
            transport_holds::handle_transport_dmx_operations.after(EventHandling),
        );

        app.add_systems(
            Update,
            (
                route_validation::validate_routes_on_change
                    .before(route_resolution::derive_console_addresses),
                route_resolution::derive_console_addresses,
                route_resolution::resolve_input_routes,
            )
                .chain()
                .in_set(InputHandling),
        );

        app.add_systems(
            Render,
            (
                route_resolution::resolve_output_routes,
                output_frames::update_input_routing,
                universe::dmx_universes,
                transport_holds::resolve_transport_holds,
                output_frames::compose_output_frames,
                output_frames::record_output_universes,
                universe::dmx_universes_debug,
            )
                .chain()
                .in_set(DmxOutput),
        );

        // WebSocket forwarding and sends owned by fixtures plugin
        app.add_systems(
            PostUpdate,
            websocket::forward_fixture_commands.in_set(ClientFeedback),
        );
        app.add_systems(
            Render,
            (
                universe_stream::send_dmx_universes.after(DmxOutput),
                websocket::send_input_contribution_trace,
                websocket::send_parameter_state.after(DmxOutput),
                // Layer stack slots refer to the parameter layout published before it.
                layer_stack::send_layer_stack_at_interval.after(websocket::send_parameter_state),
            )
                .in_set(ClientOutput),
        );

        app.add_systems(
            Update,
            (
                websocket::request_streams_on_resync,
                layer_stack::handle_resync_state,
            )
                .in_set(ResyncHandling),
        );
        // Geometry comes from the fixture library, which can change in the same frame as the
        // fixtures it describes (a rig import adds both); republishing when the provider is
        // replaced keeps new fixtures from staying without geometry.
        app.add_client_feed::<websocket::FixturesFeed>().on_change(
            websocket::fixtures_changed
                .or_else(resource_exists_and_changed::<geometry::GeometryProviderResource>)
                .or_else(resource_changed::<geometry::ShowFixtureGeometries>),
        );
        app.add_client_feed::<websocket::RoutesFeed>()
            .resync_after(resync_client_feed::<websocket::FixturesFeed>)
            .on_change(websocket::routes_changed);
        app.add_client_feed::<websocket::ColorPathDefaultsFeed>()
            .resync_after(resync_client_feed::<websocket::RoutesFeed>)
            .on_change(resource_changed::<prelude::FixtureDataProviderExt>);
        app.add_resource_feed::<prelude::RouteValidationSettings>()
            .resync_after(resync_client_feed::<websocket::ColorPathDefaultsFeed>);
        app.add_systems(
            ApplyCommands,
            // After update ingress, so a watch sent just before a disconnect cannot outlive it.
            universe_stream::forget_disconnected_watchers.in_set(EventHandling),
        );
    }
}

/// Update to fixture 3D position (all coordinates or individual axis)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
pub enum FixturePlacementPositionUpdate {
    /// Set all position coordinates at once
    All(PlacementPosition),
    /// Set only X coordinate
    X(f32),
    /// Set only Y coordinate
    Y(f32),
    /// Set only Z coordinate
    Z(f32),
}

/// Update to fixture 3D rotation (all angles or individual axis)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
pub enum FixturePlacementRotationUpdate {
    /// Set all rotation angles at once
    All(PlacementRotation),
    /// Set only X rotation (pitch)
    X(f32),
    /// Set only Y rotation (yaw)
    Y(f32),
    /// Set only Z rotation (roll)
    Z(f32),
}

/// A per-fixture placement update payload for batch placement operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct FixturePlacementUpdateEntry {
    /// ID of the fixture
    pub id: u32,
    /// Position update (None = no change)
    pub position: Option<FixturePlacementPositionUpdate>,
    /// Rotation update (None = no change)
    pub rotation: Option<FixturePlacementRotationUpdate>,
}

/// Route endpoint reference for patch commands (fixture IDs, transports, console, disabled).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
pub enum RouteEndpoint {
    /// Console endpoint (optionally scoped to a universe range and address)
    Console {
        /// Optional universe range
        universe: Option<DmxRange>,
        /// Optional DMX address
        address: Option<u16>,
    },
    /// Transport endpoint (sACN/Art-Net/uDMX)
    Transport {
        /// Protocol name for input sources or output transport target ID for output targets
        target: String,
        /// Optional universe range
        universe: Option<DmxRange>,
        /// Optional DMX address
        address: Option<u16>,
    },
    /// Fixture endpoint (fixture IDs with optional element/param)
    Fixture {
        /// Fixture IDs
        ids: Vec<u32>,
        /// Optional element index (1-based)
        element: Option<u16>,
        /// Optional parameter name
        param: Option<String>,
    },
    /// An additional DMX break (2 or higher) of fixtures, patched as a whole
    FixtureBreak {
        /// Fixture IDs
        ids: Vec<u32>,
        /// DMX break number
        dmx_break: u16,
    },
    /// Disabled endpoint (filter)
    Disabled,
}

/// One route added by [`FixtureCommand::PatchRig`], with default priority and fixtures
/// packed one after another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct PatchRoute {
    /// Route source endpoint.
    pub source: RouteEndpoint,
    /// Route target endpoint.
    pub target: RouteEndpoint,
}

/// Changes [`FixtureCommand::PatchRig`] makes to a fixture already in the show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[typeshare::typeshare]
pub struct RigFixtureUpdate {
    /// UID of the fixture to change.
    #[serde(with = "nightfall::serde_uuid_simple")]
    #[typeshare(serialized_as = "String")]
    pub uid: uuid::Uuid,
    /// New label, or `None` to keep it.
    pub label: Option<String>,
    /// New placement, or `None` to keep it.
    pub placement: Option<crate::placement::FixturePlacement>,
    /// Remove the fixture's console patch so the command's routes can patch it again.
    pub repatch: bool,
}

/// Commands for fixture-related operations
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
#[serde(deny_unknown_fields)]
pub enum FixtureCommand {
    /// Store a fixture
    StoreFixture(fixture::Fixture),

    /// Rename a fixture
    RenameFixture {
        /// ID of the fixture
        id: u32,
        /// New ID for the fixture
        new_id: u32,
    },

    /// Delete a fixture
    DeleteFixture(u32),

    /// Add fixtures, change or remove fixtures already in the show and patch them, as one
    /// change.
    ///
    /// Every fixture and route is checked before the change is kept, so one conflicting ID,
    /// UID or address leaves the show unchanged. Used to bring in or refresh a whole rig at
    /// once. Removed fixtures free their addresses for the added and repatched ones.
    PatchRig {
        /// Fixtures to add, each with an ID and UID no other fixture uses.
        ///
        /// Sent with each fixture type once, since a rig repeats a few types many times.
        #[serde(with = "fixtures_by_type")]
        #[typeshare(serialized_as = "FixturesByType")]
        add: Vec<fixture::Fixture>,
        /// Fixtures already in the show to change.
        update: Vec<RigFixtureUpdate>,
        /// Routes patching the added and repatched fixtures, applied in order.
        routes: Vec<PatchRoute>,
        /// UIDs of fixtures in the show to remove, with their routes.
        #[serde(default)]
        #[typeshare(serialized_as = "Vec<String>")]
        remove: Vec<uuid::Uuid>,
    },

    /// Set raw DMX channel values
    SetDmxChannels {
        /// DMX channel selection expression
        channels: DmxChannelExpr,
        /// Raw DMX value (0-255)
        value: ChannelDmxValue,
    },

    /// Hold raw values on an output transport's wire universes, over anything patched there
    SetTransportDmxChannels {
        /// Output transport target ID, as used by patch commands
        target: String,
        /// Wire channel selection expression
        channels: DmxChannelExpr,
        /// Raw DMX value (0-255)
        value: ChannelDmxValue,
    },

    /// Update placement for multiple fixtures in one command.
    UpdateFixturePlacements {
        /// Per-fixture updates to apply.
        updates: Vec<FixturePlacementUpdateEntry>,
    },

    /// Update fixture patch (universe/address/transport)
    UpdateFixturePatch {
        /// ID of the fixture
        id: u32,
        /// DMX universe (1-based)
        universe: u16,
        /// DMX start address (1-512)
        address: u16,
        /// Optional transport override (None = keep current)
        transport: Option<OutputTransport>,
    },

    /// Add a DMX route (input/output/disabled)
    AddDmxRoute {
        /// Route source endpoint
        source: RouteEndpoint,
        /// Route target endpoint
        target: RouteEndpoint,
        /// Route priority (lower runs first)
        priority: i32,
        /// Give every fixture the same address instead of packing them one after another
        clone: bool,
    },

    /// Remove DMX routes matching the filter
    RemoveDmxRoutes {
        /// Optional source filter
        source: Option<RouteEndpoint>,
        /// Optional target filter
        target: Option<RouteEndpoint>,
        /// Optional priority filter
        priority: Option<i32>,
        /// Optional clone filter
        clone: Option<bool>,
    },

    /// Update fixture parameter metadata offset
    UpdateFixtureParameterOffset {
        /// ID of the fixture
        id: u32,
        /// Parameter attribute to update
        attribute: Attribute,
        /// New offset value (raw DMX or percentage of range)
        offset: ParameterValue,
    },

    /// Set or clear the default color path for a fixture or fixture element.
    SetColorPathDefault {
        /// Fixture or fixture element receiving the default.
        fixture: FixtureRef,
        /// Color path ID to assign, or None to clear the default.
        color_path_id: Option<ColorPathId>,
    },

    /// Set or clear the default color path for a fixture or fixture element by fixture ID.
    SetColorPathDefaultById {
        /// Fixture ID receiving the default.
        id: u32,
        /// Optional element index receiving the default.
        element_index: Option<u32>,
        /// Color path ID to assign, or None to clear the default.
        color_path_id: Option<ColorPathId>,
    },

    /// Clear transport input assertions whose source universes are stale.
    ReleaseStaleInputs,
}

impl IngressCommand for FixtureCommand {}
