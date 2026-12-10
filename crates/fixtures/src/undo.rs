// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Undo/redo implementations for fixture commands.

use nightfall::command_types::{DmxChannelExpr, DmxChannelRef};
use nightfall::prelude::{ColorPathDefault, FixtureRef};
use nightfall_dmx::prelude::*;
use nightfall_engine::prelude::*;
use nightfall_fixture_model::prelude::*;
#[cfg(test)]
use nightfall_io::prelude::{OutputTransport, SacnDelivery};
use nightfall_undo::prelude::*;
use serde::{Deserialize, Serialize};

use crate::prelude::*;
use crate::transport_holds::snapshot_held_channels;

/// Snapshot of a single parameter's data for restoration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParameterSnapshot {
    /// Fixture element index (1-based)
    pub element_index: u32,
    /// Parameter metadata (attribute, resolution, etc.)
    pub metadata: ParameterMetadata,
    /// Parameter values (default, current, highlight)
    pub values: ParameterValues,
}

/// Complete snapshot of a fixture including all parameter state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FixtureSnapshot {
    /// The fixture data
    pub fixture: Fixture,
    /// Snapshots of all parameters
    pub parameters: Vec<ParameterSnapshot>,
    /// Fixture and fixture-element color path defaults owned by this fixture.
    pub color_path_defaults: Vec<ColorPathDefault>,
    /// Every DMX route as it was before the fixture was deleted, restored with the fixture.
    ///
    /// `None` when the snapshot undoes a fixture update, which leaves routes alone.
    pub routes: Option<DmxRoutesSnapshot>,
}

/// Snapshot of route configuration for a fixture.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FixtureRoutesSnapshot {
    /// Fixture ID this snapshot belongs to
    pub fixture_id: u32,
    /// Output routes tied to the fixture.
    pub output_routes: Vec<OutputRoute>,
}

/// Command to restore route configuration for a fixture.
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
pub struct RestoreFixtureRoutesSnapshot(pub FixtureRoutesSnapshot);

/// Snapshot of all DMX routes (input, output, and disabled).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DmxRoutesSnapshot {
    /// Input routes.
    pub input_routes: Vec<InputRoute>,
    /// Output routes.
    pub output_routes: Vec<OutputRoute>,
    /// Disabled routes.
    pub disabled_routes: Vec<DisabledRoute>,
}

/// Command to restore all DMX routes.
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
pub struct RestoreDmxRoutesSnapshot(pub DmxRoutesSnapshot);

/// State to return to after a rig was patched, or to bring the rig back after it was
/// undone.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchedFixturesSnapshot {
    /// Fixtures to remove, by UID.
    pub remove: Vec<uuid::Uuid>,
    /// Fixtures to bring back with their parameter state.
    pub restore: Vec<FixtureSnapshot>,
    /// Fixture definitions (label, placement and the rest) to put back on fixtures that stay
    /// in the show, leaving their parameters alone.
    pub revert: Vec<Fixture>,
    /// Every DMX route as it should be afterwards.
    pub routes: DmxRoutesSnapshot,
}

/// Command that removes and restores a batch of fixtures and puts back the DMX routes;
/// undoes and redoes [`FixtureCommand::PatchRig`].
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
pub struct RestorePatchedFixtures(pub PatchedFixturesSnapshot);

/// Snapshot of parameter offset configuration for a fixture.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OffsetSnapshot {
    /// Fixture ID this offset belongs to
    pub fixture_id: u32,
    /// Attribute that was changed
    pub attribute: Attribute,
    /// Previous offset values for each element (element_index 1-based, offset)
    pub offsets: Vec<(u32, ParameterValue)>,
}

/// Command to restore parameter offset configuration.
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
pub struct RestoreOffsetSnapshot(pub OffsetSnapshot);

/// Snapshot of all color path defaults before restoring a fixture-default edit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColorPathDefaultsSnapshot {
    /// Persistable fixture and fixture-element default entries.
    pub defaults: Vec<ColorPathDefault>,
}

/// Command to restore the full fixture color path default table.
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
pub struct RestoreColorPathDefaultsSnapshot(pub ColorPathDefaultsSnapshot);

/// Command to restore a fixture from a complete snapshot.
///
/// This re-creates the fixture in DataProvider and respawns all Parameter entities.
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
pub struct RestoreFixtureSnapshot(pub FixtureSnapshot);

impl EngineOperation for RestoreFixtureRoutesSnapshot {}

impl EngineOperation for RestoreDmxRoutesSnapshot {}

impl EngineOperation for RestorePatchedFixtures {}

impl EngineOperation for RestoreOffsetSnapshot {}

impl EngineOperation for RestoreColorPathDefaultsSnapshot {}

impl EngineOperation for RestoreFixtureSnapshot {}

