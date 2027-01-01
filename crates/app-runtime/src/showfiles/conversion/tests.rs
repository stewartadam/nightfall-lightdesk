// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::io::Read;

use super::*;
use crate::showfiles::trash::{list_deleted_showfiles_in_root, restore_trashed_showfile_in_root};

/// Time at which the tests convert, in milliseconds since the Unix epoch.
const NOW_MS: u64 = 1_800_000_000_000;

/// Write an old show folder at `folder` whose show data carries `label` and the save time
/// `saved_sec`, with one asset.
fn write_old_folder(folder: &Path, label: &str, saved_sec: u64) {
    std::fs::create_dir_all(folder.join("timeline-audio")).unwrap();
    let json = serde_json::json!({
        "metadata": {
            "nightfallVersion": "0.9.0",
            "showfileVersion": 30,
            "lastSavedUnixSec": saved_sec,
        },
        "label": label,
    });
    std::fs::write(folder.join(SHOWFILE_SNAPSHOT_FILENAME), json.to_string()).unwrap();
    std::fs::write(folder.join("timeline-audio/song.mp3"), b"same song").unwrap();
}

/// Write the old layout of a show called `name` below `root`: two earlier saves, the saved
/// show and a draft.
fn write_old_show(root: &Path, name: &str) {
    let folder = |stem: &str| format!("{stem}.{SHOWFILE_FOLDER_EXTENSION}");
    let backups = root.join(OLD_BACKUPS_DIR);
    write_old_folder(
        &backups.join(folder(&format!("{name}-20260520-010203"))),
        "first",
        100,
    );
    write_old_folder(
        &backups.join(folder(&format!("{name}-20260520-010203-2"))),
        "second",
        200,
    );
    write_old_folder(&root.join(folder(name)), "saved", 300);
    write_old_folder(&root.join(OLD_DRAFTS_DIR).join(folder(name)), "draft", 400);
}

/// Return the label in the show data of every save of the show at `show_dir`, oldest first.
fn saved_labels(show_dir: &Path) -> Vec<String> {
    let storage = ShowStorage::open(show_dir).unwrap();
    storage
        .saved()
        .map(|id| {
            let mut json = String::new();
            flate2::read::GzDecoder::new(
                &storage
                    .snapshot(nightfall_showfile_storage::RevisionId::Saved(id))
                    .unwrap()[..],
            )
            .read_to_string(&mut json)
            .unwrap();
            let value: serde_json::Value = serde_json::from_str(&json).unwrap();
            value["label"].as_str().unwrap().to_owned()
        })
        .collect()
}

/// Return the show folder of `name` below `shows_root`.
fn show_dir(shows_root: &Path, name: &str) -> PathBuf {
    shows_root.join(format!("{name}.{SHOWFILE_FOLDER_EXTENSION}"))
}

/// Folder names of earlier saves split into the show's name, which may itself contain dashes
/// and digits, and the order of saves within one second.
#[test]
fn backup_names_split_into_show_and_time() {
    let (name, first, number) = parse_backup_stem("My-Tour-2026-20260520-010203").unwrap();
    assert_eq!((name.as_str(), number), ("My-Tour-2026", 0));
    let (name, second, number) = parse_backup_stem("My-Tour-2026-20260520-010203-2").unwrap();
    assert_eq!((name.as_str(), number), ("My-Tour-2026", 2));
    assert_eq!(first, second);
    assert_eq!(parse_backup_stem("Tour"), None);
    assert_eq!(parse_backup_stem("-20260520-010203"), None);
}

/// A conversion turns the earlier saves and the saved show into saves in their old order,
/// keeps the draft, stores shared assets once, and moves the originals to Recently deleted.
#[test]
fn conversion_keeps_saves_draft_and_originals() {
    let data = tempfile::tempdir().unwrap();
    let shows_root = data.path().join("shows");
    write_old_show(data.path(), "Tour");
    assert_eq!(
        pending_conversion(data.path(), &shows_root).unwrap().shows,
        1
    );

    let report = convert_data_dir(data.path(), &shows_root, NOW_MS);

    assert_eq!(
        report.converted,
        vec![("Tour".to_owned(), "Tour".to_owned())]
    );
    assert_eq!(report.problems(), None);
    let show = show_dir(&shows_root, "Tour");
    assert_eq!(saved_labels(&show), ["first", "second", "saved"]);
    let storage = ShowStorage::open(&show).unwrap();
    let (_, newest) = storage.newest().unwrap();
    assert_eq!(newest.timestamp_ms, 300_000);
    assert_eq!(newest.showfile_version, 30);
    assert_eq!(newest.nightfall_version, "0.9.0");
    assert!(newest.assets.contains_key("timeline-audio/song.mp3"));
    assert_eq!(std::fs::read_dir(show.join("assets")).unwrap().count(), 1);
    assert!(showfile_snapshot_path_in_dir(&draft_dir_in_show(&show)).is_file());
    assert!(!show.join(STAGED_MARKER).exists());

    assert_eq!(pending_conversion(data.path(), &shows_root), None);
    assert!(!data.path().join(OLD_DRAFTS_DIR).exists());
    assert!(!data.path().join(OLD_BACKUPS_DIR).exists());
    let deleted = list_deleted_showfiles_in_root(&shows_root, NOW_MS).unwrap();
    assert_eq!(deleted.len(), 1);
    assert!(deleted[0].before_conversion);
    assert_eq!(deleted[0].name, "Tour");
    assert_eq!(
        old_shows(&shows_root.join(SHOWFILE_TRASH_DIR).join(&deleted[0].id))
            .unwrap()
            .len(),
        1
    );
}

