// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Migration, identity conflicts and recovery across library restarts.

use super::*;
use crate::showfiles::trash::{restore_trashed_showfile_in_root, trash_showfile_in_root};

/// Write a legacy draft without a saved revision.
fn legacy(root: &Path, name: &str) -> PathBuf {
    let folder = root.join(format!("{name}.nightfall-show"));
    fs::create_dir_all(folder.join("draft")).unwrap();
    fs::write(folder.join("draft/showfile.json"), b"draft").unwrap();
    folder
}

/// Read one uniquely resolved identity after reopening the library.
fn identity(root: &Path, name: Option<&str>) -> ShowfileId {
    Library::open(root)
        .unwrap()
        .lookup(name)
        .unwrap()
        .unwrap()
        .show
        .id
}

/// A crash after the manifest write resumes with the same ID. A UUID-shaped legacy
/// display name has no special meaning, and saves remain byte-for-byte intact.
#[test]
fn interrupted_upgrade_resumes_without_touching_saves() {
    let root = tempfile::tempdir().unwrap();
    let name = ShowfileId::allocate().to_string();
    legacy(root.path(), &name);
    let original = legacy(root.path(), "default");
    let show = ShowManifest::new("default".into());
    show.write(&original).unwrap();
    fs::create_dir_all(original.join("revisions/one")).unwrap();
    fs::write(original.join("revisions/one/manifest.json"), b"original").unwrap();
    assert_eq!(identity(root.path(), None), show.id);
    let other = identity(root.path(), Some(&name));
    assert_ne!(other.to_string(), name);
    assert_eq!(
        fs::read(root.path().join(folder(other)).join("draft/showfile.json")).unwrap(),
        b"draft"
    );
    let moved = root.path().join(folder(show.id));
    assert_eq!(
        fs::read(moved.join("revisions/one/manifest.json")).unwrap(),
        b"original"
    );
    fs::rename(&moved, root.path().join("wrong.nightfall-show")).unwrap();
    assert_eq!(identity(root.path(), None), show.id);
    assert!(moved.exists());
    fs::remove_file(moved.join("manifest.json")).unwrap();
    assert!(
        Library::open(root.path())
            .unwrap()
            .lookup(None)
            .unwrap()
            .is_none()
    );
    assert!(!moved.join("manifest.json").exists());
}

/// Restoring under another name keeps the deleted UUID without retargeting the new default.
#[test]
fn default_recreation_and_restore_keep_independent_histories() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    legacy(root, "default");
    let original = identity(root, None);
    let deleted = trash_showfile_in_root(root, original, 1).unwrap();
    let staging = tempfile::tempdir_in(root).unwrap();
    Library::open(root)
        .unwrap()
        .publish(staging.path(), "default", None)
        .unwrap();
    let new = identity(root, None);
    assert_ne!(new, original);
    assert!(trash_showfile_in_root(root, original, 2).is_err());
    assert_eq!(identity(root, None), new);
    restore_trashed_showfile_in_root(root, &deleted, Some("Earlier")).unwrap();
    assert_eq!(identity(root, Some("Earlier")), original);
    assert_eq!(identity(root, None), new);
}

/// A legacy trash entry receives an identity on discovery and keeps it across a restart
/// even if another show with the original name is created before restoration.
#[test]
fn legacy_trash_entries_migrate_independently() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let deleted = root.join("trash/deletion");
    legacy(&deleted, "Tour");
    fs::write(
        deleted.join("trash-entry.json"),
        br#"{"showfile_name":"Tour","deleted_at_ms":1}"#,
    )
    .unwrap();
    legacy(root, "tour");
    let active_id = identity(root, Some("Tour"));
    let listed = crate::showfiles::trash::list_deleted_showfiles_in_root(root, 2).unwrap();
    assert_eq!(listed[0].restore_name, "Tour (2)");
    let old_id = identity(&deleted, Some("Tour"));
    assert_ne!(old_id, active_id);
    assert!(restore_trashed_showfile_in_root(root, "deletion", None).is_err());
    assert_eq!(identity(&deleted, Some("Tour")), old_id);
    restore_trashed_showfile_in_root(root, "deletion", Some("Earlier")).unwrap();
    assert_eq!(identity(root, Some("Earlier")), old_id);
    assert_eq!(identity(root, Some("Tour")), active_id);
}

