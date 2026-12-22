// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::borrow::Cow;

use bevy_ecs::prelude::Commands;
use nightfall::prelude::*;
use nightfall_fixtures::library::instantiate::add_fixture_parameters;
use nightfall_fixtures::prelude::*;
#[cfg(feature = "midi")]
use nightfall_input_midi::prelude::*;
#[cfg(feature = "osc")]
use nightfall_input_osc::prelude::*;

use super::{ShowfileContribution, ShowfileLoadContributor, ShowfileSaveContributor};
use crate::{RoutesSnapshot, SavedFixtureGeometry, ShowfileLoadDomain, ShowfileLoadPhase};

/// Fixture patch state used as owned save output or borrowed load input.
pub(crate) struct FixturesPatchSnapshot<'a> {
    pub(super) fixtures: Cow<'a, [Fixture]>,
    pub(super) fixture_geometries: Cow<'a, [SavedFixtureGeometry]>,
    pub(super) color_path_defaults: Cow<'a, [ColorPathDefault]>,
    pub(super) routes: Cow<'a, RoutesSnapshot>,
    #[cfg(feature = "midi")]
    pub(super) midi_mappings: Cow<'a, [MidiMapping]>,
    #[cfg(feature = "midi")]
    pub(super) midi_devices: Cow<'a, [MidiDeviceSetting]>,
    #[cfg(feature = "osc")]
    pub(super) osc_mappings: Cow<'a, [OscMapping]>,
}

/// Save contributor for fixture patch data and input/output routes.
pub(crate) struct FixturesPatchSaveContributor<'a> {
    fixture_data_provider: &'a FixtureDataProviderExt,
    show_geometries: Option<&'a ShowFixtureGeometries>,
    library_geometries: Option<&'a GeometryProviderResource>,
    input_routes: &'a InputRoutes,
    output_routes: &'a OutputRoutes,
    disabled_routes: &'a DisabledRoutes,
    #[cfg(feature = "midi")]
    midi_mappings: &'a MidiMappings,
    #[cfg(feature = "osc")]
    osc_mappings: &'a OscMappings,
}

impl<'a> FixturesPatchSaveContributor<'a> {
    /// Build a contributor that snapshots fixtures, DMX routes, and IO mappings.
    pub(crate) fn new(
        fixture_data_provider: &'a FixtureDataProviderExt,
        show_geometries: Option<&'a ShowFixtureGeometries>,
        library_geometries: Option<&'a GeometryProviderResource>,
        input_routes: &'a InputRoutes,
        output_routes: &'a OutputRoutes,
        disabled_routes: &'a DisabledRoutes,
        #[cfg(feature = "midi")] midi_mappings: &'a MidiMappings,
        #[cfg(feature = "osc")] osc_mappings: &'a OscMappings,
    ) -> Self {
        Self {
            fixture_data_provider,
            show_geometries,
            library_geometries,
            input_routes,
            output_routes,
            disabled_routes,
            #[cfg(feature = "midi")]
            midi_mappings,
            #[cfg(feature = "osc")]
            osc_mappings,
        }
    }
}

impl FixturesPatchSaveContributor<'_> {
    /// Lists one geometry per fixture type in `fixtures`, in order of first use: the one the
    /// show already saved, or else the library's. Types with no geometry are left out.
    fn geometries_to_save(&self, fixtures: &[Fixture]) -> Vec<SavedFixtureGeometry> {
        let empty = ShowFixtureGeometries::default();
        let show_geometries = self.show_geometries.unwrap_or(&empty);
        let mut seen = std::collections::HashSet::new();
        fixtures
            .iter()
            .filter(|fixture| seen.insert(FixtureTypeKey::of(fixture)))
            .filter_map(|fixture| {
                let geometry =
                    show_geometries.geometry_to_save(fixture, self.library_geometries)?;
                Some(SavedFixtureGeometry {
                    fixture_type: FixtureTypeKey::of(fixture),
                    geometry,
                })
            })
            .collect()
    }
}

impl ShowfileSaveContributor for FixturesPatchSaveContributor<'_> {
    /// Copy fixture patch state into the stable showfile fixture and route fields.
    fn save_contribution(&self) -> ShowfileContribution<'static> {
        let mut fixtures: Vec<_> = self
            .fixture_data_provider
            .inner
            .iter()
            .map(|entry| (*entry.value()).clone())
            .collect();
        fixtures.sort_by_key(|a| a.identifiers.id);
        let fixture_geometries = self.geometries_to_save(&fixtures);

        ShowfileContribution::FixturesPatch(FixturesPatchSnapshot {
            fixtures: Cow::Owned(fixtures),
            fixture_geometries: Cow::Owned(fixture_geometries),
            color_path_defaults: Cow::Owned(Vec::new()),
            routes: Cow::Owned(RoutesSnapshot {
                input: self.input_routes.routes.clone(),
                output: self.output_routes.routes.clone(),
                disabled: self.disabled_routes.routes.clone(),
            }),
            #[cfg(feature = "midi")]
            midi_mappings: Cow::Owned(self.midi_mappings.mappings().to_vec()),
            #[cfg(feature = "midi")]
            midi_devices: Cow::Owned(self.midi_mappings.devices().settings().to_vec()),
            #[cfg(feature = "osc")]
            osc_mappings: Cow::Owned(self.osc_mappings.mappings().to_vec()),
        })
    }
}

