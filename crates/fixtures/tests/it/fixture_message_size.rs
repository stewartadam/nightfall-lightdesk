// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Checks that messages carrying many fixtures hold each fixture type once, so a rig of
//! detailed fixtures doesn't outgrow what a client can receive.

use nightfall_builtin_fixtures::find_builtin_fixture_profile;
use nightfall_engine::prelude::*;
use nightfall_fixtures::FixtureCommand;
use nightfall_fixtures::prelude::*;
use nightfall_fixtures::websocket::send_fixtures;
use serde_json::Value;

/// Most bytes one more fixture of a known type may add to a message.
const BYTES_PER_FIXTURE: usize = 400;

/// Builds `count` fixtures of one detailed built-in type, numbered from 1.
fn beams(count: u32) -> Vec<Fixture> {
    let profile = find_builtin_fixture_profile("Generic", "12-segment Rotating Wash Beam").unwrap();
    (1..=count)
        .map(|id| profile.create_fixture(id, profile.default_mode()).unwrap())
        .collect()
}

/// Publishes `fixtures` as clients receive them and returns each message with its size.
fn publish(fixtures: Vec<Fixture>) -> Vec<(Value, usize)> {
    let mut provider = FixtureDataProviderExt::default();
    for fixture in fixtures {
        provider.inner.add(fixture).unwrap();
    }
    let (sender, receiver) = async_channel::unbounded();
    send_fixtures(&provider, &ClientEventSink::new(sender), |fixture| {
        find_builtin_fixture_profile(&fixture.make, &fixture.model)?.geometry(&fixture.mode)
    });
    std::iter::from_fn(|| receiver.try_recv().ok())
        .map(|frame| {
            let message = minicbor_serde::from_slice(&frame.bytes[1..]).unwrap();
            (message, frame.bytes.len())
        })
        .collect()
}

/// Checks that the fixture list and geometries sent to clients grow only by each fixture's own
/// settings, and that every fixture still points at its type's geometry.
#[test]
fn published_fixtures_carry_each_type_once() {
    let one = publish(beams(1));
    let many = publish(beams(101));
    for ((message, small), (_, large)) in one.iter().zip(&many) {
        let added = (large - small) / 100;
        assert!(
            added < BYTES_PER_FIXTURE,
            "{} grew by {added} bytes per fixture",
            message["type"]
        );
    }
    let [(definitions, _), (geometries, _)] = many.as_slice() else {
        panic!("expected definitions and geometries, got {}", many.len());
    };
    assert_eq!(definitions["data"]["types"].as_array().unwrap().len(), 1);
    assert_eq!(definitions["data"]["patch"].as_array().unwrap().len(), 101);
    assert_eq!(
        geometries["data"]["geometries"].as_array().unwrap().len(),
        1
    );
    let by_fixture = geometries["data"]["fixtures"].as_object().unwrap();
    assert_eq!(by_fixture.len(), 101);
    assert!(by_fixture.values().all(|index| index == 0));
}

/// Checks that a rig patch sent as JSON holds each fixture type once and that every fixture
/// reads back whole.
#[test]
fn patch_rig_carries_each_type_once() {
    let command = |count| FixtureCommand::PatchRig {
        add: beams(count),
        update: Vec::new(),
        routes: Vec::new(),
        remove: Vec::new(),
    };
    let size = |count| serde_json::to_string(&command(count)).unwrap().len();
    let added = (size(101) - size(1)) / 100;
    assert!(
        added < BYTES_PER_FIXTURE,
        "grew by {added} bytes per fixture"
    );

    let sent = command(3);
    let json = serde_json::to_value(&sent).unwrap();
    let FixtureCommand::PatchRig { add: received, .. } = serde_json::from_value(json).unwrap()
    else {
        panic!("expected PatchRig");
    };
    let FixtureCommand::PatchRig { add, .. } = sent else {
        unreachable!()
    };
    assert_eq!(received.len(), add.len());
    for (received, sent) in received.iter().zip(&add) {
        assert_eq!(received.identifiers, sent.identifiers);
        assert_eq!(received.elements, sent.elements);
        assert_eq!(received.physical, sent.physical);
    }
}
