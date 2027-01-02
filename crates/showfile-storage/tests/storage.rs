// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read},
};

use nightfall_showfile_storage::{
    Asset, Assets, DRAFT_DIR, PreparedDraft, REVISIONS, RevisionContents, RevisionId, SNAPSHOT,
    SaveParams, ShowStorage, ShowStorageWriter, reader_digest, set_folder_assets,
    write_folder_snapshot,
};

/// Name one stored file as the show's only track.
fn audio(asset: &Asset) -> Assets {
    [("timeline-audio/t1/music.wav".into(), asset.clone())].into()
}

/// Save raw bytes as a revision without parsing them.
fn save(
    storage: &mut ShowStorageWriter,
    bytes: &[u8],
    assets: Assets,
    keep: u32,
) -> io::Result<String> {
    storage.publish(
        RevisionContents {
            snapshot: bytes,
            assets,
        },
        SaveParams {
            showfile_version: 32,
            nightfall_version: "current",
            state_hash: "state",
            saved_at_ms: None,
            based_on: None,
        },
        keep,
        |_| Ok(()),
    )
}

/// Saving cue edits keeps one copy of the audio and never rewrites it.
#[test]
fn cue_edits_preserve_one_asset_and_reopen() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let show = dir.path().join("Tour.nightfall-show");
    let mut storage = ShowStorageWriter::open(&show)?;
    let size = 16 * 1024 * 1024;
    let track = storage
        .assets()
        .put("timeline-audio/t1/music.wav", io::repeat(42).take(size))?;
    let path = show.join("assets").join(&track.file);
    let before = fs::metadata(&path)?;
    for n in 1..=10 {
        save(&mut storage, &[n], audio(&track), 0)?;
    }
    drop(storage);
    let storage = ShowStorage::open(&show)?;
    assert_eq!(storage.saved().len(), 10);
    assert_eq!(fs::read_dir(show.join("assets"))?.count(), 1);
    assert_eq!(before.len(), size);
    assert_eq!(before.modified()?, fs::metadata(path)?.modified()?);
    let (newest, manifest) = storage.newest().unwrap();
    assert_eq!(storage.snapshot(RevisionId::Saved(newest))?, [10]);
    assert_eq!(manifest.snapshot_size, 1);
    assert_eq!(manifest.state_hash, "state");
    Ok(())
}

/// Audio stays while a kept revision or a pinned file uses it, and only then. A category folder
/// goes with its last file, and a stored file is never more than one folder deep.
#[test]
fn old_audio_survives_retention_and_pins() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut h = ShowStorageWriter::open(&dir.path().join("show"))?;
    let a = h
        .assets()
        .put("timeline-audio/t1/music.wav", &b"first"[..])?;
    save(&mut h, b"one", audio(&a), 1)?;
    let b = h
        .assets()
        .put("timeline-audio/t1/music.wav", &b"second"[..])?;
    save(&mut h, b"two", audio(&b), 1)?;
    h.collect(Default::default())?;
    assert!(h.assets().path(&a).is_ok());
    save(&mut h, b"three", audio(&b), 1)?;
    assert_eq!(h.saved().len(), 2);
    h.collect(BTreeSet::from([a.file.clone()]))?;
    assert!(h.assets().path(&a).is_ok());
    h.collect(Default::default())?;
    assert!(h.assets().path(&a).is_err());
    assert!(h.assets().path(&b).is_ok());

    let image = h.assets().put("board-images/0123abcd", &b"image"[..])?;
    let images = h.assets().path(&image)?.parent().unwrap().to_owned();
    assert!(images.ends_with("assets/images"));
    h.collect(Default::default())?;
    assert!(!images.exists());
    Ok(())
}

/// A save succeeds when an expired save cannot be removed, here because its folder is already
/// gone, and the expired save stops counting toward the saves that are kept.
#[test]
fn save_succeeds_when_an_expired_save_cannot_be_removed() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("show");
    let mut h = ShowStorageWriter::open(&root)?;
    save(&mut h, b"one", Assets::new(), 1)?;
    save(&mut h, b"two", Assets::new(), 1)?;
    let oldest = h.saved().next().unwrap().to_owned();
    fs::remove_dir_all(root.join("revisions").join(&oldest))?;
    save(&mut h, b"three", Assets::new(), 1)?;
    assert_eq!(h.saved().len(), 2);
    assert!(h.saved().all(|id| id != oldest));
    Ok(())
}

