// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

// SPDX-License-Identifier: MPL-2.0
#![cfg(feature = "engine")]

use std::io::Write;

use flate2::{Compression, write::GzEncoder};
use nightfall_showfile::CURRENT_SHOWFILE_VERSION;
use nightfall_showfile_history::{Assets, History};

#[test]
fn migrate_the_real_schema_19_demo_and_preserve_original_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let mut history = History::create(&dir.path().join("show")).unwrap();
    let demo =
        include_bytes!("../../../webui/public/nightfall-demo.nightfall-show/showfile.json.gz");
    let incomplete = history
        .stage(demo, 19, "0.1.0-alpha.2", Assets::new())
        .unwrap();
    assert!(
        history
            .restore(&incomplete)
            .err()
            .unwrap()
            .contains("missing timeline audio")
    );
    let mut assets = Assets::new();
    for (timeline, name) in [
        ("098145c1934b4ed6b20078df6c6da180", "lofi.mp3"),
        ("87db6c536c244243894b725cef5e6301", "rap.mp3"),
    ] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../app-runtime/assets/sample-audio")
            .join(name);
        assets.insert(
            format!("timeline-audio/{timeline}/{name}"),
            history.intern_file(&path).unwrap(),
        );
    }
    let id = history.stage(demo, 19, "0.1.0-alpha.2", assets).unwrap();
    history.save(0).unwrap();
    let restored = history.restore(&id).unwrap();
    assert_eq!(restored.metadata.showfile_version, CURRENT_SHOWFILE_VERSION);
    assert_eq!(history.saved().len(), 1);
    assert_eq!(
        history
            .manifest(history.draft().unwrap())
            .unwrap()
            .showfile_version,
        CURRENT_SHOWFILE_VERSION
    );
    history.save(0).unwrap();
    assert_eq!(history.saved().len(), 2);
    assert_eq!(history.load(&id).unwrap().1, &demo[..]);
}

#[test]
fn unsupported_schema_is_exportable_and_does_not_replace_the_draft() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = History::create(&dir.path().join("show")).unwrap();
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    gzip.write_all(br#"{"metadata":{"showfileVersion":1}}"#)
        .unwrap();
    let bytes = gzip.finish().unwrap();
    let old = h.stage(&bytes, 1, "ancient", Assets::new()).unwrap();
    h.save(0).unwrap();
    let draft = h.stage(b"pending", 32, "current", Assets::new()).unwrap();
    assert!(
        h.restore(&old)
            .err()
            .unwrap()
            .contains("unsupported showfile version")
    );
    assert_eq!(h.draft(), Some(draft.as_str()));
    let output = dir.path().join("copy");
    let recovered = dir.path().join("standalone");
    h.recover(&old, &recovered).unwrap();
    assert_eq!(
        std::fs::read(recovered.join("showfile.json.gz")).unwrap(),
        bytes
    );
    assert!(!recovered.join("history.json").exists());
    h.export(&old, &output).unwrap();
    assert_eq!(History::open(&output).unwrap().load(&old).unwrap().1, bytes);
}
