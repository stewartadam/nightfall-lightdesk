// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use super::*;

/// Put bytes into a new store and return it with its folder.
fn store() -> (tempfile::TempDir, AssetStore) {
    let folder = tempfile::tempdir().unwrap();
    let store = AssetStore::new(&folder.path().join("show"));
    (folder, store)
}

/// A stored file is named after the digest of its contents and keeps its extension, so files
/// with the same contents share one stored file whatever the show calls them.
#[test]
fn files_are_named_after_their_contents() {
    let (_folder, store) = store();
    let store = store.lock().unwrap();
    let track = store
        .put("timeline-audio/t1/Opening Track.MP3", &b"audio"[..])
        .unwrap();
    assert_eq!(track.file, format!("audio/{}.mp3", track.sha256));
    let path = store.path(&track).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"audio");
    let same = store
        .put("timeline-audio/t2/Closing Track.mp3", &b"audio"[..])
        .unwrap();
    assert_eq!(same, track);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    let other = store
        .put("timeline-audio/t2/Opening Track.MP3", &b"other audio"[..])
        .unwrap();
    assert_ne!(other.file, track.file);
    let image = store.put("board-images/0123abcd", &b"image"[..]).unwrap();
    assert_eq!(image.file, format!("images/{}", image.sha256));
    assert_eq!(
        asset_file_name("fixtures/a/b:c?.gdtf", &track.sha256),
        format!("fixtures/{}.gdtf", track.sha256)
    );
    assert_eq!(
        asset_file_name("modules/...", &track.sha256),
        format!("modules/{}", track.sha256)
    );
}

/// Only files that nothing uses are deleted, a folder goes with its last file, and a name that
/// leads out of the assets folder is never resolved.
#[test]
fn unused_files_go_and_names_stay_inside() {
    let (_folder, store) = store();
    let store = store.lock().unwrap();
    let kept = store.put("timeline-audio/t1/a.wav", &b"a"[..]).unwrap();
    let image = store.put("board-images/0123abcd", &b"image"[..]).unwrap();
    let images = store.path(&image).unwrap().parent().unwrap().to_owned();
    store
        .remove_unused(&BTreeSet::from([kept.file.clone()]))
        .unwrap();
    assert!(store.path(&kept).is_ok());
    assert!(!images.exists());
    for file in ["a/b/c.wav", "a/../c.wav", "/c.wav", "a/", ".writer"] {
        let outside = Asset {
            file: file.into(),
            ..kept.clone()
        };
        assert!(store.path(&outside).is_err(), "{file}");
    }
}

/// Adding a good copy repairs a damaged file with the same contents.
#[test]
fn adding_again_repairs_a_damaged_file() {
    let (_folder, store) = store();
    let store = store.lock().unwrap();
    let track = store.put("timeline-audio/t1/a.wav", &b"track"[..]).unwrap();
    fs::write(store.path(&track).unwrap(), b"trash").unwrap();
    assert!(store.verify(&track).is_err());
    assert_eq!(
        store.put("timeline-audio/t1/a.wav", &b"track"[..]).unwrap(),
        track
    );
    assert!(store.verify(&track).is_ok());
}

/// A second writer waits until the first one is done, and gives up when that takes too long.
#[test]
fn writers_wait_for_each_other() {
    let (_folder, store) = store();
    let first = store.lock().unwrap();
    let error = store.lock_within(Duration::from_millis(20)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    let waiting = std::thread::spawn({
        let store = store.clone();
        move || store.lock().map(drop)
    });
    std::thread::sleep(Duration::from_millis(50));
    assert!(!waiting.is_finished());
    drop(first);
    waiting.join().unwrap().unwrap();
}

/// A folder of the assets folder that is a link to somewhere else is refused, so a stored file is
/// never written or read outside the show.
#[cfg(unix)]
#[test]
fn linked_folders_are_refused() {
    let (folder, store) = store();
    let store = store.lock().unwrap();
    let outside = folder.path().join("outside");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, store.folder().join("audio")).unwrap();
    let name = "timeline-audio/track.mp3";
    assert!(store.put(name, &b"audio"[..]).is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);

    let asset = stored_as(name, reader_digest(&b"audio"[..]).unwrap());
    fs::write(outside.join(format!("{}.mp3", asset.sha256)), b"audio").unwrap();
    assert!(store.path(&asset).is_err());
}
