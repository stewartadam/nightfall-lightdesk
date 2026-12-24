// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Tests for the sequence editor's lookahead state.

use std::collections::{HashMap, HashSet};

use bevy_app::{App, Update};
use moonshine_kind::Instance;
use nightfall::prelude::{FixtureRef, Identifiers, SelectionExpr, SpatialSelection, ValueSource};
use nightfall_dmx::prelude::{Attribute, ParameterValue};
use nightfall_fixture_model::prelude::*;
use nightfall_fixtures::prelude::{Fixture, FixtureElement, ParameterValues};

use super::*;

/// State under test, kept in the world between refreshes.
#[derive(Resource, Default)]
struct States {
    states: SequenceLookaheadStates,
    /// Whether the last refresh changed the state.
    updated: bool,
}

/// Refreshes the state under test.
fn refresh_states(mut states: ResMut<States>, inputs: SequenceLookaheadInputs) {
    states.updated = states.states.refresh(&inputs);
}

/// Builds an app holding one fixture with intensity and pan, and returns the fixture.
fn app_with_fixture() -> (App, FixtureRef) {
    let mut app = App::new();
    app.init_resource::<DataProvider<Group>>();
    app.init_resource::<DataProvider<Cue>>();
    app.init_resource::<DataProvider<Sequence>>();
    app.init_resource::<FixtureDataProviderExt>();
    app.init_resource::<States>();
    app.add_systems(Update, refresh_states);

    let fixture_ref = FixtureRef {
        fixture_uid: Uuid::new_v4(),
        index: Some(1),
    };
    let parameters = [Attribute::Intensity, Attribute::Pan].map(|attribute| {
        let metadata = ParameterMetadata {
            attribute,
            ..Default::default()
        };
        let entity = app
            .world_mut()
            .spawn(Parameter {
                metadata: metadata.clone(),
                values: ParameterValues::default(),
            })
            .id();
        // SAFETY: The entity was just spawned with a `Parameter` component.
        let instance = unsafe { Instance::<Parameter>::from_entity_unchecked(entity) };
        (metadata, instance)
    });
    let mut fixtures = app.world_mut().resource_mut::<FixtureDataProviderExt>();
    fixtures
        .inner
        .add(Fixture {
            identifiers: Identifiers {
                id: 1,
                uid: fixture_ref.fixture_uid,
                label: "fixture".to_owned(),
            },
            elements: vec![FixtureElement {
                label: "main".to_owned(),
                parameters: parameters.iter().map(|(meta, _)| meta.clone()).collect(),
            }],
            ..Default::default()
        })
        .expect("test fixture should be stored");
    for (metadata, instance) in parameters {
        fixtures.add_parameter(fixture_ref.clone(), metadata.attribute, instance);
    }
    (app, fixture_ref)
}

/// Builds a cue asserting one value on the fixture.
fn cue(
    id: u32,
    fixture: &FixtureRef,
    attribute: Attribute,
    value: f32,
    lookahead: Option<bool>,
) -> Cue {
    Cue {
        identifiers: Identifiers {
            id,
            uid: Uuid::from_u128(u128::from(id)),
            label: format!("cue {id}"),
        },
        lookahead,
        instructions: vec![BoundAssertionSet {
            selection: SpatialSelection::identity(SelectionExpr::Resolved(vec![fixture.clone()])),
            assertions: AssertionSet {
                values: HashMap::from([(
                    attribute,
                    ValueSource::Inline(ParameterValue::Absolute { value }),
                )]),
                ..Default::default()
            },
        }],
        ..Default::default()
    }
}

/// Stores cues in the world, replacing those with the same UID.
fn store_cues(app: &mut App, cues: impl IntoIterator<Item = Cue>) {
    app.world_mut()
        .resource_mut::<DataProvider<Cue>>()
        .extend(cues);
}

/// Stores a sequence stepping through the cues with these IDs and returns its UID.
fn store_sequence(app: &mut App, id: u32, cue_ids: &[u32]) -> Uuid {
    let uid = Uuid::from_u128(1000 + u128::from(id));
    app.world_mut()
        .resource_mut::<DataProvider<Sequence>>()
        .add(Sequence {
            identifiers: Identifiers {
                id,
                uid,
                label: format!("sequence {id}"),
            },
            steps: cue_ids
                .iter()
                .map(|id| Uuid::from_u128(u128::from(*id)).into())
                .collect(),
            ..Default::default()
        })
        .expect("test sequence should be stored");
    uid
}

/// Refreshes the state as the engine does each frame and returns whether it changed.
fn refresh(app: &mut App) -> bool {
    app.update();
    app.world().resource::<States>().updated
}

/// Returns the lookahead flag and source cue IDs of each cue row of a sequence.
fn cue_rows_of(app: &App, sequence_uid: Uuid) -> Vec<(bool, Vec<u32>)> {
    app.world().resource::<States>().states.states[&sequence_uid]
        .rows
        .iter()
        .filter(|row| row.part_id.is_none())
        .map(|row| (row.lookahead_enabled, row.source_cue_ids.clone()))
        .collect()
}

