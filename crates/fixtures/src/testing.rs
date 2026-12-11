// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Synthetic patched fixture worlds shared by benchmarks in dependent crates.

use bevy_ecs::prelude::World;
use moonshine_kind::Instance;
use nightfall::prelude::{FixtureRef, Identifiers};
use nightfall_dmx::prelude::{Attribute, DmxValueResolution, ParameterValue};
use nightfall_fixture_model::parameter::{MergeStrategy, ParameterMetadata};
use nightfall_io::OutputTransport;
use uuid::Uuid;

use crate::data_provider_ext::FixtureDataProviderExt;
use crate::fixture::{Fixture, FixtureElement};
use crate::library::virtual_dimmer::{link_virtual_dimmers, virtual_dimmer_parameter};
use crate::parameter::{Parameter, ParameterValues};
use crate::routes::{OutputDestination, ResolvedOutputDestinations};

/// Channels available to fixtures in one universe, leaving a partial fixture footprint unused.
const USABLE_CHANNELS_PER_UNIVERSE: u16 = 510;

/// Per-element attributes, modelled on a moving-head RGBW spot with 16-bit pan and tilt.
pub const BENCH_FIXTURE_PARAMETERS: &[(Attribute, DmxValueResolution)] = &[
    (Attribute::Intensity, DmxValueResolution::Coarse),
    (Attribute::Pan, DmxValueResolution::Fine),
    (Attribute::Tilt, DmxValueResolution::Fine),
    (Attribute::Red, DmxValueResolution::Coarse),
    (Attribute::Green, DmxValueResolution::Coarse),
    (Attribute::Blue, DmxValueResolution::Coarse),
    (Attribute::White, DmxValueResolution::Coarse),
    (Attribute::StrobeShutter, DmxValueResolution::Coarse),
];

/// Per-element color attributes of an RGBW LED fixture dimmed by a built-in virtual dimmer.
const BENCH_VIRTUAL_DIMMER_COLORS: &[Attribute] = &[
    Attribute::Red,
    Attribute::Green,
    Attribute::Blue,
    Attribute::White,
];

/// One patched parameter spawned by [`patch_bench_fixtures`].
#[derive(Clone, Debug)]
pub struct BenchParameter {
    /// Fixture element owning the parameter.
    pub fixture_ref: FixtureRef,
    /// Attribute the parameter controls.
    pub attribute: Attribute,
    /// Spawned parameter entity.
    pub instance: Instance<Parameter>,
}

/// Patches `fixture_count` single-element fixtures with fixture IDs `1..=fixture_count`.
///
/// Each fixture gets one parameter entity per [`BENCH_FIXTURE_PARAMETERS`] entry, registered in
/// [`FixtureDataProviderExt`] (inserted when missing) and given a resolved output destination
/// on `transport`. Fixtures are packed contiguously from address 1 of universe 1, spilling into
/// the next universe when a fixture no longer fits.
pub fn patch_bench_fixtures(
    world: &mut World,
    fixture_count: usize,
    transport: &OutputTransport,
) -> Vec<BenchParameter> {
    patch_bench_fixtures_with_profile(world, fixture_count, transport, BENCH_FIXTURE_PARAMETERS)
}

/// Patches fixtures like [`patch_bench_fixtures`], with one parameter per `profile` entry.
pub fn patch_bench_fixtures_with_profile(
    world: &mut World,
    fixture_count: usize,
    transport: &OutputTransport,
    profile: &[(Attribute, DmxValueResolution)],
) -> Vec<BenchParameter> {
    let parameters: Vec<ParameterMetadata> = profile
        .iter()
        .map(|(attribute, resolution)| bench_parameter_metadata(attribute.clone(), *resolution))
        .collect();
    patch_bench_fixtures_with_parameters(world, fixture_count, transport, &parameters)
}

/// Patches fixtures like [`patch_bench_fixtures`], each an RGBW LED element dimmed by the
/// built-in virtual dimmer, so every frame the console applies its relations to the colors.
pub fn patch_bench_virtual_dimmer_fixtures(
    world: &mut World,
    fixture_count: usize,
    transport: &OutputTransport,
) -> Vec<BenchParameter> {
    let parameters: Vec<ParameterMetadata> = std::iter::once(virtual_dimmer_parameter())
        .chain(BENCH_VIRTUAL_DIMMER_COLORS.iter().map(|attribute| {
            bench_parameter_metadata(attribute.clone(), DmxValueResolution::Coarse)
        }))
        .collect();
    patch_bench_fixtures_with_parameters(world, fixture_count, transport, &parameters)
}

