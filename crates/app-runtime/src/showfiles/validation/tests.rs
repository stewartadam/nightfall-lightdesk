// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::{ops::ControlFlow, path::PathBuf};

use nightfall_showfile_storage::{
    Assets, MANIFEST, REVISIONS, RevisionContents, SNAPSHOT, SaveParams, ShowStorageWriter,
};

use super::*;

/// Add a save with the assets `files` to the show at `show_dir`, written by `showfile_version`,
/// and return the save's folder name.
fn store_save(show_dir: &Path, files: &[(&str, &[u8])], showfile_version: u32) -> String {
    let mut writer = ShowStorageWriter::open(show_dir).unwrap();
    let mut assets = Assets::new();
    for (name, contents) in files {
        assets.insert(
            (*name).to_owned(),
            writer.assets().put(name, *contents).unwrap(),
        );
    }
    writer
        .publish(
            RevisionContents {
                snapshot: b"show data",
                assets,
            },
            SaveParams {
                showfile_version,
                nightfall_version: "9.9.9",
                state_hash: "state",
                saved_at_ms: None,
                based_on: None,
            },
            0,
            |_| Ok(()),
        )
        .unwrap()
}

/// Return the folder of a show called Tour below `root`.
fn show_folder(root: &tempfile::TempDir) -> PathBuf {
    root.path().join("Tour.nightfall-show")
}

/// Return the path of the stored file that the save `id` uses for the asset called `name`.
fn stored_file(show_dir: &Path, id: &str, name: &str) -> PathBuf {
    let storage = ShowStorage::open(show_dir).unwrap();
    let asset = &storage.manifest(id).unwrap().assets[name];
    storage.assets().path(asset).unwrap()
}

/// A save whose files are all as they were saved passes, and the progress ends at the size of
/// its assets.
#[test]
fn intact_save_passes_and_reports_progress() {
    let root = tempfile::tempdir().unwrap();
    let show = show_folder(&root);
    store_save(&show, &[("timeline-audio/a.mp3", b"first")], 1);
    store_save(
        &show,
        &[
            ("timeline-audio/a.mp3", b"first"),
            ("timeline-audio/b.mp3", b"second!"),
        ],
        1,
    );
    let mut steps = vec![];

    let validation = validate_show(&show, &ValidationTarget::Latest, |done, total| {
        steps.push((done, total));
        ControlFlow::Continue(())
    })
    .unwrap();

    assert_eq!(validation.save, SaveState::Ok);
    assert!(validation.latest);
    assert_eq!(validation.asset_problems, vec![]);
    assert!(validation.earlier_save.is_some());
    assert_eq!(steps.first(), Some(&(0, 12)));
    assert_eq!(steps.last(), Some(&(12, 12)));
}

/// An asset that is gone or no longer has its saved contents is listed by the name the show uses,
/// and the save itself still counts as openable.
#[test]
fn missing_and_changed_assets_are_listed() {
    let root = tempfile::tempdir().unwrap();
    let show = show_folder(&root);
    let files: [(&str, &[u8]); 3] = [
        ("timeline-audio/changed.mp3", b"one"),
        ("timeline-audio/gone.mp3", b"two"),
        ("timeline-audio/kept.mp3", b"three"),
    ];
    let id = store_save(&show, &files, 1);
    std::fs::write(
        stored_file(&show, &id, "timeline-audio/changed.mp3"),
        b"other",
    )
    .unwrap();
    std::fs::remove_file(stored_file(&show, &id, "timeline-audio/gone.mp3")).unwrap();

    let validation = validate_show(&show, &ValidationTarget::Revision(id), |_, _| {
        ControlFlow::Continue(())
    })
    .unwrap();

    assert_eq!(validation.save, SaveState::Ok);
    assert_eq!(
        validation.asset_problems,
        vec![
            AssetProblem {
                name: "timeline-audio/changed.mp3".into(),
                problem: AssetProblemKind::Changed,
            },
            AssetProblem {
                name: "timeline-audio/gone.mp3".into(),
                problem: AssetProblemKind::Missing,
            },
        ]
    );
}

/// A save whose show data changed on disk is reported as damaged together with the save before
/// it, and a save from a newer version is reported as such without being read.
#[test]
fn damaged_and_newer_saves_are_told_apart() {
    let root = tempfile::tempdir().unwrap();
    let show = show_folder(&root);
    let first = store_save(&show, &[], 1);
    let damaged = store_save(&show, &[], 1);
    let newer = store_save(&show, &[], CURRENT_SHOWFILE_VERSION + 1);
    let snapshot = &show.join(REVISIONS).join(&damaged).join(SNAPSHOT);
    std::fs::write(snapshot, b"scrambled").unwrap();

    let validation = validate_show(
        &show,
        &ValidationTarget::Revision(damaged.clone()),
        |_, _| ControlFlow::Continue(()),
    )
    .unwrap();
    assert_eq!(validation.save, SaveState::Damaged);
    assert!(!validation.latest);
    let earlier = validation.earlier_save.unwrap().revision;
    assert!(earlier.ends_with("-1.nightfall-show"), "{earlier}");
    let _ = first;

    let validation = validate_show(&show, &ValidationTarget::Latest, |_, _| {
        ControlFlow::Continue(())
    })
    .unwrap();
    assert_eq!(validation.save, SaveState::Newer);
    assert!(validation.latest);
    assert_eq!(validation.nightfall_version.as_deref(), Some("9.9.9"));
    let earlier = validation.earlier_save.unwrap().revision;
    assert!(earlier.ends_with("-2.nightfall-show"), "{earlier}");
    let _ = newer;
}