/// Load contributor for fixture patch data and input/output routes.
pub(crate) struct FixturesPatchLoadContributor<'a> {
    fixture_data_provider: &'a mut FixtureDataProviderExt,
    show_geometries: Option<&'a mut ShowFixtureGeometries>,
    input_routes: &'a mut InputRoutes,
    output_routes: &'a mut OutputRoutes,
    disabled_routes: &'a mut DisabledRoutes,
    #[cfg(feature = "midi")]
    midi_mappings: &'a mut MidiMappings,
    #[cfg(feature = "osc")]
    osc_mappings: &'a mut OscMappings,
}

impl<'a> FixturesPatchLoadContributor<'a> {
    /// Build a contributor that restores fixtures, DMX routes, and IO mappings.
    pub(crate) fn new(
        fixture_data_provider: &'a mut FixtureDataProviderExt,
        show_geometries: Option<&'a mut ShowFixtureGeometries>,
        input_routes: &'a mut InputRoutes,
        output_routes: &'a mut OutputRoutes,
        disabled_routes: &'a mut DisabledRoutes,
        #[cfg(feature = "midi")] midi_mappings: &'a mut MidiMappings,
        #[cfg(feature = "osc")] osc_mappings: &'a mut OscMappings,
    ) -> Self {
        Self {
            fixture_data_provider,
            show_geometries,
            input_routes,
            output_routes,
            disabled_routes,
            #[cfg(feature = "midi")]
            midi_mappings,
            #[cfg(feature = "osc")]
            osc_mappings,
        }
    }

    /// Spawn runtime parameter entities for all fixture elements in a loaded snapshot.
    fn materialize_fixture_parameters(
        &mut self,
        contribution: &FixturesPatchSnapshot<'_>,
        commands: &mut Commands,
    ) {
        for fixture in contribution.fixtures.iter() {
            add_fixture_parameters(commands, self.fixture_data_provider, fixture);
        }
    }
}

impl ShowfileLoadContributor for FixturesPatchLoadContributor<'_> {
    /// Register fixtures and routes as the fixture patch load domain.
    fn domain(&self) -> ShowfileLoadDomain {
        ShowfileLoadDomain::FixturesPatch
    }

    /// Apply fixture patch work during import and materialization phases.
    fn contribute_load(
        &mut self,
        phase: ShowfileLoadPhase,
        contribution: &ShowfileContribution<'_>,
        commands: &mut Commands,
    ) -> Result<(), String> {
        let ShowfileContribution::FixturesPatch(contribution) = contribution else {
            return Err(
                "fixtures patch contributor received an incompatible showfile domain".to_string(),
            );
        };

        match phase {
            ShowfileLoadPhase::ImportDefs => {
                for fixture in contribution.fixtures.iter() {
                    if let Err(error) = self.fixture_data_provider.inner.add(fixture.clone()) {
                        tracing::warn!("Failed to load fixture from showfile: {}", error);
                    }
                }

                if let Some(show_geometries) = self.show_geometries.as_deref_mut() {
                    show_geometries.replace(
                        contribution
                            .fixture_geometries
                            .iter()
                            .map(|saved| (saved.fixture_type.clone(), saved.geometry.clone())),
                    );
                }
                self.input_routes.routes = contribution.routes.input.clone();
                self.output_routes.routes = contribution.routes.output.clone();
                self.disabled_routes.routes = contribution.routes.disabled.clone();
                let fixtures = &self.fixture_data_provider.inner;
                if retain_route_fixtures(
                    self.input_routes,
                    self.output_routes,
                    self.disabled_routes,
                    |uid| fixtures.get(*uid).is_ok(),
                ) {
                    tracing::info!("Removed DMX routes to fixtures missing from the showfile");
                }
                self.fixture_data_provider
                    .replace_color_path_defaults(contribution.color_path_defaults.to_vec());
                #[cfg(feature = "midi")]
                {
                    self.midi_mappings
                        .set_mappings(contribution.midi_mappings.to_vec());
                    self.midi_mappings.set_devices(MidiDeviceRegistry::new(
                        contribution.midi_devices.iter().cloned(),
                    ));
                }
                #[cfg(feature = "osc")]
                self.osc_mappings
                    .set_mappings(contribution.osc_mappings.to_vec());
            }
            ShowfileLoadPhase::ResolveLinks => {}
            ShowfileLoadPhase::MaterializeRuntime => {
                self.materialize_fixture_parameters(contribution, commands);
            }
        }

        Ok(())
    }
}
