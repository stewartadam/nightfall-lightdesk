// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use super::mounted::MountedAssets;
use super::*;

/// Replacing one alias preserves the other name's policy and the previous generation.
#[test]
fn mounted_aliases_keep_separate_cleanup_rules() {
    let (show, assets) = draft();
    let source = show.path().join("library.png");
    fs::write(&source, b"shared").unwrap();
    let a = "board-images/a.png";
    let b = "board-images/b.png";
    assets
        .change(|writer| writer.add_library_copy(a, &source))
        .unwrap();
    assets.add(b, &b"shared"[..]).unwrap();
    let mut mount = MountedAssets::new(assets.clone(), &[a.into(), b.into()].into()).unwrap();
    let before = mount.index();
    let digest = &before.binding(a).unwrap().digest;
    assert_eq!(before.aliases(digest).collect::<Vec<_>>(), [a, b]);
    assert!(before.binding(a).unwrap().library_copy);
    assert!(!before.binding(b).unwrap().library_copy);
    let pending = mount.stage(&b"replacement"[..]).unwrap();
    mount.attach(b, pending).unwrap();
    assert_eq!(mount.index().aliases(digest).collect::<Vec<_>>(), [a]);
    assert_eq!(before.binding(b).unwrap().digest, *digest);
    assert!(mount.index().binding(a).unwrap().library_copy);
    assert_eq!(read(&assets, b), b"replacement");
    mount.refresh(&[b.into()].into()).unwrap();
    assert!(mount.open(digest).is_err());
    assert_eq!(read(&assets, a), b"shared");
}

/// Staging leaves the draft unchanged and remounting the same directory invalidates uploads.
#[test]
fn pending_uploads_belong_to_one_mount() {
    let (_show, assets) = draft();
    let name = "timeline-audio/t1/sample.wav";
    let approved = [name.into()].into();
    let mount = MountedAssets::new(assets.clone(), &approved).unwrap();
    let stale = mount.stage(&b"stale"[..]).unwrap();
    drop(mount.stage(&b"abandoned"[..]).unwrap());
    assert!(assets.names().unwrap().is_empty());
    let mut next = MountedAssets::new(assets.clone(), &approved).unwrap();
    assert!(next.attach(name, stale).is_err());
    for reserved in [MANIFEST, "showfile.json", ".tmp123", "../escaped"] {
        let pending = next.stage(&b"bad"[..]).unwrap();
        assert!(next.attach(reserved, pending).is_err());
    }
    assert_eq!(fs::read_dir(&assets.folder).unwrap().count(), 0);
    let pending = next.stage(&b"new"[..]).unwrap();
    let digest = pending.digest().to_owned();
    assert!(next.open(&digest).is_err());
    next.attach(name, pending).unwrap();
    next.open(&digest).unwrap();
}

/// A loose replacement cannot serve new bytes under the old digest, even before refresh.
#[test]
fn mounted_overrides_follow_the_current_file() {
    let (_show, assets) = draft();
    let name = "sample.wav";
    assets.add(name, &b"original"[..]).unwrap();
    let approved = [name.into()].into();
    let mut mount = MountedAssets::new(assets.clone(), &approved).unwrap();
    let original = mount.index().binding(name).unwrap().digest.clone();
    fs::write(assets.folder.join(name), b"override").unwrap();
    assert!(mount.open(&original).is_err());
    mount.refresh(&approved).unwrap();
    let changed = mount.index().binding(name).unwrap().digest.clone();
    assert_ne!(changed, original);
    mount.open(&changed).unwrap();
    let pending = mount.stage(&b"bad"[..]).unwrap();
    fs::write(assets.folder.join(MANIFEST), b"{").unwrap();
    assert!(mount.attach(name, pending).is_err());
    assert_eq!(mount.index().binding(name).unwrap().digest, changed);
    assert!(mount.refresh(&approved).is_err());
    assert!(mount.open(&changed).is_err());
}

/// Create a show folder and return it with the files of its working draft.
fn draft() -> (tempfile::TempDir, ShowAssets) {
    let show = tempfile::tempdir().unwrap();
    let assets = ShowAssets::at(&show.path().join(DRAFT_DIR));
    (show, assets)
}

/// Read a show file by name.
fn read(assets: &ShowAssets, name: &str) -> Vec<u8> {
    fs::read(assets.path(name).unwrap()).unwrap()
}