impl Undoable for RestoreFixtureSnapshot {
    /// Redoes a restore: a fixture that is stored now (an undone update) is snapshotted so
    /// redo puts this state back, while a fixture that is gone (an undone delete) is deleted
    /// again.
    fn inverse(&self, ctx: &UndoContext) -> Option<Box<dyn Undoable>> {
        let fixtures = ctx.world.resource::<FixtureDataProviderExt>();
        match fixtures.inner.get(self.0.fixture.identifiers.uid) {
            Ok(current) => Some(Box::new(RestoreFixtureSnapshot(snapshot_fixture(
                ctx, &current,
            )))),
            Err(_) => Some(Box::new(FixtureCommand::DeleteFixture(
                self.0.fixture.identifiers.id,
            ))),
        }
    }

    fn description(&self) -> String {
        format!("Restore Fixture {}", self.0.fixture.identifiers.id)
    }
}

impl Undoable for RestoreFixtureRoutesSnapshot {
    fn inverse(&self, ctx: &UndoContext) -> Option<Box<dyn Undoable>> {
        // Capture current route state before restoring the old one
        let snapshot = snapshot_route_state(ctx, self.0.fixture_id)?;
        Some(Box::new(RestoreFixtureRoutesSnapshot(snapshot)))
    }

    fn description(&self) -> String {
        format!("Restore Fixture {} Routes", self.0.fixture_id)
    }
}

impl Undoable for RestoreDmxRoutesSnapshot {
    fn inverse(&self, ctx: &UndoContext) -> Option<Box<dyn Undoable>> {
        Some(Box::new(RestoreDmxRoutesSnapshot(snapshot_dmx_routes(ctx))))
    }

    fn description(&self) -> String {
        "Restore DMX Routes".to_string()
    }
}

impl Undoable for RestorePatchedFixtures {
    /// Swaps the roles: fixtures this restore removes come back, fixtures it brings back
    /// are removed again, and reverted fixtures get their current definitions back, with
    /// the routes as they are now.
    fn inverse(&self, ctx: &UndoContext) -> Option<Box<dyn Undoable>> {
        let fixtures = ctx.world.resource::<FixtureDataProviderExt>();
        let restore = self
            .0
            .remove
            .iter()
            .filter_map(|uid| fixtures.inner.get(*uid).ok())
            .map(|fixture| snapshot_fixture(ctx, &fixture))
            .collect();
        let remove = self
            .0
            .restore
            .iter()
            .map(|snapshot| snapshot.fixture.identifiers.uid)
            .collect();
        let revert = self
            .0
            .revert
            .iter()
            .filter_map(|fixture| fixtures.inner.get(fixture.identifiers.uid).ok())
            .map(|fixture| (*fixture).clone())
            .collect();
        Some(Box::new(RestorePatchedFixtures(PatchedFixturesSnapshot {
            remove,
            restore,
            revert,
            routes: snapshot_dmx_routes(ctx),
        })))
    }

    fn description(&self) -> String {
        format!(
            "Restore Patch of {} Fixtures",
            self.0.remove.len().max(self.0.restore.len()) + self.0.revert.len()
        )
    }
}

impl Undoable for RestoreOffsetSnapshot {
    fn inverse(&self, ctx: &UndoContext) -> Option<Box<dyn Undoable>> {
        // Capture current offsets for all elements before restoring
        let fixtures = ctx.world.resource::<FixtureDataProviderExt>();
        let fixture = fixtures.inner.from_id(self.0.fixture_id).ok()?;

        let mut offsets = Vec::new();
        for (idx, element) in fixture.elements.iter().enumerate() {
            let element_index = idx as u32 + 1;
            for param in &element.parameters {
                if param.attribute == self.0.attribute {
                    offsets.push((element_index, param.offset));
                }
            }
        }

        if offsets.is_empty() {
            return None;
        }

        Some(Box::new(RestoreOffsetSnapshot(OffsetSnapshot {
            fixture_id: self.0.fixture_id,
            attribute: self.0.attribute.clone(),
            offsets,
        })))
    }

    fn description(&self) -> String {
        format!(
            "Restore Fixture {} {:?} Offset",
            self.0.fixture_id, self.0.attribute
        )
    }
}

/// Captures the hold state of the wire channels an expression addresses on a target output.
fn snapshot_transport_holds(
    ctx: &UndoContext,
    target: &str,
    channels: &DmxChannelExpr,
) -> Vec<HeldTransportDmxChannelState> {
    snapshot_held_channels(
        ctx.world.resource::<ConsoleDmxUniverses>(),
        target,
        channels.expand(),
    )
}

/// Captures the current manual write state of each channel so undo can put it back.
fn snapshot_manual_channels(
    ctx: &UndoContext,
    channels: impl IntoIterator<Item = DmxChannelRef>,
) -> Vec<ManualDmxChannelState> {
    let universes = ctx.world.resource::<ConsoleDmxUniverses>();
    channels
        .into_iter()
        .map(|channel| ManualDmxChannelState {
            channel,
            manual_value: (universes.get_origin(channel.universe, channel.address)
                == Some(ConsoleChannelOrigin::ManualCommand))
            .then(|| universes.get_value(channel.universe, channel.address))
            .flatten(),
        })
        .collect()
}