/// An occupied destination and then a second copy must never cause an arbitrary winner.
#[test]
fn conflicts_preserve_every_folder() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let source = legacy(root, "Tour");
    let show = ShowManifest::new("Tour".into());
    show.write(&source).unwrap();
    let target = root.join(folder(show.id));
    fs::create_dir(&target).unwrap();
    assert!(Library::open(root).unwrap().lookup(Some("Tour")).is_err());
    assert!(source.is_dir() && target.is_dir());
    show.write(&target).unwrap();
    let library = Library::open(root).unwrap();
    assert_eq!(library.entries.len(), 2);
    assert!(library.entries.iter().all(|entry| entry.conflict));
    assert_ne!(library.entries[0].label, library.entries[1].label);
    assert!(library.lookup(Some("Tour")).is_err());
    assert!(source.join("draft/showfile.json").is_file());
}

/// Only presentation labels get a suffix, extended far enough to distinguish shared prefixes.
#[test]
fn case_collisions_extend_the_id_prefix() {
    let root = tempfile::tempdir().unwrap();
    for (n, name) in [(1, "Tour"), (2, "TOUR")] {
        let mut show = ShowManifest::new(name.into());
        show.id = format!("01234567-{n}000-4000-8000-000000000000")
            .parse()
            .unwrap();
        show.write(&legacy(root.path(), &format!("copy{n}")))
            .unwrap();
    }
    let library = Library::open(root.path()).unwrap();
    assert!(library.lookup(Some("tour")).is_err());
    assert!(library.check_name("tour").is_err());
    for entry in &library.entries {
        assert_eq!(
            entry.label,
            format!("{} ({})", entry.show.name, &entry.show.id.digits()[..9])
        );
        assert_eq!(
            ShowManifest::read(&entry.path).unwrap().unwrap().name,
            entry.show.name
        );
    }
}

/// An explicit import only rewrites the chosen copy, preserving both revision histories.
#[test]
fn independent_copy_repair_is_addressed_by_folder_and_id() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    legacy(root, "Tour");
    let id = identity(root, Some("Tour"));
    let copy = legacy(root, "copy");
    ShowManifest::read(&root.join(folder(id)))
        .unwrap()
        .unwrap()
        .write(&copy)
        .unwrap();
    let mut request = nightfall_showfile::ShowfileRepair {
        id,
        folder: "copy.nightfall-show".into(),
        name: "tour".into(),
        independent_copy: true,
    };
    assert!(Library::open(root).unwrap().repair(&request).is_err());
    request.name = "Second".into();
    Library::open(root).unwrap().repair(&request).unwrap();
    assert_eq!(identity(root, Some("Tour")), id);
    let second = identity(root, Some("Second"));
    assert_ne!(second, id);
    assert!(
        root.join(folder(second))
            .join("draft/showfile.json")
            .is_file()
    );
    assert!(Library::open(root).unwrap().repair(&request).is_err());
}

/// Renaming a default or resolving a name collision never changes which folder a
/// client selected. If the new name is already taken, neither manifest changes.
#[test]
fn rename_preserves_the_default_and_rechecks_names() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    legacy(root, "default");
    legacy(root, "Tour");
    let id = identity(root, None);
    let mut request = nightfall_showfile::ShowfileRepair {
        id,
        folder: folder(id),
        name: "TOUR".into(),
        independent_copy: false,
    };
    assert!(Library::open(root).unwrap().repair(&request).is_err());
    assert_eq!(identity(root, Some("default")), id);
    request.name = "Summer".into();
    Library::open(root).unwrap().repair(&request).unwrap();
    assert_eq!(identity(root, Some("Summer")), id);
    assert_eq!(identity(root, None), id);
    let staging = tempfile::tempdir_in(root).unwrap();
    Library::open(root)
        .unwrap()
        .publish(staging.path(), "default", None)
        .unwrap();
    assert_ne!(identity(root, Some("default")), id);
    assert_eq!(identity(root, None), id);
}