/// A new file goes straight into the store, is found by its name, and leaves nothing but the
/// manifest in the draft folder. Replacing it changes what the name reads and keeps the old contents.
#[test]
fn added_files_go_into_the_store() {
    let (show, assets) = draft();
    let name = "timeline-audio/t1/track.wav";
    assets.add(name, &b"one"[..]).unwrap();
    let first = assets.path(name).unwrap();
    assert!(first.starts_with(show.path().join("assets/audio")));
    assets.add(name, &b"two"[..]).unwrap();
    assert_eq!(read(&assets, name), b"two");
    assert_eq!(fs::read(first).unwrap(), b"one");
    assert_eq!(assets.list("timeline-audio/t1").unwrap(), ["track.wav"]);
    assert!(assets.list("timeline-audio").unwrap().is_empty());
    let held: Vec<_> = fs::read_dir(show.path().join(DRAFT_DIR))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(held, [MANIFEST]);

    assert!(assets.remove(name).unwrap());
    assert!(!assets.remove(name).unwrap());
    assert_eq!(
        assets.path(name).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

/// A plain show folder holds its files under their own names.
#[test]
fn plain_folders_hold_their_files() {
    let folder = tempfile::tempdir().unwrap();
    let assets = ShowAssets::at(folder.path());
    let name = "fixtures/spot.gdtf";
    assets.add(name, &b"spot"[..]).unwrap();
    assert_eq!(fs::read(folder.path().join(name)).unwrap(), b"spot");
    assert_eq!(read(&assets, name), b"spot");
    assert_eq!(assets.names().unwrap(), [name]);
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    assert!(assets.remove(name).unwrap());
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
}

/// A file put into the draft by hand hides the stored one until it is stored itself.
#[test]
fn loose_files_win_and_can_be_stored() {
    let (show, assets) = draft();
    let name = "fixtures/spot.gdtf";
    assets.add(name, &b"stored"[..]).unwrap();
    let loose = show.path().join(DRAFT_DIR).join(name);
    fs::create_dir_all(loose.parent().unwrap()).unwrap();
    fs::write(&loose, b"by hand").unwrap();
    fs::write(show.path().join("draft/showfile.json"), b"{}").unwrap();
    assert_eq!(read(&assets, name), b"by hand");
    assert_eq!(assets.names().unwrap(), [name]);

    assets.change(|writer| writer.store_loose_files()).unwrap();
    assert!(!loose.parent().unwrap().exists());
    assert!(show.path().join("draft/showfile.json").exists());
    assert_eq!(read(&assets, name), b"by hand");
}

/// A change that fails leaves the show's files as they were.
#[test]
fn failed_changes_have_no_effect() {
    let (show, assets) = draft();
    assets.add("fixtures/a.gdtf", &b"a"[..]).unwrap();
    let missing = show.path().join("missing");
    let failed = assets.change(|writer| {
        writer.remove("fixtures/a.gdtf");
        writer.add_file("fixtures/b.gdtf", &missing)
    });
    assert!(failed.is_err());
    assert_eq!(assets.names().unwrap(), ["fixtures/a.gdtf"]);
}

/// Library copies keep their mark when the show is copied or the same contents are added again,
/// and lose it when other contents take the name.
#[test]
fn library_copies_are_marked_by_their_contents() {
    let (show, assets) = draft();
    let source = show.path().join("library.wasm");
    fs::write(&source, b"library").unwrap();
    let name = "fx-modules/sparkle.wasm";
    assets
        .change(|writer| writer.add_library_copy(name, &source))
        .unwrap();
    assets.add(name, &b"library"[..]).unwrap();
    let (_other_show, other) = draft();
    other.change(|writer| writer.add_all(&assets)).unwrap();
    for show in [&assets, &other] {
        assert!(show.stored().unwrap()[name].library_copy);
    }
    assets.add(name, &b"mine"[..]).unwrap();
    assert!(!assets.stored().unwrap()[name].library_copy);
}

/// Files added while a save holds the show wait for it and are not lost.
#[test]
fn adding_waits_for_a_running_save() {
    let (show, assets) = draft();
    let save = AssetStore::new(show.path()).lock().unwrap();
    let adding = std::thread::spawn({
        let assets = assets.clone();
        move || assets.add("fixtures/a.gdtf", &b"a"[..])
    });
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(!assets.contains("fixtures/a.gdtf"));
    save.remove_unused(&BTreeSet::new()).unwrap();
    drop(save);
    adding.join().unwrap().unwrap();
    assert_eq!(read(&assets, "fixtures/a.gdtf"), b"a");
}

/// Names that lead out of the show, and links that do, are never read.
#[test]
fn names_never_leave_the_show() {
    let (show, assets) = draft();
    assets.add("fixtures/a.gdtf", &b"a"[..]).unwrap();
    for name in ["", "../x", "/x", "fixtures/../../x", "a\\b"] {
        assert_eq!(
            assets.path(name).unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
            "{name}"
        );
        assert!(assets.add(name, &b""[..]).is_err(), "{name}");
    }
    #[cfg(unix)]
    {
        let outside = show.path().join("outside");
        fs::write(&outside, b"outside").unwrap();
        std::os::unix::fs::symlink(outside, show.path().join("draft/escape")).unwrap();
        assert!(assets.path("escape").is_err());
    }
    let _ = show;
}

/// Files put into the draft by hand with a name that no show can store stay there and are
/// returned, while the others are stored.
#[cfg(unix)]
#[test]
fn unstorable_loose_files_are_returned() {
    let (show, assets) = draft();
    let folder = show.path().join(DRAFT_DIR).join("fixtures");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("spot: v2.gdtf"), b"a").unwrap();
    fs::write(folder.join("spot.gdtf"), b"b").unwrap();
    let left_out = assets.change(|writer| writer.store_loose_files()).unwrap();
    assert_eq!(left_out, ["fixtures/spot: v2.gdtf"]);
    assert!(folder.join("spot: v2.gdtf").is_file());
    assert_eq!(
        assets.stored().unwrap().into_keys().collect::<Vec<_>>(),
        ["fixtures/spot.gdtf"]
    );
}

/// A file in the draft folder that is deleted after it was listed is skipped, while one that
/// exists and cannot be read is an error.
#[test]
fn loose_files_deleted_after_listing_are_skipped() {
    let (show, assets) = draft();
    fs::create_dir_all(show.path().join(DRAFT_DIR).join("fixtures/folder.gdtf")).unwrap();
    assets
        .change(|writer| {
            writer.store_loose_file("fixtures/deleted.gdtf")?;
            assert!(writer.store_loose_file("fixtures/folder.gdtf").is_err());
            Ok(())
        })
        .unwrap();
    assert!(assets.stored().unwrap().is_empty());
}

/// A broken list is an error instead of a show without files.
#[test]
fn broken_lists_are_reported() {
    let (show, assets) = draft();
    assets.add("fixtures/a.gdtf", &b"a"[..]).unwrap();
    let list = show.path().join(DRAFT_DIR).join(MANIFEST);
    let written = fs::read_to_string(&list).unwrap();
    let escaping = written.replace("\"file\": \"fixtures/", "\"file\": \"../");
    assert_ne!(escaping, written);
    for contents in ["{", escaping.as_str()] {
        fs::write(&list, contents).unwrap();
        assert!(assets.stored().is_err());
        assert!(assets.add("fixtures/b.gdtf", &b"b"[..]).is_err());
    }
}

/// Changing the list keeps what other code wrote to the manifest, and the last file takes the list
/// with it.
#[test]
fn the_list_shares_the_manifest() {
    let (show, assets) = draft();
    let folder = show.path().join(DRAFT_DIR);
    fs::create_dir_all(&folder).unwrap();
    update_folder_manifest(&folder, |fields| {
        fields.insert("state_hash".into(), "state".into());
    })
    .unwrap();
    assets.add("fixtures/a.gdtf", &b"a"[..]).unwrap();
    let fields = read_folder_manifest(&folder).unwrap();
    assert_eq!(fields["state_hash"], "state");
    assert!(fields.contains_key(ASSETS_KEY));
    assets.remove("fixtures/a.gdtf").unwrap();
    let fields = read_folder_manifest(&folder).unwrap();
    assert_eq!(fields["state_hash"], "state");
    assert!(!fields.contains_key(ASSETS_KEY));
}

/// A draft whose manifest cannot be read is still copied, without its stored files and with a
/// message about them.
#[test]
fn drafts_with_a_broken_manifest_can_be_copied() {
    let (show, assets) = draft();
    assets.add("fixtures/a.gdtf", &b"a"[..]).unwrap();
    let folder = show.path().join(DRAFT_DIR);
    fs::write(folder.join(MANIFEST), "{").unwrap();
    fs::write(folder.join("notes.txt"), "loose").unwrap();
    let (_other_show, other) = draft();
    let left_out = other.change(|writer| writer.add_all(&assets)).unwrap();
    assert_eq!(left_out.len(), 1);
    assert_eq!(other.names().unwrap(), ["notes.txt"]);
}