impl Undoable for DmxOperation {
    fn inverse(&self, ctx: &UndoContext) -> Option<Box<dyn Undoable>> {
        match self {
            DmxOperation::ReleaseChannels { channels } => {
                let snapshot = snapshot_manual_channels(ctx, channels.expand());
                // Releasing channels that carry no manual write changes nothing worth undoing.
                snapshot
                    .iter()
                    .any(|state| state.manual_value.is_some())
                    .then(|| {
                        Box::new(DmxOperation::RestoreChannels { channels: snapshot })
                            as Box<dyn Undoable>
                    })
            }
            DmxOperation::RestoreChannels { channels } => {
                Some(Box::new(DmxOperation::RestoreChannels {
                    channels: snapshot_manual_channels(
                        ctx,
                        channels.iter().map(|state| state.channel),
                    ),
                }))
            }
            DmxOperation::ReleaseTransportChannels { target, channels } => {
                let snapshot = snapshot_transport_holds(ctx, target, channels);
                // Releasing channels that hold nothing changes nothing worth undoing.
                snapshot
                    .iter()
                    .any(|state| state.held_value.is_some())
                    .then(|| {
                        Box::new(DmxOperation::RestoreTransportChannels { channels: snapshot })
                            as Box<dyn Undoable>
                    })
            }
            DmxOperation::RestoreTransportChannels { channels } => {
                let universes = ctx.world.resource::<ConsoleDmxUniverses>();
                Some(Box::new(DmxOperation::RestoreTransportChannels {
                    channels: channels
                        .iter()
                        .map(|state| HeldTransportDmxChannelState {
                            held_value: universes.held_wire_value(
                                &state.target,
                                state.channel.universe,
                                state.channel.address,
                            ),
                            ..state.clone()
                        })
                        .collect(),
                }))
            }
        }
    }

    fn description(&self) -> String {
        match self {
            DmxOperation::ReleaseChannels { channels } => format!("Release DMX {channels}"),
            DmxOperation::RestoreChannels { .. } => "Restore DMX Channels".to_string(),
            DmxOperation::ReleaseTransportChannels { target, channels } => {
                format!("Release DMX {target}:{channels}")
            }
            DmxOperation::RestoreTransportChannels { .. } => {
                "Restore Held DMX Channels".to_string()
            }
        }
    }
}

impl Undoable for RestoreColorPathDefaultsSnapshot {
    fn inverse(&self, ctx: &UndoContext) -> Option<Box<dyn Undoable>> {
        let fixtures = ctx.world.resource::<FixtureDataProviderExt>();
        Some(Box::new(RestoreColorPathDefaultsSnapshot(
            ColorPathDefaultsSnapshot {
                defaults: fixtures.color_path_default_entries(),
            },
        )))
    }

    fn description(&self) -> String {
        "Restore Fixture Color Path Defaults".to_string()
    }
}