/// A damaged manifest stops every deletion, and an unsafe asset name never becomes a save.
#[test]
fn corrupt_manifest_blocks_all_cleanup() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("show");
    let mut h = ShowStorageWriter::open(&root)?;
    let first = save(&mut h, b"old", Assets::new(), 1)?;
    let unused = h
        .assets()
        .put("timeline-audio/t1/pending.wav", &b"pending"[..])?;
    let escape = Asset {
        file: "../escape".into(),
        sha256: unused.sha256.clone(),
        library_copy: false,
    };
    assert!(save(&mut h, b"x", audio(&escape), 1).is_err());
    assert_eq!(h.saved().len(), 1);
    drop(h);
    fs::write(
        root.join("revisions").join(&first).join("manifest.json"),
        b"{}",
    )?;
    let mut h = ShowStorageWriter::open(&root)?;
    assert_eq!(h.damaged(), std::slice::from_ref(&first));
    assert_eq!(h.saved().len(), 0);
    for n in [b"two", b"six", b"ten"] {
        save(&mut h, n, Assets::new(), 1)?;
    }
    assert_eq!(h.saved().len(), 3);
    assert!(h.collect(Default::default()).is_err());
    assert!(h.assets().path(&unused).is_ok());
    assert!(root.join("revisions").join(&first).is_dir());
    Ok(())
}

/// A save that does not parse back from disk is never published and expires nothing.
#[test]
fn a_save_that_fails_its_check_is_not_published() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("show");
    let mut h = ShowStorageWriter::open(&root)?;
    let kept = save(&mut h, b"one", Assets::new(), 1)?;
    let second = save(&mut h, b"two", Assets::new(), 1)?;
    let failed = h.publish(
        RevisionContents {
            snapshot: b"bad",
            assets: Assets::new(),
        },
        SaveParams {
            showfile_version: 32,
            nightfall_version: "current",
            state_hash: "state",
            saved_at_ms: None,
            based_on: None,
        },
        1,
        |bytes| {
            assert_eq!(bytes, b"bad");
            Err(io::Error::other("does not parse"))
        },
    );
    assert!(failed.is_err());
    assert_eq!(
        h.saved().collect::<Vec<_>>(),
        [kept.as_str(), second.as_str()]
    );
    drop(h);
    let mut h = ShowStorageWriter::open(&root)?;
    assert_eq!(h.saved().len(), 2);
    h.collect(Default::default())?;
    assert_eq!(fs::read_dir(root.join("revisions"))?.count(), 2);
    Ok(())
}

/// A failed Save As must leave the destination's unsaved edits and both earlier saves intact.
#[test]
fn failed_draft_replacement_preserves_the_save_history() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut writer = ShowStorageWriter::open(root)?;
    let first = save(&mut writer, b"one", Assets::new(), 1)?;
    let second = save(&mut writer, b"two", Assets::new(), 1)?;
    let draft = root.join(DRAFT_DIR);
    fs::create_dir(&draft)?;
    fs::write(draft.join("original"), b"edits")?;
    let replacement = PreparedDraft::for_checkout(root)?;
    fs::write(replacement.staging_dir(), b"not a directory")?;
    let result = writer.publish_with_draft(
        RevisionContents {
            snapshot: b"three",
            assets: Assets::new(),
        },
        SaveParams {
            showfile_version: 32,
            nightfall_version: "current",
            state_hash: "state",
            saved_at_ms: None,
            based_on: None,
        },
        1,
        Some(replacement),
        |_| Ok(()),
    );
    assert!(result.is_err());
    drop(writer);
    let reopened = ShowStorage::open(root)?;
    assert_eq!(reopened.saved().collect::<Vec<_>>(), [first, second]);
    assert_eq!(fs::read(draft.join("original"))?, b"edits");
    Ok(())
}

