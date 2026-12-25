// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Exercise one browser worker lifetime against an OPFS mount in demo-wasi.spec.ts.

use std::{
    env,
    io::{self, Read},
    path::Path,
};

use nightfall_showfile_history::{Assets, HistoryWriter, NewRevision};

/// Start a new writer each time so all observations come from the published files.
fn main() -> io::Result<()> {
    if !cfg!(all(target_os = "wasi", feature = "browser-opfs")) {
        return Err(io::Error::other("requires the WASI browser test host"));
    }
    let action = env::args().nth(1).expect("missing browser test action");
    let mut writer = HistoryWriter::open(Path::new("/tmp/show"))?;
    let mut assets = Assets::new();
    if action == "seed" {
        assert!(writer.newest().is_none());
        let track = "timeline-audio/show/track.wav";
        let asset = writer.import(track, io::repeat(42).take(1024 * 1024))?;
        assets.insert(track.into(), asset);
    } else {
        let (id, manifest) = writer.newest().expect("missing previous save");
        let snapshot = writer.snapshot(id)?;
        assert!(writer.damaged().is_empty());
        if action == "verify" {
            assert_eq!(snapshot, b"edited");
            assert_eq!(writer.saved().len(), 2);
            assert_eq!(manifest.assets.len(), 1);
            return writer.verify_asset(manifest.assets.values().next().unwrap());
        }
        let previous = env::args().nth(2);
        if previous.as_deref() == Some("dispatch") {
            assert!(snapshot == b"seed" || snapshot == b"dispatch");
            assert_eq!(
                writer.saved().len(),
                if snapshot == b"seed" { 1 } else { 2 }
            );
            println!("{}", manifest.state_hash);
        } else if previous.as_deref() == Some("unacknowledged") {
            assert_eq!(snapshot, b"unacknowledged");
            assert_eq!(writer.saved().len(), 2);
            assert!(writer.skipped().is_empty());
        } else {
            assert_eq!(snapshot, b"seed");
            assert_eq!(writer.saved().len(), 1);
            if action == "edited" {
                assert_eq!(writer.skipped().len(), 1);
            }
        }
        assets = manifest.assets.clone();
    }
    let result = writer.publish(
        NewRevision {
            snapshot: action.as_bytes(),
            showfile_version: 32,
            nightfall_version: "browser-test",
            state_hash: &action,
            assets,
            saved_at_ms: None,
        },
        1,
        |_| Ok(()),
    );
    if action == "quota" {
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::StorageFull);
    } else {
        result?;
    }
    Ok(())
}