impl Undoable for FixtureCommand {
    fn inverse(&self, ctx: &UndoContext) -> Option<Box<dyn Undoable>> {
        let fixtures = ctx.world.resource::<FixtureDataProviderExt>();
        match self {
            FixtureCommand::StoreFixture(fixture) => {
                // Check if this is update vs create
                match fixtures.inner.get(fixture.identifiers.uid) {
                    Ok(existing) => {
                        // Update: snapshot existing state for restoration
                        let snapshot = snapshot_fixture(ctx, &existing);
                        Some(Box::new(RestoreFixtureSnapshot(snapshot)))
                    }
                    Err(_) => {
                        // Create: inverse is delete
                        Some(Box::new(FixtureCommand::DeleteFixture(
                            fixture.identifiers.id,
                        )))
                    }
                }
            }
            FixtureCommand::DeleteFixture(id) => {
                // Capture full fixture state before deletion, including the routes that
                // deleting the fixture prunes
                fixtures.inner.from_id(*id).ok().map(|fixture_ref| {
                    let snapshot = FixtureSnapshot {
                        routes: Some(snapshot_dmx_routes(ctx)),
                        ..snapshot_fixture(ctx, &fixture_ref)
                    };
                    Box::new(RestoreFixtureSnapshot(snapshot)) as Box<dyn Undoable>
                })
            }
            FixtureCommand::RenameFixture { id, new_id } => {
                Some(Box::new(FixtureCommand::RenameFixture {
                    id: *new_id,
                    new_id: *id,
                }))
            }
            FixtureCommand::SetDmxChannels { channels, .. } => {
                Some(Box::new(DmxOperation::RestoreChannels {
                    channels: snapshot_manual_channels(ctx, channels.expand()),
                }))
            }
            FixtureCommand::SetTransportDmxChannels {
                target, channels, ..
            } => Some(Box::new(DmxOperation::RestoreTransportChannels {
                channels: snapshot_transport_holds(ctx, target, channels),
            })),
            FixtureCommand::UpdateFixturePlacements { updates } => {
                let mut inverse_updates = Vec::new();
                for update in updates {
                    let fixture_ref = fixtures.inner.from_id(update.id).ok()?;
                    let old_placement = fixture_ref.placement.clone();
                    inverse_updates.push(crate::FixturePlacementUpdateEntry {
                        id: update.id,
                        position: Some(FixturePlacementPositionUpdate::All(old_placement.position)),
                        rotation: Some(FixturePlacementRotationUpdate::All(old_placement.rotation)),
                    });
                }

                Some(Box::new(FixtureCommand::UpdateFixturePlacements {
                    updates: inverse_updates,
                }))
            }
            FixtureCommand::UpdateFixturePatch { id, .. } => {
                snapshot_route_state(ctx, *id).map(|snapshot| {
                    Box::new(RestoreFixtureRoutesSnapshot(snapshot)) as Box<dyn Undoable>
                })
            }
            FixtureCommand::AddDmxRoute { .. } => {
                Some(Box::new(RestoreDmxRoutesSnapshot(snapshot_dmx_routes(ctx))))
            }
            FixtureCommand::PatchRig {
                add,
                update,
                remove,
                ..
            } => Some(Box::new(RestorePatchedFixtures(PatchedFixturesSnapshot {
                remove: add.iter().map(|fixture| fixture.identifiers.uid).collect(),
                restore: remove
                    .iter()
                    .filter_map(|uid| fixtures.inner.get(*uid).ok())
                    .map(|fixture| snapshot_fixture(ctx, &fixture))
                    .collect(),
                revert: update
                    .iter()
                    .filter_map(|change| fixtures.inner.get(change.uid).ok())
                    .map(|fixture| (*fixture).clone())
                    .collect(),
                routes: snapshot_dmx_routes(ctx),
            }))),
            FixtureCommand::RemoveDmxRoutes { .. } => {
                Some(Box::new(RestoreDmxRoutesSnapshot(snapshot_dmx_routes(ctx))))
            }
            FixtureCommand::UpdateFixtureParameterOffset { id, attribute, .. } => {
                // Snapshot current offsets for all elements with this attribute before update
                fixtures.inner.from_id(*id).ok().and_then(|fixture_ref| {
                    let mut offsets = Vec::new();
                    for (idx, element) in fixture_ref.elements.iter().enumerate() {
                        let element_index = idx as u32 + 1;
                        for param in &element.parameters {
                            if param.attribute == *attribute {
                                offsets.push((element_index, param.offset));
                            }
                        }
                    }

                    if offsets.is_empty() {
                        return None;
                    }

                    Some(Box::new(RestoreOffsetSnapshot(OffsetSnapshot {
                        fixture_id: *id,
                        attribute: attribute.clone(),
                        offsets,
                    })) as Box<dyn Undoable>)
                })
            }
            FixtureCommand::SetColorPathDefault { .. }
            | FixtureCommand::SetColorPathDefaultById { .. } => Some(Box::new(
                RestoreColorPathDefaultsSnapshot(ColorPathDefaultsSnapshot {
                    defaults: fixtures.color_path_default_entries(),
                }),
            )),
            // Stale input values come from the wire and cannot be restored.
            FixtureCommand::ReleaseStaleInputs => None,
        }
    }

    fn description(&self) -> String {
        match self {
            FixtureCommand::StoreFixture(f) => format!("Store Fixture {}", f.identifiers.id),
            FixtureCommand::DeleteFixture(id) => format!("Delete Fixture {}", id),
            FixtureCommand::RenameFixture { id, new_id } => {
                format!("Rename Fixture {} → {}", id, new_id)
            }
            FixtureCommand::SetDmxChannels { channels, value } => {
                format!("Set DMX {} @ {}", channels, value)
            }
            FixtureCommand::SetTransportDmxChannels {
                target,
                channels,
                value,
            } => format!("Set DMX {target}:{channels} @ {value}"),
            FixtureCommand::UpdateFixturePlacements { updates } => {
                format!("Update {} Fixture Placements", updates.len())
            }
            FixtureCommand::UpdateFixturePatch { id, .. } => {
                format!("Update Fixture {} Routes", id)
            }
            FixtureCommand::AddDmxRoute { .. } => "Add DMX Route".to_string(),
            FixtureCommand::PatchRig {
                add,
                update,
                remove,
                ..
            } if !remove.is_empty() => format!(
                "Patch Rig ({} New, {} Updated, {} Removed)",
                add.len(),
                update.len(),
                remove.len()
            ),
            FixtureCommand::PatchRig { add, update, .. } => {
                format!("Patch Rig ({} New, {} Updated)", add.len(), update.len())
            }
            FixtureCommand::RemoveDmxRoutes { .. } => "Remove DMX Routes".to_string(),
            FixtureCommand::UpdateFixtureParameterOffset { id, .. } => {
                format!("Update Fixture {} Parameter Offset", id)
            }
            FixtureCommand::SetColorPathDefault {
                fixture,
                color_path_id,
            } => match color_path_id {
                Some(color_path_id) => format!(
                    "Set Fixture {} Color Path {}",
                    fixture.fixture_uid, color_path_id
                ),
                None => format!("Clear Fixture {} Color Path", fixture.fixture_uid),
            },
            FixtureCommand::SetColorPathDefaultById {
                id,
                element_index,
                color_path_id,
            } => {
                let target = match element_index {
                    Some(element_index) => format!("{}.{}", id, element_index),
                    None => id.to_string(),
                };
                match color_path_id {
                    Some(color_path_id) => {
                        format!("Set Fixture {} Color Path {}", target, color_path_id)
                    }
                    None => format!("Clear Fixture {} Color Path", target),
                }
            }
            FixtureCommand::ReleaseStaleInputs => "Release Stale Inputs".to_string(),
        }
    }
}