/// Rewrite the manifest of the save `id` with `edit` and rename its folder to match, the way a
/// build that wrote the changed manifest itself would have named it. Returns the new ID.
fn rewrite_manifest(
    root: &std::path::Path,
    id: &str,
    edit: impl FnOnce(String) -> String,
) -> io::Result<String> {
    let folder = root.join("revisions").join(id);
    let manifest = edit(fs::read_to_string(folder.join("manifest.json"))?);
    fs::write(folder.join("manifest.json"), &manifest)?;
    let digest = reader_digest(manifest.as_bytes())?;
    let time = id.split('-').next().unwrap();
    let renamed = format!("{time}-{}", &digest[..8]);
    fs::rename(&folder, root.join("revisions").join(&renamed))?;
    Ok(renamed)
}

/// A revision written by a newer container format is told apart from a damaged one, says which
/// Nightfall saved it, and is left as it is.
#[test]
fn incompatible_revision_is_never_deleted() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("show");
    let mut h = ShowStorageWriter::open(&root)?;
    let id = save(&mut h, b"one", Assets::new(), 1)?;
    drop(h);
    let id = rewrite_manifest(&root, &id, |manifest| {
        let newer = manifest.replace("\"container_version\": 2", "\"container_version\": 99");
        assert_ne!(newer, manifest);
        newer
    })?;
    let folder = root.join("revisions").join(&id);
    let mut h = ShowStorageWriter::open(&root)?;
    assert_eq!(h.damaged(), [id.clone()]);
    assert_eq!(
        h.newer(&id).unwrap().nightfall_version.as_deref(),
        Some("current")
    );
    for n in [b"two", b"six", b"ten"] {
        save(&mut h, n, Assets::new(), 1)?;
    }
    assert!(folder.join("showfile.json.gz").is_file());
    assert!(h.collect(Default::default()).is_err());

    fs::write(folder.join("manifest.json"), b"{}")?;
    let h = ShowStorage::open(&root)?;
    assert_eq!(h.damaged(), [id.clone()]);
    assert_eq!(h.newer(&id), None);
    Ok(())
}

/// A manifest with fields this build doesn't know still opens, so a later build can add an
/// optional field without locking this one out.
#[test]
fn unknown_manifest_fields_are_ignored() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("show");
    let mut h = ShowStorageWriter::open(&root)?;
    let track = h
        .assets()
        .put("timeline-audio/t1/music.wav", &b"track"[..])?;
    let id = save(&mut h, b"one", audio(&track), 1)?;
    drop(h);
    let id = rewrite_manifest(&root, &id, |manifest| {
        let extended = manifest
            .replacen('{', "{\n  \"added_later\": [1, 2],", 1)
            .replace("\"sha256\":", "\"origin\": \"library\", \"sha256\":");
        assert_eq!(extended.matches("added_later").count(), 1);
        assert_eq!(extended.matches("origin").count(), 1);
        extended
    })?;
    let h = ShowStorage::open(&root)?;
    assert!(h.damaged().is_empty());
    assert_eq!(h.manifest(&id)?.assets, audio(&track));
    Ok(())
}

/// A reader takes a stored file's path from the manifest alone: a save opens when its file is
/// in a folder that this build never writes to.
#[test]
fn stored_files_are_found_through_the_manifest() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("show");
    let mut h = ShowStorageWriter::open(&root)?;
    let track = h
        .assets()
        .put("timeline-audio/t1/music.wav", &b"track"[..])?;
    let elsewhere = Asset {
        file: "some-later-folder/music.wav".into(),
        sha256: track.sha256.clone(),
        library_copy: false,
    };
    let assets = root.join("assets");
    fs::create_dir(assets.join("some-later-folder"))?;
    fs::rename(assets.join(&track.file), assets.join(&elsewhere.file))?;
    let id = save(&mut h, b"one", audio(&elsewhere), 1)?;
    drop(h);

    let h = ShowStorage::open(&root)?;
    let manifest = h.manifest(&id)?;
    h.assets()
        .verify(&manifest.assets["timeline-audio/t1/music.wav"])?;
    let out = dir.path().join("out");
    h.extract(manifest, &out)?;
    assert_eq!(fs::read(out.join("timeline-audio/t1/music.wav"))?, b"track");
    Ok(())
}