/// A show that exists only as a draft becomes a show without saves, and a converted show whose
/// name is taken gets the next free name and is reported.
#[test]
fn conversion_handles_unsaved_shows_and_taken_names() {
    let data = tempfile::tempdir().unwrap();
    let shows_root = data.path().join("shows");
    let draft = data
        .path()
        .join(OLD_DRAFTS_DIR)
        .join(format!("Tour.{SHOWFILE_FOLDER_EXTENSION}"));
    write_old_folder(&draft, "draft", 400);
    ShowStorageWriter::open(&show_dir(&shows_root, "Tour")).unwrap();

    let report = convert_data_dir(data.path(), &shows_root, NOW_MS);

    assert_eq!(
        report.converted,
        vec![("Tour".to_owned(), "Tour (2)".to_owned())]
    );
    assert!(
        report
            .problems()
            .unwrap()
            .contains("\"Tour\" is now \"Tour (2)\"")
    );
    let show = show_dir(&shows_root, "Tour (2)");
    assert!(saved_labels(&show).is_empty());
    assert!(showfile_snapshot_path_in_dir(&draft_dir_in_show(&show)).is_file());
}

/// A conversion that stopped half way is finished by the next one: a half built show is built
/// again, and a show whose originals already moved only gets its place among the shows.
#[test]
fn interrupted_conversion_is_finished() {
    let data = tempfile::tempdir().unwrap();
    let shows_root = data.path().join("shows");
    write_old_show(data.path(), "Tour");
    let half_built = staging_dir(&shows_root, "Tour");
    std::fs::create_dir_all(half_built.join("revisions/garbage")).unwrap();
    write_old_show(data.path(), "Club");
    let club = old_shows(data.path()).unwrap().remove(0);
    assert_eq!(club.name, "Club");
    stage_show(data.path(), &club, &shows_root).unwrap();
    trash::trash_show_before_conversion(&shows_root, data.path(), "Club", &club.folders(), NOW_MS)
        .unwrap();

    assert_eq!(
        pending_conversion(data.path(), &shows_root).unwrap().shows,
        2
    );
    let report = convert_data_dir(data.path(), &shows_root, NOW_MS);

    assert_eq!(report.failed, vec![]);
    assert_eq!(report.outcome().converted, 2);
    assert_eq!(pending_conversion(data.path(), &shows_root), None);
    for name in ["Tour", "Club"] {
        assert_eq!(
            saved_labels(&show_dir(&shows_root, name)),
            ["first", "second", "saved"]
        );
    }
    assert_eq!(
        list_deleted_showfiles_in_root(&shows_root, NOW_MS)
            .unwrap()
            .len(),
        2
    );
    assert!(!half_built.exists());
}

/// Shows that were deleted before the conversion move beside the current trash unchanged, and
/// restoring one converts it into place while the entry stays in the trash.
#[test]
fn old_trash_entries_stay_and_restore_converts() {
    let data = tempfile::tempdir().unwrap();
    let shows_root = data.path().join("shows");
    let entry = data.path().join(SHOWFILE_TRASH_DIR).join("Tour-1");
    write_old_show(&entry, "Tour");
    let metadata = serde_json::json!({ "showfileName": "Tour", "deletedAtMs": NOW_MS });
    std::fs::write(entry.join("trash-entry.json"), metadata.to_string()).unwrap();
    assert_eq!(pending_conversion(data.path(), &shows_root), None);

    {
        // Other tests convert at the same time and hold the process-wide lock, which would make
        // the public entry point skip its work.
        let _converting = CONVERTING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        settle_old_trash_unlocked(data.path(), &shows_root);
    }

    assert!(!data.path().join(SHOWFILE_TRASH_DIR).exists());
    let deleted = list_deleted_showfiles_in_root(&shows_root, NOW_MS).unwrap();
    assert_eq!(deleted.len(), 1);
    assert!(!deleted[0].before_conversion);
    assert!(!show_dir(&shows_root, "Tour").exists());

    let restored = restore_trashed_showfile_in_root(&shows_root, &deleted[0].id, None).unwrap();

    assert_eq!(restored, "Tour");
    let show = show_dir(&shows_root, "Tour");
    assert_eq!(saved_labels(&show), ["first", "second", "saved"]);
    assert!(showfile_snapshot_path_in_dir(&draft_dir_in_show(&show)).is_file());
    assert_eq!(
        list_deleted_showfiles_in_root(&shows_root, NOW_MS)
            .unwrap()
            .len(),
        1
    );
}

/// A conversion is refused only when the disk has less free space than the shows can need,
/// and the message names both amounts.
#[test]
fn conversion_needs_enough_free_space() {
    assert_eq!(enough_space(0, 0), Ok(()));
    assert_eq!(enough_space(5_000_000, 5_000_000), Ok(()));
    let error = enough_space(2_400_000_000, 300_000_001).unwrap_err();
    assert!(error.contains("301 MB free"), "{error}");
    assert!(error.contains("2400 MB"), "{error}");
}
