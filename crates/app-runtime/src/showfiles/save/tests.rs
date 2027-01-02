// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::io::Write;

use flate2::{Compression, write::GzEncoder};
use nightfall_showfile::{CURRENT_SHOWFILE_VERSION, current_showfile_metadata};
use nightfall_showfile_storage::{Assets, RevisionContents, SaveParams, ShowStorageWriter};

use super::publish_snapshot;
use crate::showfiles::open::decode;
use crate::showfiles::{assets::missing_assets, snapshot::EncodedSnapshot};

/// Store bytes as a revision without parsing them, the way a conversion copies an old save.
fn save_raw(storage: &mut ShowStorageWriter, bytes: &[u8], schema: u32, assets: Assets) -> String {
    storage
        .publish(
            RevisionContents {
                snapshot: bytes,
                assets,
            },
            SaveParams {
                showfile_version: schema,
                nightfall_version: "0.1.0-alpha.2",
                state_hash: "state",
                saved_at_ms: None,
                based_on: None,
            },
            0,
            |_| Ok(()),
        )
        .unwrap()
}

/// An old revision opens as a migrated show, its bytes stay as they were, and saving it again
/// adds a revision in the current schema.
#[test]
fn migrate_the_real_schema_19_demo_and_preserve_original_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let mut storage = ShowStorageWriter::open(&dir.path().join("show")).unwrap();
    let demo = include_bytes!(
        "../../../../../webui/public/nightfall-demo.nightfall-show/showfile.json.gz"
    );
    let incomplete = save_raw(&mut storage, demo, 19, Assets::new());
    let RevisionContents { snapshot, assets } = decode(&storage, &incomplete).unwrap();
    assert_eq!(missing_assets(&snapshot, &assets).len(), 2);
    let mut assets = Assets::new();
    for (timeline, name) in [
        ("098145c1934b4ed6b20078df6c6da180", "lofi.mp3"),
        ("87db6c536c244243894b725cef5e6301", "rap.mp3"),
    ] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/sample-audio")
            .join(name);
        let logical = format!("timeline-audio/{timeline}/{name}");
        let asset = storage.assets().put_file(&logical, &path).unwrap();
        assets.insert(logical, asset);
    }
    let id = save_raw(&mut storage, demo, 19, assets.clone());
    let RevisionContents {
        snapshot: mut restored,
        assets: restored_assets,
    } = decode(&storage, &id).unwrap();
    assert!(missing_assets(&restored, &restored_assets).is_empty());
    assert_eq!(restored.metadata.showfile_version, CURRENT_SHOWFILE_VERSION);
    restored.metadata = current_showfile_metadata();
    let encoded = EncodedSnapshot::new(&restored).unwrap();
    let saved = publish_snapshot(&mut storage, &encoded, "state", assets, None, 0, None).unwrap();
    assert_eq!(storage.saved().len(), 3);
    assert_eq!(
        storage.manifest(&saved).unwrap().showfile_version,
        CURRENT_SHOWFILE_VERSION
    );
    assert_eq!(
        storage
            .snapshot(nightfall_showfile_storage::RevisionId::Saved(&id))
            .unwrap(),
        &demo[..]
    );
}

/// A revision this build cannot read can still be recovered as a standalone folder.
#[test]
fn unsupported_schema_is_recoverable() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = ShowStorageWriter::open(&dir.path().join("show")).unwrap();
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    gzip.write_all(br#"{"metadata":{"showfileVersion":1}}"#)
        .unwrap();
    let bytes = gzip.finish().unwrap();
    let old = save_raw(&mut h, &bytes, 1, Assets::new());
    assert!(
        decode(&h, &old)
            .err()
            .unwrap()
            .contains("unsupported showfile version")
    );
    let recovered = dir.path().join("standalone");
    h.recover(&old, &recovered).unwrap();
    assert_eq!(
        std::fs::read(recovered.join("showfile.json.gz")).unwrap(),
        bytes
    );
}