/// A validation that is told to stop reads no further and fails, so that a caller who no longer
/// waits for the answer does not keep the disk busy.
#[test]
fn stopped_validation_fails_without_reading_on() {
    let root = tempfile::tempdir().unwrap();
    let show = root.path().join("Tour.nightfall-show");
    store_save(
        &show,
        &[
            ("timeline-audio/a.mp3", b"first"),
            ("timeline-audio/b.mp3", b"second!"),
        ],
        1,
    );
    let mut calls = 0;

    let result = validate_show(&show, &ValidationTarget::Latest, |_, _| {
        calls += 1;
        ControlFlow::Break(())
    });

    assert_eq!(result, Err(STOPPED.to_owned()));
    assert_eq!(calls, 1);
}

/// A newest save whose manifest cannot be read is not skipped: the validation reports it as the
/// damaged latest save, with its time from its folder name and the save before it to open.
#[test]
fn unreadable_newest_save_is_reported() {
    let root = tempfile::tempdir().unwrap();
    let show = show_folder(&root);
    store_save(&show, &[], 1);
    let newest = store_save(&show, &[], 1);
    std::fs::write(show.join(REVISIONS).join(&newest).join(MANIFEST), b"{").unwrap();

    let validation = validate_show(&show, &ValidationTarget::Latest, |_, _| {
        ControlFlow::Continue(())
    })
    .unwrap();

    assert_eq!(validation.save, SaveState::Damaged);
    assert!(validation.latest);
    let earlier = validation.earlier_save.unwrap();
    assert!(
        earlier.revision.ends_with("-1.nightfall-show"),
        "{}",
        earlier.revision
    );
    let saved_at_ms = validation.saved_at_ms.unwrap();
    assert!(saved_at_ms.abs_diff(earlier.saved_at_ms) < 5_000);
    assert_eq!(
        save_time_ms("20261224T100947Z-24f06e24"),
        Some(1_798_106_987_000)
    );
    assert_eq!(save_time_ms("not a save"), None);
}

/// A newest save from a newer container format is reported as saved by a newer Nightfall, with
/// that version and the save before it, and never as damaged.
#[test]
fn newest_save_from_a_newer_format_is_reported_as_newer() {
    let root = tempfile::tempdir().unwrap();
    let show = show_folder(&root);
    store_save(&show, &[], 1);
    let newest = store_save(&show, &[], 1);
    let folder = show.join(REVISIONS).join(&newest);
    let manifest = std::fs::read_to_string(folder.join(MANIFEST)).unwrap();
    let newer = manifest.replace("\"container_version\": 2", "\"container_version\": 99");
    assert_ne!(newer, manifest);
    std::fs::write(folder.join(MANIFEST), &newer).unwrap();
    let digest = nightfall_showfile_storage::reader_digest(newer.as_bytes()).unwrap();
    let time = newest.split('-').next().unwrap();
    std::fs::rename(
        &folder,
        show.join(REVISIONS)
            .join(format!("{time}-{}", &digest[..8])),
    )
    .unwrap();

    let validation = validate_show(&show, &ValidationTarget::Latest, |_, _| {
        ControlFlow::Continue(())
    })
    .unwrap();

    assert_eq!(validation.save, SaveState::Newer);
    assert_eq!(validation.nightfall_version.as_deref(), Some("9.9.9"));
    assert!(validation.saved_at_ms.is_some());
    assert!(validation.earlier_save.is_some());
}

/// A draft is validated through the assets it shares with the show's saves, and a show that was
/// never saved has nothing to validation.
#[test]
fn draft_is_checked_through_its_stored_assets() {
    let root = tempfile::tempdir().unwrap();
    let show = show_folder(&root);
    ShowStorageWriter::open(&show).unwrap();
    let validation = validate_show(&show, &ValidationTarget::Latest, |_, _| {
        ControlFlow::Continue(())
    })
    .unwrap();
    assert_eq!(validation, ShowValidation::nothing_to_validate(false));

    let id = store_save(&show, &[("timeline-audio/a.mp3", b"first")], 1);
    let storage = ShowStorage::open(&show).unwrap();
    let draft = draft_dir_in_show(&show);
    std::fs::create_dir_all(&draft).unwrap();
    std::fs::write(showfile_snapshot_path_in_dir(&draft), b"{}").unwrap();
    let stored = &storage.manifest(&id).unwrap().assets["timeline-audio/a.mp3"];
    ShowAssets::at(&draft)
        .change(|writer| writer.use_stored("timeline-audio/a.mp3", stored))
        .unwrap();
    std::fs::remove_file(storage.assets().path(stored).unwrap()).unwrap();

    let validation = validate_show(&show, &ValidationTarget::Draft, |_, _| {
        ControlFlow::Continue(())
    })
    .unwrap();

    assert!(validation.has_draft);
    assert_eq!(validation.asset_problems.len(), 1);
    assert_eq!(
        validation.asset_problems[0].problem,
        AssetProblemKind::Missing
    );
}

/// A show whose only save cannot be read is still listed, so its taken name has a visible
/// owner, and opening it reports the damage.
#[test]
fn show_with_only_an_unreadable_save_is_listed() {
    let root = tempfile::tempdir().unwrap();
    let show = show_folder(&root);
    let id = store_save(&show, &[], 1);
    std::fs::write(show.join(REVISIONS).join(&id).join(MANIFEST), b"{").unwrap();

    let listed = super::super::listing::list_available_showfiles_in_root(root.path()).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "Tour");
    assert!(listed[0].has_saved_snapshot);

    let show = std::path::PathBuf::from(&listed[0].path);
    let validation = validate_show(&show, &ValidationTarget::Latest, |_, _| {
        ControlFlow::Continue(())
    })
    .unwrap();
    assert_eq!(validation.save, SaveState::Damaged);
    assert!(validation.earlier_save.is_none());
}
