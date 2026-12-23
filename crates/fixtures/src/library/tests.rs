// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Tests of creating and updating fixtures from library templates.

use std::collections::HashSet;

use bevy_ecs::prelude::*;
use bevy_ecs::world::CommandQueue;
use nightfall_dmx::DmxValueResolution;
use nightfall_dmx::prelude::{Attribute, ParameterValue};
use nightfall_engine::prelude::CommandError;
use nightfall_fixture_model::prelude::ParameterMetadata;

use super::commands::{LibraryFixtureInstance, LibraryFixtureModeUpdate};
use super::instantiate::{
    LibraryFixtureRequest, LibraryFixtureTemplate, create_library_fixtures, update_library_fixtures,
};
use crate::prelude::{Fixture, FixtureDataProviderExt, FixtureElement, Parameter};

/// Library revision the test template records on the fixtures it creates.
const TEMPLATE_ETAG: &str = "builtin:generic-moving-head-spot-16ch:v1";

/// Builds a small moving-head library template: one head with fine pan and tilt and a dimmer.
fn moving_head_template() -> Result<LibraryFixtureTemplate, CommandError> {
    let parameter = |attribute: Attribute, resolution: DmxValueResolution| ParameterMetadata {
        attribute,
        resolution,
        max: resolution.dmx_max() as f32,
        ..Default::default()
    };
    Ok(LibraryFixtureTemplate {
        fixture: Fixture {
            make: "Generic".to_string(),
            model: "Moving Head Spot 16ch".to_string(),
            mode: "Spot".to_string(),
            elements: vec![FixtureElement {
                label: "Head".to_string(),
                parameters: vec![
                    parameter(Attribute::Pan, DmxValueResolution::Fine),
                    parameter(Attribute::Tilt, DmxValueResolution::Fine),
                    parameter(Attribute::Intensity, DmxValueResolution::Coarse),
                ],
            }],
            ..Default::default()
        },
        asset_etag: TEMPLATE_ETAG.to_string(),
    })
}

/// Runs one library fixture creation against a standalone store and applies its spawns.
///
/// Returns the error, if any, and how many times the template was resolved.
fn create_in_world(
    world: &mut World,
    fixtures: &mut FixtureDataProviderExt,
    request: &LibraryFixtureRequest<'_>,
) -> (Result<(), CommandError>, usize) {
    let mut queue = CommandQueue::default();
    let mut resolutions = 0;
    let result = {
        let mut commands = Commands::new(&mut queue, world);
        create_library_fixtures(
            &mut commands,
            fixtures,
            |_| None,
            request,
            || {
                resolutions += 1;
                moving_head_template()
            },
        )
        .map(drop)
    };
    queue.apply(world);
    (result, resolutions)
}

/// Builds a creation request for the given IDs, labelling each one after its ID.
fn batch_request(ids: &[u32]) -> LibraryFixtureRequest<'static> {
    LibraryFixtureRequest {
        instances: ids
            .iter()
            .map(|id| LibraryFixtureInstance {
                id: *id,
                label: Some(format!("Spot {id}")),
            })
            .collect(),
        update_existing_ids: &[],
    }
}

/// Verifies creation stores the labelled fixture and spawns one parameter per metadata entry.
#[test]
fn create_library_fixture_stores_fixture_and_spawns_parameters() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    create_in_world(
        &mut world,
        &mut fixtures,
        &LibraryFixtureRequest::single(42, Some("Spot A"), &[], false),
    )
    .0
    .expect("creation should succeed");

    let stored = fixtures
        .inner
        .from_id(42)
        .expect("fixture should be stored")
        .clone();
    assert_eq!(stored.identifiers.label, "Spot A");
    assert_eq!(
        stored.library_asset_etag.as_deref(),
        Some("builtin:generic-moving-head-spot-16ch:v1")
    );
    let expected = stored
        .elements
        .iter()
        .map(|element| element.parameters.len())
        .sum::<usize>();
    let parameters = fixtures.parameter_entities_for_fixture(stored.identifiers.uid);
    assert_eq!(parameters.len(), expected);
    assert!(
        parameters
            .iter()
            .all(|parameter| world.get::<Parameter>(parameter.entity()).is_some()),
        "every indexed parameter should exist as a spawned entity"
    );
}