/// Patches `fixture_count` single-element fixtures whose element has `parameters`, linking any
/// virtual dimmer to its colors. Virtual parameters get no output destination.
fn patch_bench_fixtures_with_parameters(
    world: &mut World,
    fixture_count: usize,
    transport: &OutputTransport,
    parameters: &[ParameterMetadata],
) -> Vec<BenchParameter> {
    world.init_resource::<FixtureDataProviderExt>();
    let footprint = bench_fixture_footprint(parameters);
    let fixtures_per_universe = USABLE_CHANNELS_PER_UNIVERSE / footprint;
    let mut patched = Vec::with_capacity(fixture_count * parameters.len());

    for fixture_index in 0..fixture_count {
        let mut fixture = bench_fixture(fixture_index, parameters);
        link_virtual_dimmers(&mut fixture);
        let fixture_ref = FixtureRef {
            fixture_uid: fixture.identifiers.uid,
            index: Some(1),
        };
        let universe = (fixture_index as u16 / fixtures_per_universe) + 1;
        let mut address = (fixture_index as u16 % fixtures_per_universe) * footprint + 1;
        let first_parameter = patched.len();

        for (parameter_index, metadata) in fixture.elements[0].parameters.iter().enumerate() {
            let destinations = if metadata.is_virtual() {
                Vec::new()
            } else {
                let byte_count = metadata.resolution as u16 / 8;
                let addresses = (address..address + byte_count).collect();
                address += byte_count;
                vec![OutputDestination {
                    transport: transport.clone(),
                    universe,
                    addresses,
                }]
            };

            let entity = world
                .spawn((
                    Parameter {
                        metadata: metadata.clone(),
                        values: ParameterValues {
                            current_value: ((fixture_index + parameter_index) % 256) as f32,
                            ..Default::default()
                        },
                    },
                    ResolvedOutputDestinations { destinations },
                ))
                .id();
            patched.push(BenchParameter {
                fixture_ref: fixture_ref.clone(),
                attribute: metadata.attribute.clone(),
                // SAFETY: the entity was spawned with a `Parameter` component above.
                instance: unsafe { Instance::from_entity_unchecked(entity) },
            });
        }

        let mut data_provider = world.resource_mut::<FixtureDataProviderExt>();
        let _ = data_provider.inner.add(fixture);
        for parameter in &patched[first_parameter..] {
            data_provider.add_parameter(
                parameter.fixture_ref.clone(),
                parameter.attribute.clone(),
                parameter.instance,
            );
        }
    }

    patched
}

/// Returns the number of universes [`patch_bench_fixtures`] uses for `fixture_count` fixtures.
pub fn bench_universe_count(fixture_count: usize) -> usize {
    let footprint = BENCH_FIXTURE_PARAMETERS
        .iter()
        .map(|(_, resolution)| *resolution as u16 / 8)
        .sum::<u16>();
    let fixtures_per_universe = (USABLE_CHANNELS_PER_UNIVERSE / footprint) as usize;
    fixture_count.div_ceil(fixtures_per_universe)
}

/// Returns the number of DMX channels one fixture with `parameters` occupies, leaving out
/// virtual parameters.
fn bench_fixture_footprint(parameters: &[ParameterMetadata]) -> u16 {
    parameters
        .iter()
        .filter(|parameter| !parameter.is_virtual())
        .map(|parameter| parameter.resolution as u16 / 8)
        .sum()
}

/// Builds the single-element fixture definition registered for `fixture_index`.
fn bench_fixture(fixture_index: usize, parameters: &[ParameterMetadata]) -> Fixture {
    Fixture {
        identifiers: Identifiers {
            id: fixture_index as u32 + 1,
            uid: Uuid::from_u128(fixture_index as u128 + 1),
            label: format!("bench fixture {}", fixture_index + 1),
        },
        make: "bench".to_owned(),
        model: "bench spot".to_owned(),
        elements: vec![FixtureElement {
            label: "element 1".to_owned(),
            parameters: parameters.to_vec(),
        }],
        ..Default::default()
    }
}

/// Builds LTP parameter metadata for one attribute at the given DMX resolution.
fn bench_parameter_metadata(
    attribute: Attribute,
    resolution: DmxValueResolution,
) -> ParameterMetadata {
    ParameterMetadata {
        dmx_slots: Default::default(),
        functions: Vec::new(),
        default_dmx: None,
        highlight_dmx: None,
        resolution,
        native_unit: attribute.native_unit(),
        value_polarity: attribute.value_polarity(),
        attribute,
        min: 0.0,
        max: 255.0,
        offset: ParameterValue::Absolute { value: 0.0 },
        is_inverted: false,
        is_snap: false,
        merge_type: MergeStrategy::LTP,
        scaled_by_intensity_masters: false,
    }
}