/// Creates a snapshot of a fixture including metadata and live values for all its parameters.
///
/// Parameter entities are respawned from this metadata and value state during restoration.
fn snapshot_fixture(ctx: &UndoContext, fixture: &Fixture) -> FixtureSnapshot {
    snapshot_fixture_state(
        ctx.world.resource::<FixtureDataProviderExt>(),
        fixture,
        |entity| {
            ctx.world
                .get::<Parameter>(entity)
                .map(|parameter| parameter.values.clone())
        },
    )
}

/// Snapshots a stored fixture with its parameter metadata, the values `parameter_values`
/// reports for each indexed parameter entity, and its color path defaults, leaving routes
/// untouched.
///
/// Systems that replace fixtures call this with a parameter query before the replacement,
/// so the snapshot restores what the fixture was. Parameters without a reported value
/// restore their defaults.
pub fn snapshot_fixture_state(
    fixtures: &FixtureDataProviderExt,
    fixture: &Fixture,
    parameter_values: impl Fn(bevy_ecs::entity::Entity) -> Option<ParameterValues>,
) -> FixtureSnapshot {
    let mut parameters = Vec::new();

    for (idx, element) in fixture.elements.iter().enumerate() {
        let element_index = idx as u32 + 1;
        let element_ref = FixtureRef {
            fixture_uid: fixture.identifiers.uid,
            index: Some(element_index),
        };

        for param_metadata in &element.parameters {
            let parameter_instance = fixtures
                .try_parameter_for_element_attribute(&element_ref, &param_metadata.attribute);
            let values = parameter_instance
                .and_then(|parameter| parameter_values(parameter.entity()))
                .unwrap_or_default();

            parameters.push(ParameterSnapshot {
                element_index,
                metadata: param_metadata.clone(),
                values,
            });
        }
    }

    FixtureSnapshot {
        fixture: fixture.clone(),
        parameters,
        color_path_defaults: fixtures
            .color_path_default_entries()
            .into_iter()
            .filter(|default| default.fixture.fixture_uid == fixture.identifiers.uid)
            .collect(),
        routes: None,
    }
}

fn output_route_matches_fixture(route: &OutputRoute, uid: uuid::Uuid) -> bool {
    route
        .source
        .fixture_uids()
        .is_some_and(|uids| uids.contains(&uid))
}

fn snapshot_route_state(ctx: &UndoContext, fixture_id: u32) -> Option<FixtureRoutesSnapshot> {
    let fixtures = ctx.world.resource::<FixtureDataProviderExt>();
    let fixture = fixtures.inner.from_id(fixture_id).ok()?;
    let output_routes = ctx.world.resource::<OutputRoutes>();

    let output_snapshot = output_routes
        .routes
        .iter()
        .filter(|route| output_route_matches_fixture(route, fixture.identifiers.uid))
        .cloned()
        .collect();

    Some(FixtureRoutesSnapshot {
        fixture_id,
        output_routes: output_snapshot,
    })
}

fn snapshot_dmx_routes(ctx: &UndoContext) -> DmxRoutesSnapshot {
    let input_routes = ctx.world.resource::<InputRoutes>();
    let output_routes = ctx.world.resource::<OutputRoutes>();
    let disabled_routes = ctx.world.resource::<DisabledRoutes>();

    DmxRoutesSnapshot {
        input_routes: input_routes.routes.clone(),
        output_routes: output_routes.routes.clone(),
        disabled_routes: disabled_routes.routes.clone(),
    }
}

#[cfg(test)]
mod tests {
    use bevy_ecs::world::World;
    use moonshine_kind::Instance;
    use nightfall::prelude::{ColorPathId, Identifiers};
    use uuid::Uuid;

    use super::*;

    fn create_test_fixture(id: u32, num_elements: usize) -> Fixture {
        let uid = Uuid::new_v4();
        Fixture {
            identifiers: Identifiers {
                id,
                uid,
                label: format!("Test Fixture {}", id),
            },
            make: "Test".to_string(),
            model: "LED Bar".to_string(),
            mode: "RGB".to_string(),
            elements: (0..num_elements)
                .map(|i| FixtureElement {
                    label: format!("Pixel {}", i + 1),
                    parameters: vec![ParameterMetadata {
                        dmx_slots: Default::default(),
                        functions: Vec::new(),
                        default_dmx: None,
                        highlight_dmx: None,
                        resolution: DmxValueResolution::Coarse,
                        attribute: Attribute::Intensity,
                        native_unit: Attribute::Intensity.native_unit(),
                        value_polarity: Attribute::Intensity.value_polarity(),
                        min: 0.0,
                        max: 255.0,
                        offset: ParameterValue::Absolute { value: 0.0 },
                        is_inverted: false,
                        is_snap: false,
                        merge_type: MergeStrategy::LTP,
                        scaled_by_intensity_masters: true,
                    }],
                })
                .collect(),
            physical: None,
            placement: Default::default(),
            layout: None,
            library_asset_etag: None,
            rig_source: None,
        }
    }