/// Verifies a fixture ID collision fails without mutating stored state.
#[test]
fn create_library_fixture_rejects_used_id() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    let request = LibraryFixtureRequest::single(5, None, &[], false);
    create_in_world(&mut world, &mut fixtures, &request)
        .0
        .expect("first creation should succeed");

    let error = create_in_world(&mut world, &mut fixtures, &request)
        .0
        .expect_err("duplicate ID should be rejected");
    assert_eq!(error.code, "fixture_library.fixture_id_in_use");
    assert_eq!(fixtures.inner.iter().count(), 1);
}

/// Verifies a batch resolves its template once and stores every instance with its own
/// ID, UID, label and parameter entities.
#[test]
fn create_library_fixtures_stores_every_instance_from_one_template() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    let (result, resolutions) =
        create_in_world(&mut world, &mut fixtures, &batch_request(&[10, 11, 12]));
    result.expect("batch creation should succeed");

    assert_eq!(resolutions, 1);
    let stored = [10, 11, 12].map(|id| {
        fixtures
            .inner
            .from_id(id)
            .expect("batch instance should be stored")
            .clone()
    });
    let uids = stored
        .iter()
        .map(|fixture| fixture.identifiers.uid)
        .collect::<HashSet<_>>();
    assert_eq!(uids.len(), 3);
    for fixture in &stored {
        assert_eq!(
            fixture.identifiers.label,
            format!("Spot {}", fixture.identifiers.id)
        );
        let expected = fixture
            .elements
            .iter()
            .map(|element| element.parameters.len())
            .sum::<usize>();
        assert_eq!(
            fixtures
                .parameter_entities_for_fixture(fixture.identifiers.uid)
                .len(),
            expected
        );
    }
}

/// Verifies a batch containing one occupied ID stores none of its instances and never
/// resolves the template.
#[test]
fn create_library_fixtures_with_used_id_is_atomic() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    create_in_world(&mut world, &mut fixtures, &batch_request(&[11]))
        .0
        .expect("first creation should succeed");

    let (result, resolutions) =
        create_in_world(&mut world, &mut fixtures, &batch_request(&[10, 11]));

    assert_eq!(
        result.expect_err("occupied ID should be rejected").code,
        "fixture_library.fixture_id_in_use"
    );
    assert_eq!(resolutions, 0);
    assert!(fixtures.inner.from_id(10).is_err());
}

/// Verifies repeated IDs within one batch are rejected before anything is stored.
#[test]
fn create_library_fixtures_rejects_repeated_ids() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    let (result, _) = create_in_world(&mut world, &mut fixtures, &batch_request(&[10, 10]));

    assert_eq!(
        result.expect_err("repeated ID should be rejected").code,
        "fixture_library.duplicate_fixture_id"
    );
    assert_eq!(fixtures.inner.iter().count(), 0);
}

/// Verifies an empty batch is rejected rather than reported as a no-op success.
#[test]
fn create_library_fixtures_rejects_empty_request() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    let (result, resolutions) = create_in_world(&mut world, &mut fixtures, &batch_request(&[]));

    assert_eq!(
        result.expect_err("empty request should be rejected").code,
        "fixture_library.no_fixtures"
    );
    assert_eq!(resolutions, 0);
}

/// Runs one revision update against a standalone store and applies its spawns.
///
/// The template resolves to the moving-head built-in under `revision`, whatever mode is
/// asked for. Returns the error, if any, and the modes resolved, in order.
fn update_in_world(
    world: &mut World,
    fixtures: &mut FixtureDataProviderExt,
    updates: &[LibraryFixtureModeUpdate],
    revision: &str,
) -> (Result<(), CommandError>, Vec<String>) {
    let mut queue = CommandQueue::default();
    let mut resolved = Vec::new();
    let result = {
        let mut commands = Commands::new(&mut queue, world);
        update_library_fixtures(
            &mut commands,
            fixtures,
            |_| None,
            updates,
            |mode| {
                resolved.push(mode.to_string());
                let mut template = moving_head_template()?;
                template.asset_etag = revision.to_string();
                Ok(template)
            },
        )
        .map(drop)
    };
    queue.apply(world);
    (result, resolved)
}

/// Builds revision updates that rebuild each fixture from the named mode.
fn mode_updates(updates: &[(u32, &str)]) -> Vec<LibraryFixtureModeUpdate> {
    updates
        .iter()
        .map(|(id, mode)| LibraryFixtureModeUpdate {
            id: *id,
            mode: (*mode).to_string(),
        })
        .collect()
}