/// A dark cue before a lookahead cue lists that cue as its source, and an edit that lights the
/// fixture in between removes it. Changes that leave the state as it was report no update.
#[test]
fn cue_edits_update_the_source_cues() {
    let (mut app, fixture) = app_with_fixture();
    store_cues(
        &mut app,
        [
            cue(1, &fixture, Attribute::Intensity, 0.0, None),
            cue(2, &fixture, Attribute::Intensity, 0.0, None),
            cue(3, &fixture, Attribute::Pan, 45.0, Some(true)),
        ],
    );
    let sequence = store_sequence(&mut app, 1, &[1, 2, 3]);

    assert!(refresh(&mut app));
    assert_eq!(
        cue_rows_of(&app, sequence),
        vec![(false, vec![3]), (false, vec![3]), (true, vec![])]
    );

    store_cues(
        &mut app,
        [cue(2, &fixture, Attribute::Intensity, 255.0, None)],
    );
    assert!(refresh(&mut app));
    assert_eq!(
        cue_rows_of(&app, sequence),
        vec![(false, vec![]), (false, vec![3]), (true, vec![])]
    );

    store_cues(
        &mut app,
        [cue(2, &fixture, Attribute::Intensity, 200.0, None)],
    );
    assert!(!refresh(&mut app));

    app.world_mut()
        .resource_mut::<DataProvider<Sequence>>()
        .remove(&sequence)
        .expect("sequence should be stored");
    assert!(refresh(&mut app));
    assert!(
        app.world()
            .resource::<States>()
            .states
            .messages()
            .is_empty()
    );
}

/// A cue edit materializes only the edited cue, and cues of sequences without lookahead are never
/// materialized.
#[test]
fn cue_edits_materialize_only_the_edited_cue() {
    let (mut app, fixture) = app_with_fixture();
    store_cues(
        &mut app,
        [
            cue(1, &fixture, Attribute::Intensity, 0.0, None),
            cue(2, &fixture, Attribute::Pan, 45.0, Some(true)),
            cue(3, &fixture, Attribute::Pan, 45.0, None),
        ],
    );
    store_sequence(&mut app, 1, &[1, 2]);
    store_sequence(&mut app, 2, &[3]);
    refresh(&mut app);

    let [edited, kept, unused] = [1, 2, 3].map(Uuid::from_u128);
    let marker = CueLookaheadProfile {
        lit_fixtures: HashSet::from([Uuid::from_u128(99)]),
        ..Default::default()
    };
    {
        let mut states = app.world_mut().resource_mut::<States>();
        assert!(!states.states.profiles.contains_key(&unused));
        for profile in states.states.profiles.values_mut() {
            *profile = marker.clone();
        }
    }
    store_cues(
        &mut app,
        [cue(1, &fixture, Attribute::Intensity, 255.0, None)],
    );
    refresh(&mut app);

    let states = &app.world().resource::<States>().states;
    assert_eq!(
        states.profiles[&edited].lit_fixtures,
        HashSet::from([fixture.fixture_uid])
    );
    assert_eq!(states.profiles[&kept], marker);
    assert!(!states.profiles.contains_key(&unused));
}

/// Fixture changes can alter what a cue selects, so they rebuild the state without a cue edit.
#[test]
fn fixture_changes_rebuild_the_state() {
    let (mut app, fixture) = app_with_fixture();
    store_cues(
        &mut app,
        [
            cue(1, &fixture, Attribute::Intensity, 0.0, None),
            cue(2, &fixture, Attribute::Pan, 45.0, Some(true)),
        ],
    );
    let sequence = store_sequence(&mut app, 1, &[1, 2]);
    refresh(&mut app);
    assert_eq!(cue_rows_of(&app, sequence)[0], (false, vec![2]));

    app.world_mut()
        .insert_resource(FixtureDataProviderExt::default());
    assert!(refresh(&mut app));
    assert_eq!(cue_rows_of(&app, sequence)[0], (false, vec![]));
}

/// Walks forward from each step and collects the steps that can preset a parameter no nearer step
/// has preset or lit, which is how playback picks lookahead values.
fn walked_source_steps(profiles: &[&CueLookaheadProfile], wrap: bool) -> Vec<Vec<usize>> {
    (0..profiles.len())
        .map(|step| {
            let mut preset = HashSet::new();
            let mut lit = HashSet::new();
            let before = if wrap { 0..step } else { 0..0 };
            ((step + 1)..profiles.len())
                .chain(before)
                .filter(|later| {
                    let mut contributes = false;
                    for (parameter, fixture) in &profiles[*later].sources {
                        if !lit.contains(fixture) && preset.insert(*parameter) {
                            contributes = true;
                        }
                    }
                    lit.extend(profiles[*later].lit_fixtures.iter().copied());
                    contributes
                })
                .collect()
        })
        .collect()
}

/// The single-pass source lookup matches walking forward from each step, over pseudo-random
/// sequences of up to seven cues with and without wrap.
#[test]
fn source_steps_match_walking_forward_from_each_step() {
    let mut world = World::new();
    let parameters: Vec<ParameterRef> = (0..4)
        .map(|_| {
            // SAFETY: Only used as an opaque key.
            unsafe { Instance::<Parameter>::from_entity_unchecked(world.spawn_empty().id()) }.into()
        })
        .collect();
    let mut seed = 1_u32;
    let mut one_in = |chances: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16).is_multiple_of(chances)
    };
    for case in 0..2000 {
        let profiles = (0..case % 8)
            .map(|_| CueLookaheadProfile {
                // Two parameters per fixture, as with pan and tilt.
                sources: parameters
                    .iter()
                    .enumerate()
                    .filter(|_| one_in(3))
                    .map(|(index, parameter)| (*parameter, Uuid::from_u128(index as u128 / 2)))
                    .collect(),
                lit_fixtures: (0..2).filter(|_| one_in(4)).map(Uuid::from_u128).collect(),
            })
            .collect::<Vec<_>>();
        let profiles = profiles.iter().collect::<Vec<_>>();
        for wrap in [false, true] {
            assert_eq!(
                lookahead_source_steps(&profiles, wrap),
                walked_source_steps(&profiles, wrap),
                "case {case}, wrap {wrap}: {profiles:?}"
            );
        }
    }
}