    #[test]
    fn test_route_snapshot_captures_fixture_routes() {
        let mut world = World::new();

        let fixture = create_test_fixture(1, 1);
        let fixture_uid = fixture.identifiers.uid;

        let mut data_provider = FixtureDataProviderExt::default();
        data_provider.inner.add(fixture).unwrap();
        world.insert_resource(data_provider);

        world.insert_resource(OutputRoutes {
            routes: vec![
                OutputRoute {
                    source: OutputSource::Fixture {
                        uids: vec![fixture_uid],
                        element: None,
                        param: None,
                    },
                    target: OutputTarget::Transport {
                        target: "sacn".to_string(),
                        universe: Some(DmxRange::single(1)),
                        address: Some(10),
                    },
                    priority: 0,
                    clone: false,
                },
                OutputRoute {
                    source: OutputSource::Fixture {
                        uids: vec![Uuid::new_v4()],
                        element: None,
                        param: None,
                    },
                    target: OutputTarget::Transport {
                        target: "udmx".to_string(),
                        universe: Some(DmxRange::single(2)),
                        address: Some(5),
                    },
                    priority: 0,
                    clone: false,
                },
            ],
        });

        let ctx = UndoContext { world: &world };
        let snapshot = snapshot_route_state(&ctx, 1).expect("Snapshot should exist");

        assert_eq!(snapshot.output_routes.len(), 1);

        let route = &snapshot.output_routes[0];
        assert!(matches!(
            route.target,
            OutputTarget::Transport {
                ref target,
                universe: Some(_),
                address: Some(10),
            } if target == "sacn"
        ));
    }

    #[test]
    fn test_delete_fixture_inverse_captures_live_parameter_values() {
        let mut world = World::new();

        let fixture = create_test_fixture(1, 1);
        let fixture_uid = fixture.identifiers.uid;
        let parameter_values = ParameterValues {
            default_value: 11.0,
            highlight_value: 222.0,
            current_value: 123.0,
        };
        let parameter_metadata = fixture.elements[0].parameters[0].clone();
        let parameter_entity = world
            .spawn(Parameter {
                metadata: parameter_metadata,
                values: parameter_values.clone(),
            })
            .id();

        let mut data_provider = FixtureDataProviderExt::default();
        data_provider.inner.add(fixture).unwrap();
        let parameter = unsafe { Instance::<Parameter>::from_entity_unchecked(parameter_entity) };
        data_provider.add_parameter(
            FixtureRef {
                fixture_uid,
                index: Some(1),
            },
            Attribute::Intensity,
            parameter,
        );
        let element_ref = FixtureRef {
            fixture_uid,
            index: Some(1),
        };
        data_provider.set_color_path_default(element_ref.clone(), Some(ColorPathId(2)));
        world.insert_resource(data_provider);
        let output_route = OutputRoute {
            source: OutputSource::Fixture {
                uids: vec![fixture_uid],
                element: None,
                param: None,
            },
            target: OutputTarget::Transport {
                target: "sacn".to_string(),
                universe: Some(DmxRange::single(1)),
                address: Some(1),
            },
            priority: 0,
            clone: false,
        };
        world.insert_resource(InputRoutes::default());
        world.insert_resource(OutputRoutes {
            routes: vec![output_route.clone()],
        });
        world.insert_resource(DisabledRoutes::default());

        let ctx = UndoContext { world: &world };
        let inverse = FixtureCommand::DeleteFixture(1)
            .inverse(&ctx)
            .expect("delete fixture should produce a restore inverse");
        let restore = inverse
            .as_any()
            .downcast_ref::<RestoreFixtureSnapshot>()
            .expect("delete fixture inverse should restore a fixture snapshot");

        assert_eq!(restore.0.parameters.len(), 1);
        assert_eq!(
            restore.0.parameters[0].values.default_value,
            parameter_values.default_value
        );
        assert_eq!(
            restore.0.parameters[0].values.highlight_value,
            parameter_values.highlight_value
        );
        assert_eq!(
            restore.0.parameters[0].values.current_value,
            parameter_values.current_value
        );
        assert_eq!(
            restore.0.color_path_defaults,
            vec![ColorPathDefault {
                fixture: element_ref,
                color_path_id: ColorPathId(2),
            }]
        );
        let routes = restore
            .0
            .routes
            .as_ref()
            .expect("delete fixture inverse should capture the routes the delete prunes");
        assert_eq!(routes.output_routes, vec![output_route]);
    }