/// Verifies a revision update keeps each fixture's identity and placement, records the
/// new revision, and resolves each distinct mode once.
#[test]
fn update_library_fixtures_keeps_identity_and_resolves_each_mode_once() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    create_in_world(&mut world, &mut fixtures, &batch_request(&[10, 11, 12]))
        .0
        .expect("creation should succeed");
    let before = fixtures.inner.from_id(10).unwrap().clone();

    let (result, resolved) = update_in_world(
        &mut world,
        &mut fixtures,
        &mode_updates(&[(10, "Spot"), (11, "Spot"), (12, "Spot")]),
        "revision-2",
    );

    result.expect("update should succeed");
    assert_eq!(resolved, vec!["Spot".to_string()]);
    let after = fixtures.inner.from_id(10).unwrap().clone();
    assert_eq!(after.identifiers, before.identifiers);
    assert_eq!(after.placement, before.placement);
    assert_eq!(after.library_asset_etag.as_deref(), Some("revision-2"));
}

/// Verifies a revision update keeps the output offsets set on each fixture, since they
/// calibrate the physical unit rather than describe its type.
#[test]
fn update_library_fixtures_keeps_output_offsets() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    create_in_world(&mut world, &mut fixtures, &batch_request(&[10]))
        .0
        .expect("creation should succeed");
    let mut calibrated = fixtures.inner.from_id(10).unwrap().clone();
    let offset = ParameterValue::Absolute { value: 12.0 };
    calibrated.elements[0].parameters[0].offset = offset;
    let attribute = calibrated.elements[0].parameters[0].attribute.clone();
    fixtures.inner.add(calibrated).unwrap();

    let (result, _) = update_in_world(
        &mut world,
        &mut fixtures,
        &mode_updates(&[(10, "Spot")]),
        "revision-2",
    );

    result.expect("update should succeed");
    let updated = fixtures.inner.from_id(10).unwrap().clone();
    let parameter = updated.elements[0]
        .parameters
        .iter()
        .find(|parameter| parameter.attribute == attribute)
        .unwrap();
    assert_eq!(parameter.offset, offset);
}

/// Verifies an update can move some fixtures of a mode to a new revision while the others
/// keep their own, since a show may hold several revisions of one mode.
#[test]
fn update_library_fixtures_can_leave_a_mode_on_two_revisions() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    create_in_world(&mut world, &mut fixtures, &batch_request(&[10, 11]))
        .0
        .expect("creation should succeed");

    let (result, _) = update_in_world(
        &mut world,
        &mut fixtures,
        &mode_updates(&[(10, "Spot")]),
        "revision-2",
    );

    result.expect("partial update should succeed");
    let revision = |id| {
        fixtures
            .inner
            .from_id(id)
            .unwrap()
            .library_asset_etag
            .clone()
    };
    assert_eq!(revision(10).as_deref(), Some("revision-2"));
    assert_eq!(
        revision(11).as_deref(),
        Some("builtin:generic-moving-head-spot-16ch:v1")
    );
}

/// Verifies an update refuses to rebuild a fixture from another make or model's revision and
/// leaves the fixture as it was.
#[test]
fn update_library_fixtures_rejects_another_model() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    create_in_world(&mut world, &mut fixtures, &batch_request(&[10]))
        .0
        .expect("creation should succeed");

    let mut queue = CommandQueue::default();
    let result = update_library_fixtures(
        &mut Commands::new(&mut queue, &world),
        &mut fixtures,
        |_| None,
        &mode_updates(&[(10, "Spot")]),
        |_| {
            let mut template = moving_head_template()?;
            template.fixture.model = "Other Model".to_string();
            template.asset_etag = "revision-2".to_string();
            Ok(template)
        },
    );

    assert_eq!(
        result.expect_err("another model should be rejected").code,
        "fixture_library.different_model"
    );
    assert_eq!(
        fixtures
            .inner
            .from_id(10)
            .unwrap()
            .library_asset_etag
            .as_deref(),
        Some("builtin:generic-moving-head-spot-16ch:v1")
    );
}

/// Verifies a missing update target is rejected before any mode is resolved.
#[test]
fn update_library_fixtures_rejects_missing_fixture() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    let (result, resolved) = update_in_world(
        &mut world,
        &mut fixtures,
        &mode_updates(&[(404, "Spot")]),
        "revision-2",
    );

    assert_eq!(
        result.expect_err("missing fixture should be rejected").code,
        "fixture_library.fixture_not_found"
    );
    assert!(resolved.is_empty());
}