/// Listing a show's revisions works while another thread saves it, and a second writer waits
/// until the first one is done.
#[test]
fn readers_do_not_need_the_writer_lock() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("show");
    let mut writer = ShowStorageWriter::open(&root)?;
    save(&mut writer, b"one", Assets::new(), 0)?;
    assert_eq!(ShowStorage::open(&root)?.saved().len(), 1);
    let other = std::thread::spawn({
        let root = root.clone();
        move || ShowStorageWriter::open(&root).map(|writer| writer.saved().len())
    });
    save(&mut writer, b"two", Assets::new(), 0)?;
    drop(writer);
    assert_eq!(other.join().unwrap()?, 2);
    Ok(())
}

/// Importing a good copy of a track repairs the damaged file with the same contents, and the
/// show's snapshot stays readable in between.
#[test]
fn importing_again_repairs_a_damaged_track() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("show");
    let mut h = ShowStorageWriter::open(&root)?;
    let track = h
        .assets()
        .put("timeline-audio/t1/music.wav", &b"track"[..])?;
    let id = save(&mut h, b"one", audio(&track), 0)?;
    fs::write(root.join("assets").join(&track.file), b"trash")?;
    assert!(h.assets().verify(&track).is_err());
    assert!(
        h.extract(h.manifest(&id)?, &dir.path().join("out"))
            .is_err()
    );
    assert_eq!(h.snapshot(RevisionId::Saved(&id))?, b"one");
    assert_eq!(
        h.assets()
            .put("timeline-audio/t1/music.wav", &b"track"[..])?,
        track
    );
    assert!(h.assets().verify(&track).is_ok());
    Ok(())
}

/// Each save is one folder holding its show data and manifest, and folder names sort by save time.
#[test]
fn revisions_are_folders_named_by_save_time() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("show");
    let mut h = ShowStorageWriter::open(&root)?;
    let before = jiff::Timestamp::now()
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string();
    let id = save(&mut h, b"one", Assets::new(), 0)?;
    let after = jiff::Timestamp::now()
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string();
    let (time, hash) = id.split_once('-').unwrap();
    assert!(before.as_str() <= time && time <= after.as_str());
    assert_eq!(hash.len(), 8);
    let mut names: Vec<_> = fs::read_dir(root.join("revisions").join(&id))?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<Result<_, _>>()?;
    names.sort();
    assert_eq!(names, ["manifest.json", "showfile.json.gz"]);
    assert_eq!(fs::read_dir(root.join("revisions"))?.count(), 1);
    let mut top: Vec<_> = fs::read_dir(&root)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<Result<_, _>>()?;
    top.sort();
    assert_eq!(top, [".writer", "assets", "revisions"]);
    Ok(())
}

/// The list of saves is read from the revision folders, in save order, without any index file.
#[test]
fn saves_are_listed_from_their_folders() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("show");
    let mut h = ShowStorageWriter::open(&root)?;
    let mut ids = vec![];
    for n in [b"one", b"two", b"six"] {
        ids.push(save(&mut h, n, Assets::new(), 0)?);
    }
    drop(h);
    fs::create_dir(root.join("revisions/not-a-save"))?;
    fs::create_dir(root.join("revisions/.tmpleftover"))?;
    let h = ShowStorage::open(&root)?;
    assert_eq!(h.saved().collect::<Vec<_>>(), ids);
    assert!(h.skipped().is_empty() && h.damaged().is_empty());
    Ok(())
}