    #[test]
    fn test_offset_snapshot_captures_per_element_offsets() {
        let mut world = World::new();

        // Create a 3-element fixture with different offsets per element
        let uid = Uuid::new_v4();
        let fixture = Fixture {
            identifiers: Identifiers {
                id: 1,
                uid,
                label: "Test Fixture".to_string(),
            },
            make: "Test".to_string(),
            model: "LED Bar".to_string(),
            mode: "RGB".to_string(),
            elements: vec![
                FixtureElement {
                    label: "Pixel 1".to_string(),
                    parameters: vec![ParameterMetadata {
                        dmx_slots: Default::default(),
                        functions: Vec::new(),
                        default_dmx: None,
                        highlight_dmx: None,
                        resolution: DmxValueResolution::Coarse,
                        attribute: Attribute::Intensity,
                        native_unit: Attribute::Intensity.native_unit(),
                        value_polarity: Attribute::Intensity.value_polarity(),
                        min: 0.0,
                        max: 255.0,
                        offset: ParameterValue::Absolute { value: 10.0 }, // Different offset
                        is_inverted: false,
                        is_snap: false,
                        merge_type: MergeStrategy::LTP,
                        scaled_by_intensity_masters: true,
                    }],
                },
                FixtureElement {
                    label: "Pixel 2".to_string(),
                    parameters: vec![ParameterMetadata {
                        dmx_slots: Default::default(),
                        functions: Vec::new(),
                        default_dmx: None,
                        highlight_dmx: None,
                        resolution: DmxValueResolution::Coarse,
                        attribute: Attribute::Intensity,
                        native_unit: Attribute::Intensity.native_unit(),
                        value_polarity: Attribute::Intensity.value_polarity(),
                        min: 0.0,
                        max: 255.0,
                        offset: ParameterValue::Absolute { value: 20.0 }, // Different offset
                        is_inverted: false,
                        is_snap: false,
                        merge_type: MergeStrategy::LTP,
                        scaled_by_intensity_masters: true,
                    }],
                },
                FixtureElement {
                    label: "Pixel 3".to_string(),
                    parameters: vec![ParameterMetadata {
                        dmx_slots: Default::default(),
                        functions: Vec::new(),
                        default_dmx: None,
                        highlight_dmx: None,
                        resolution: DmxValueResolution::Coarse,
                        attribute: Attribute::Intensity,
                        native_unit: Attribute::Intensity.native_unit(),
                        value_polarity: Attribute::Intensity.value_polarity(),
                        min: 0.0,
                        max: 255.0,
                        offset: ParameterValue::Absolute { value: 30.0 }, // Different offset
                        is_inverted: false,
                        is_snap: false,
                        merge_type: MergeStrategy::LTP,
                        scaled_by_intensity_masters: true,
                    }],
                },
            ],
            physical: None,
            placement: Default::default(),
            layout: None,
            library_asset_etag: None,
            rig_source: None,
        };

        // Create FixtureDataProviderExt and add fixture
        let mut data_provider = FixtureDataProviderExt::default();
        data_provider.inner.add(fixture).unwrap();

        // Insert the data provider as a resource
        world.insert_resource(data_provider);

        // Create undo context
        let ctx = UndoContext { world: &world };

        // Create command and get inverse
        let command = FixtureCommand::UpdateFixtureParameterOffset {
            id: 1,
            attribute: Attribute::Intensity,
            offset: ParameterValue::Absolute { value: 50.0 },
        };

        let inverse = command.inverse(&ctx).expect("Should create inverse");

        // Downcast to RestoreOffsetSnapshot to inspect
        let restore_cmd = inverse
            .as_any()
            .downcast_ref::<RestoreOffsetSnapshot>()
            .expect("Should be RestoreOffsetSnapshot");

        // Verify we captured offsets for all 3 elements
        assert_eq!(
            restore_cmd.0.offsets.len(),
            3,
            "Should capture offsets for all 3 elements"
        );

        // Verify each element has its own offset
        let offset_by_element: std::collections::HashMap<u32, ParameterValue> =
            restore_cmd.0.offsets.iter().cloned().collect();

        assert_eq!(
            offset_by_element.get(&1),
            Some(&ParameterValue::Absolute { value: 10.0 }),
            "Element 1 should have offset 10"
        );
        assert_eq!(
            offset_by_element.get(&2),
            Some(&ParameterValue::Absolute { value: 20.0 }),
            "Element 2 should have offset 20"
        );
        assert_eq!(
            offset_by_element.get(&3),
            Some(&ParameterValue::Absolute { value: 30.0 }),
            "Element 3 should have offset 30"
        );
    }

