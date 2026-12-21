// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Archive-level checks using the independent MVR reader.

use std::io::{self, Cursor};

use nightfall_mvr::{
    prelude::{DmxAddress, FixtureAddress, MvrArchive, Transform},
    writer::{self, Kind, Layer, Object},
};
use uuid::Uuid;

/// Places one object at an asymmetric location with a quarter-turn.
fn object(id: u128, kind: Kind) -> Object {
    Object {
        uuid: Uuid::from_u128(id),
        name: "Étage <1> & \"2\"".into(),
        matrix: Transform {
            axes: [[0., 1., 0.], [-1., 0., 0.], [0., 0., 1.]],
            origin: [120., -760., 3100.],
        },
        kind,
    }
}

/// Creates a fixture with one patched and one unpatched break.
fn fixture(embed: bool) -> Kind {
    Kind::Fixture {
        id: 23,
        spec: "Light & Co.gdtf".into(),
        mode: "A & B".into(),
        embed,
        addresses: vec![
            FixtureAddress {
                dmx_break: 0,
                address: Some(DmxAddress {
                    universe: 2,
                    channel: 1,
                }),
            },
            FixtureAddress {
                dmx_break: 1,
                address: None,
            },
        ],
    }
}

/// Uses resource names as sentinel payloads to verify archive contents.
fn encode(objects: Vec<Object>) -> io::Result<Cursor<Vec<u8>>> {
    let layers = [Layer {
        uuid: Uuid::from_u128(1),
        name: "Rig".into(),
        objects,
    }];
    let mut bytes = writer::write(
        Cursor::new(Vec::new()),
        "Test",
        "1",
        &layers,
        |name, sink| sink.write_all(name.as_bytes()),
    )?;
    bytes.set_position(0);
    Ok(bytes)
}

/// Preserves identity, Unicode labels, matrices, break indexing and shared models.
#[test]
fn reads_back_a_mixed_rig() {
    let light = object(2, fixture(true));
    let matrix = light.matrix;
    let bytes = encode(vec![
        light,
        object(3, Kind::Truss("shared.glb".into())),
        object(4, Kind::SceneObject("shared.glb".into())),
        object(5, Kind::Support("shared.glb".into())),
    ])
    .unwrap();
    let mut archive = MvrArchive::open(bytes).unwrap();
    assert_eq!(archive.file_names().count(), 3);
    assert_eq!(archive.read_file("shared.glb").unwrap(), b"shared.glb");
    assert_eq!(
        archive.read_file("Light & Co.gdtf").unwrap(),
        b"Light & Co.gdtf"
    );
    let placed = archive.scene().placed_objects();
    assert_eq!(placed.len(), 4);
    assert!(placed.iter().all(|p| p.world == matrix));
    let light = placed[0].fixture().unwrap();
    assert_eq!(light.uuid, Uuid::from_u128(2));
    assert_eq!(light.name, "Étage <1> & \"2\"");
    assert_eq!(light.numeric_id(), Some(23));
    assert_eq!(light.gdtf_mode.as_deref(), Some("A & B"));
    let addresses = light.addresses();
    assert_eq!(
        addresses[0].as_ref().unwrap().address.unwrap().absolute(),
        513
    );
    assert_eq!(
        addresses[1],
        Ok(FixtureAddress {
            dmx_break: 1,
            address: None
        })
    );
}

/// Reference-only profiles remain matchable by name on the receiving end.
#[test]
fn leaves_external_profiles_out_of_the_zip() {
    let archive = MvrArchive::open(encode(vec![object(2, fixture(false))]).unwrap()).unwrap();
    assert_eq!(archive.file_names().count(), 1);
    assert_eq!(
        archive.scene().placed_fixtures()[0]
            .fixture()
            .unwrap()
            .gdtf_spec
            .as_deref(),
        Some("Light & Co.gdtf")
    );
}

/// Invalid mappings and ambiguous references must never produce a successful export.
#[test]
fn rejects_invalid_inputs() {
    let mut invalid = fixture(true);
    if let Kind::Fixture { addresses, .. } = &mut invalid {
        addresses[0].address = Some(DmxAddress {
            universe: 0,
            channel: 1,
        });
    }
    for objects in [
        vec![],
        vec![object(1, fixture(true))],
        vec![object(2, invalid)],
        vec![object(2, Kind::Truss("../model.glb".into()))],
        vec![
            object(2, Kind::Truss("A.glb".into())),
            object(3, Kind::Truss("a.glb".into())),
        ],
        vec![object(2, fixture(true)), object(3, fixture(false))],
    ] {
        assert_eq!(
            encode(objects).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