/// A revision whose folder or manifest is gone is skipped, and saving and cleanup carry on without
/// it. Show data left without a manifest is never deleted.
#[test]
fn revisions_without_a_manifest_are_skipped() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("show");
    let mut h = ShowStorageWriter::open(&root)?;
    let mut ids = vec![];
    for n in [b"one", b"two", b"six"] {
        ids.push(save(&mut h, n, Assets::new(), 0)?);
    }
    drop(h);
    let revisions = root.join("revisions");
    fs::remove_dir_all(revisions.join(&ids[0]))?;
    fs::remove_file(revisions.join(&ids[2]).join("manifest.json"))?;

    let mut h = ShowStorageWriter::open(&root)?;
    assert_eq!(h.saved().collect::<Vec<_>>(), [ids[1].as_str()]);
    assert_eq!(h.skipped(), [ids[2].clone()]);
    assert!(h.snapshot(RevisionId::Saved(&ids[2])).is_err());
    let next = save(&mut h, b"ten", Assets::new(), 1)?;
    h.collect(Default::default())?;
    assert_eq!(
        h.saved().collect::<Vec<_>>(),
        [ids[1].as_str(), next.as_str()]
    );
    assert!(revisions.join(&ids[2]).join("showfile.json.gz").is_file());

    save(&mut h, b"end", Assets::new(), 1)?;
    assert!(!revisions.join(&ids[1]).exists());
    assert!(revisions.join(&ids[2]).join("showfile.json.gz").is_file());
    Ok(())
}

/// Checking out an older save replaces only the draft. Uploads and autosaves each
/// change their part of the manifest, and an outdated sidecar cannot describe new bytes.
#[test]
fn checkout_and_update_draft() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let mut writer = ShowStorageWriter::open(root.path())?;
    let track = writer
        .assets()
        .put("timeline-audio/t1/music.wav", &b"audio"[..])?;
    let first = save(&mut writer, b"first", audio(&track), 0)?;
    save(&mut writer, b"second", Assets::new(), 0)?;
    drop(writer);

    let show = ShowStorage::open(root.path())?;
    let saved = RevisionId::Saved(&first);
    let draft = PreparedDraft::for_checkout(root.path())?;
    let missing = draft.stage_contents(show.assets(), show.contents(saved)?, 1, true)?;
    assert!(missing.is_empty());
    draft.commit()?;
    let contents = show.contents(RevisionId::Draft)?;
    assert_eq!(contents.snapshot, b"first");
    assert_eq!(contents.assets, audio(&track));

    let folder = root.path().join(DRAFT_DIR);
    write_folder_snapshot(&folder, 2, Some(1), true, |file| {
        std::io::Write::write_all(file, b"edit")
    })?;
    assert_eq!(
        show.revision_manifest(RevisionId::Draft)?.assets(),
        &audio(&track)
    );
    set_folder_assets(&folder, &Assets::new())?;
    let edited = show.contents(RevisionId::Draft)?;
    assert_eq!(edited.snapshot, b"edit");
    assert!(edited.assets.is_empty());
    fs::write(folder.join(SNAPSHOT), b"stale")?;
    assert!(show.contents(RevisionId::Draft).is_err());

    let published = root.path().join(REVISIONS).join(&first);
    assert!(write_folder_snapshot(&published, 2, None, true, |_| Ok(())).is_err());
    assert!(set_folder_assets(&published, &Assets::new()).is_err());
    assert_eq!(show.contents(saved)?.snapshot, b"first");
    fs::remove_file(published.join(SNAPSHOT))?;
    let reopened = ShowStorage::open(root.path())?;
    assert_eq!(reopened.revision_manifest(saved)?.assets(), &audio(&track));
    assert!(reopened.contents(saved).is_err());
    Ok(())
}

/// Discard frees a draft-only name. A damaged save still owns its folder and media.
#[test]
fn discard_keeps_unreadable_history() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let show = root.path().join("Tour");
    let draft = show.join(DRAFT_DIR);
    ShowStorageWriter::open(&show)?;
    fs::create_dir(&draft)?;
    nightfall_showfile_storage::discard_draft(&show)?;
    assert!(!show.exists());

    let mut storage = ShowStorageWriter::open(&show)?;
    let id = save(&mut storage, b"old", Assets::new(), 0)?;
    drop(storage);
    fs::create_dir(&draft)?;
    let saved = show.join(REVISIONS).join(id);
    fs::write(saved.join(nightfall_showfile_storage::MANIFEST), b"broken")?;
    nightfall_showfile_storage::discard_draft(&show)?;
    assert!(!draft.exists());
    assert_eq!(fs::read(saved.join(SNAPSHOT))?, b"old");
    Ok(())
}