    #[test]
    fn test_update_fixture_patch_inverse_captures_routes() {
        let mut world = World::new();

        let fixture = create_test_fixture(1, 1);
        let fixture_uid = fixture.identifiers.uid;

        let mut data_provider = FixtureDataProviderExt::default();
        data_provider.inner.add(fixture).unwrap();
        world.insert_resource(data_provider);

        world.insert_resource(OutputRoutes {
            routes: vec![
                OutputRoute {
                    source: OutputSource::Fixture {
                        uids: vec![fixture_uid],
                        element: None,
                        param: None,
                    },
                    target: OutputTarget::Transport {
                        target: "sacn".to_string(),
                        universe: Some(DmxRange::single(1)),
                        address: Some(10),
                    },
                    priority: 0,
                    clone: false,
                },
                OutputRoute {
                    source: OutputSource::Fixture {
                        uids: vec![Uuid::new_v4()],
                        element: None,
                        param: None,
                    },
                    target: OutputTarget::Transport {
                        target: "udmx".to_string(),
                        universe: Some(DmxRange::single(2)),
                        address: Some(5),
                    },
                    priority: 0,
                    clone: false,
                },
            ],
        });

        let ctx = UndoContext { world: &world };

        let command = FixtureCommand::UpdateFixturePatch {
            id: 1,
            universe: 5,
            address: 100,
            transport: Some(OutputTransport::Sacn {
                mode: SacnDelivery::Multicast,
            }),
        };

        let inverse = command.inverse(&ctx).expect("Should create inverse");

        let restore_cmd = inverse
            .as_any()
            .downcast_ref::<RestoreFixtureRoutesSnapshot>()
            .expect("Should be RestoreFixtureRoutesSnapshot");

        assert_eq!(restore_cmd.0.output_routes.len(), 1);
    }

    #[test]
    fn test_dmx_route_inverse_captures_all_routes() {
        let mut world = World::new();

        let fixture = create_test_fixture(1, 1);
        let fixture_uid = fixture.identifiers.uid;

        let mut data_provider = FixtureDataProviderExt::default();
        data_provider.inner.add(fixture).unwrap();
        world.insert_resource(data_provider);

        world.insert_resource(InputRoutes {
            routes: vec![InputRoute {
                source: InputSource::Console {
                    universe: Some(DmxRange::single(1)),
                    address: Some(1),
                },
                target: InputTarget::Disabled,
                priority: 1,
                clone: false,
            }],
        });

        world.insert_resource(OutputRoutes {
            routes: vec![OutputRoute {
                source: OutputSource::Fixture {
                    uids: vec![fixture_uid],
                    element: None,
                    param: None,
                },
                target: OutputTarget::Transport {
                    target: "sacn".to_string(),
                    universe: Some(DmxRange::single(1)),
                    address: Some(10),
                },
                priority: 0,
                clone: false,
            }],
        });

        world.insert_resource(DisabledRoutes {
            routes: vec![DisabledRoute::Input {
                source: InputSource::Fixture {
                    uids: vec![fixture_uid],
                    element: None,
                    param: None,
                },
                priority: 0,
                clone: false,
            }],
        });

        let ctx = UndoContext { world: &world };

        let command = FixtureCommand::AddDmxRoute {
            source: RouteEndpoint::Console {
                universe: Some(DmxRange::single(1)),
                address: Some(1),
            },
            target: RouteEndpoint::Disabled,
            priority: 0,
            clone: false,
        };

        let inverse = command.inverse(&ctx).expect("Should create inverse");
        let restore_cmd = inverse
            .as_any()
            .downcast_ref::<RestoreDmxRoutesSnapshot>()
            .expect("Should be RestoreDmxRoutesSnapshot");

        assert_eq!(restore_cmd.0.input_routes.len(), 1);
        assert_eq!(restore_cmd.0.output_routes.len(), 1);
        assert_eq!(restore_cmd.0.disabled_routes.len(), 1);
    }

    #[test]
    fn test_remove_dmx_route_inverse_captures_all_routes() {
        let mut world = World::new();

        let fixture = create_test_fixture(1, 1);
        let fixture_uid = fixture.identifiers.uid;

        let mut data_provider = FixtureDataProviderExt::default();
        data_provider.inner.add(fixture).unwrap();
        world.insert_resource(data_provider);

        world.insert_resource(InputRoutes {
            routes: vec![InputRoute {
                source: InputSource::Console {
                    universe: Some(DmxRange::single(1)),
                    address: Some(1),
                },
                target: InputTarget::Disabled,
                priority: 1,
                clone: false,
            }],
        });

        world.insert_resource(OutputRoutes {
            routes: vec![OutputRoute {
                source: OutputSource::Fixture {
                    uids: vec![fixture_uid],
                    element: None,
                    param: None,
                },
                target: OutputTarget::Transport {
                    target: "sacn".to_string(),
                    universe: Some(DmxRange::single(1)),
                    address: Some(10),
                },
                priority: 0,
                clone: false,
            }],
        });

        world.insert_resource(DisabledRoutes {
            routes: vec![DisabledRoute::Input {
                source: InputSource::Fixture {
                    uids: vec![fixture_uid],
                    element: None,
                    param: None,
                },
                priority: 0,
                clone: false,
            }],
        });

        let ctx = UndoContext { world: &world };

        let command = FixtureCommand::RemoveDmxRoutes {
            source: None,
            target: None,
            priority: None,
            clone: None,
        };

        let inverse = command.inverse(&ctx).expect("Should create inverse");
        let restore_cmd = inverse
            .as_any()
            .downcast_ref::<RestoreDmxRoutesSnapshot>()
            .expect("Should be RestoreDmxRoutesSnapshot");

        assert_eq!(restore_cmd.0.input_routes.len(), 1);
        assert_eq!(restore_cmd.0.output_routes.len(), 1);
        assert_eq!(restore_cmd.0.disabled_routes.len(), 1);
    }
}
