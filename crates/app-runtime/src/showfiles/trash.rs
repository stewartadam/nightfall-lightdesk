// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Recoverable showfile deletion.
//!
//! Deleting a show moves its saved folder, working draft, and backup revisions into one trash
//! entry that keeps the original UUID folder and records the deletion separately.
//! Restoring moves those folders back. Entries expire after [`SHOWFILE_TRASH_RETENTION`] and are
//! purged the next time the trash is listed or another show is deleted.

use std::{
    path::{Component, Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use jiff::ZonedDateTime;
use serde::{Deserialize, Serialize};

use super::paths::{
    SHOWFILE_TRASH_DIR, free_showfile_name_in_root, showfile_name_stem,
    validate_new_showfile_name_in_root,
};

/// How long a deleted show stays recoverable before it is purged.
pub(super) const SHOWFILE_TRASH_RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Metadata file written at the root of every trash entry.
const SHOWFILE_TRASH_ENTRY_FILENAME: &str = "trash-entry.json";

/// Persisted description of one deleted show.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct ShowfileTrashEntryMetadata {
    /// Logical showfile name the entry restores to.
    #[serde(alias = "showfileName")]
    showfile_name: String,
    /// Wall-clock deletion time in milliseconds since the Unix epoch.
    #[serde(alias = "deletedAtMs")]
    deleted_at_ms: u64,
    /// Whether the entry holds a show as it was before its conversion to the current layout.
    #[serde(default)]
    before_conversion: bool,
}

/// A recoverable deleted show as presented by the showfile listing endpoint.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(super) struct DeletedShowfile {
    /// Trash entry folder name used to restore this show.
    pub(super) id: String,
    /// Identifies the original show independently of the deletion and its label.
    pub(super) showfile_id: Option<nightfall::prelude::ShowfileId>,
    /// Logical showfile name the entry restores to.
    pub(super) name: String,
    /// Display-only label for distinguishing deletions with the same name.
    pub(super) label: String,
    /// Wall-clock deletion time in milliseconds since the Unix epoch.
    pub(super) deleted_at_ms: u64,
    /// Time after which the entry is purged, in milliseconds since the Unix epoch.
    pub(super) expires_at_ms: u64,
    /// Name the show can be restored under: its own while that is free, otherwise the next
    /// free numbered name.
    pub(super) restore_name: String,
    /// Whether the entry holds a show as it was before its conversion to the current layout.
    pub(super) before_conversion: bool,
}

/// Return the current wall-clock time in milliseconds since the Unix epoch.
pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Resolve the trash folder under a showfile root.
fn trash_root_dir(root: &Path) -> PathBuf {
    root.join(SHOWFILE_TRASH_DIR)
}

/// Failure to move a set of show folders between two roots.
struct MoveFoldersError {
    message: String,
    /// Whether every folder moved before the failure was put back where it came from.
    rolled_back: bool,
}

/// Move folders between two roots, rolling completed moves back if a later move fails.
fn move_relative_paths(
    relative_paths: &[PathBuf],
    from_root: &Path,
    to_root: &Path,
) -> Result<(), MoveFoldersError> {
    for (index, relative) in relative_paths.iter().enumerate() {
        let source = from_root.join(relative);
        let destination = to_root.join(relative);
        let result = destination
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::rename(&source, &destination));
        if let Err(error) = result {
            let mut rolled_back = true;
            for moved in relative_paths[..index].iter().rev() {
                if let Err(rollback_error) =
                    std::fs::rename(to_root.join(moved), from_root.join(moved))
                {
                    rolled_back = false;
                    tracing::error!(
                        "Failed to roll back showfile move of {}: {}",
                        moved.display(),
                        rollback_error
                    );
                }
            }
            return Err(MoveFoldersError {
                message: format!(
                    "failed to move {} to {}: {}",
                    source.display(),
                    destination.display(),
                    error
                ),
                rolled_back,
            });
        }
    }
    Ok(())
}

/// Allocate a unique, human-readable trash entry folder name for a show.
fn next_trash_entry_id(trash_root: &Path, showfile_name: &str) -> Result<String, String> {
    let timestamp = ZonedDateTime::now().strftime("%Y%m%d-%H%M%S").to_string();
    (0..1000)
        .map(|sequence| match sequence {
            0 => format!("{showfile_name}-{timestamp}"),
            _ => format!("{showfile_name}-{timestamp}-{sequence}"),
        })
        .find(|candidate| !trash_root.join(candidate).exists())
        .ok_or_else(|| format!("failed to allocate a trash entry for {showfile_name}"))
}

/// Move a show's folder, with its saves, assets and draft, into a new trash entry.
///
/// Returns the trash entry id. Fails without changing anything when the show has no stored
/// folders.
pub(super) fn trash_showfile_in_root(
    root: &Path,
    id: nightfall::prelude::ShowfileId,
    deleted_at_ms: u64,
) -> Result<String, String> {
    let library = super::library::Library::open(root)?;
    let entry = library.by_id(id)?;
    let showfile_name = entry.show.name.clone();
    let relative_paths = [PathBuf::from(entry.path.file_name().unwrap())];

    let trash_root = trash_root_dir(root);
    std::fs::create_dir_all(&trash_root).map_err(|error| {
        format!(
            "failed to create showfile trash directory {}: {}",
            trash_root.display(),
            error
        )
    })?;
    let entry_id = next_trash_entry_id(&trash_root, &showfile_name)?;
    let entry_dir = trash_root.join(&entry_id);
    std::fs::create_dir(&entry_dir).map_err(|error| {
        format!(
            "failed to create showfile trash entry {}: {}",
            entry_dir.display(),
            error
        )
    })?;
    let metadata = ShowfileTrashEntryMetadata {
        showfile_name: showfile_name.clone(),
        deleted_at_ms,
        before_conversion: false,
    };
    let write_metadata = serde_json::to_vec_pretty(&metadata)
        .map_err(|error| error.to_string())
        .and_then(|bytes| {
            std::fs::write(entry_dir.join(SHOWFILE_TRASH_ENTRY_FILENAME), bytes)
                .map_err(|error| error.to_string())
        });
    let moved = write_metadata
        .map_err(|message| MoveFoldersError {
            message,
            rolled_back: true,
        })
        .and_then(|()| move_relative_paths(&relative_paths, root, &entry_dir));
    match moved {
        Ok(()) => Ok(entry_id),
        Err(error) if error.rolled_back => {
            let _ = std::fs::remove_dir_all(&entry_dir);
            Err(format!(
                "failed to delete showfile {showfile_name}: {}",
                error.message
            ))
        }
        // Keep the partially filled entry so its folders stay recoverable from Recently deleted.
        Err(error) => Err(format!(
            "failed to delete showfile {showfile_name}: {}. Some of its folders remain in \
             Recently deleted.",
            error.message
        )),
    }
}

/// Move the folders of a show that was just converted into a new trash entry, where the show
/// stays restorable as it was before its conversion.
///
/// `folders` are relative to `old_root`, the data directory of the earlier layout, and keep
/// those relative places inside the entry. Folders that are already gone are skipped, so a
/// conversion that was interrupted here can finish. Returns the trash entry id.
pub(super) fn trash_show_before_conversion(
    root: &Path,
    old_root: &Path,
    showfile_name: &str,
    folders: &[PathBuf],
    deleted_at_ms: u64,
) -> Result<String, String> {
    let remaining: Vec<PathBuf> = folders
        .iter()
        .filter(|folder| old_root.join(folder).exists())
        .cloned()
        .collect();
    let trash_root = trash_root_dir(root);
    let entry_id = next_trash_entry_id(&trash_root, showfile_name)?;
    let entry_dir = trash_root.join(&entry_id);
    let metadata = ShowfileTrashEntryMetadata {
        showfile_name: showfile_name.to_owned(),
        deleted_at_ms,
        before_conversion: true,
    };
    let bytes = serde_json::to_vec_pretty(&metadata).map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&entry_dir)
        .and_then(|()| std::fs::write(entry_dir.join(SHOWFILE_TRASH_ENTRY_FILENAME), bytes))
        .map_err(|error| {
            format!(
                "failed to create showfile trash entry {}: {}",
                entry_dir.display(),
                error
            )
        })?;
    match move_relative_paths(&remaining, old_root, &entry_dir) {
        Ok(()) => Ok(entry_id),
        Err(error) => {
            if error.rolled_back {
                let _ = std::fs::remove_dir_all(&entry_dir);
            }
            Err(format!(
                "failed to move the original of {showfile_name} to Recently deleted: {}",
                error.message
            ))
        }
    }
}

/// Resolve an existing trash entry folder from an id supplied by a client.
fn trash_entry_dir(root: &Path, entry_id: &str) -> Result<PathBuf, RestoreError> {
    let mut components = Path::new(entry_id).components();
    let is_single_name = matches!(components.next(), Some(Component::Normal(_)))
        && components.next().is_none()
        && !entry_id.contains(['/', '\\']);
    let entry_dir = trash_root_dir(root).join(entry_id);
    if !is_single_name || entry_id.contains('\0') {
        return Err(RestoreError::InvalidEntry);
    }
    if !entry_dir
        .join(SHOWFILE_TRASH_ENTRY_FILENAME)
        .try_exists()
        .map_err(|error| error.to_string())?
    {
        return Err(RestoreError::MissingEntry);
    }
    Ok(entry_dir)
}

/// Read the metadata stored in a trash entry folder.
fn read_trash_entry_metadata(entry_dir: &Path) -> Result<ShowfileTrashEntryMetadata, String> {
    let path = entry_dir.join(SHOWFILE_TRASH_ENTRY_FILENAME);
    let bytes = std::fs::read(&path)
        .map_err(|error| format!("failed to read {}: {}", path.display(), error))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| format!("failed to parse {}: {}", path.display(), error))
}

/// Why a deleted show could not be restored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RestoreError {
    InvalidEntry,
    MissingEntry,
    /// A show with the entry's name exists. `free_name` is the first numbered name nothing uses.
    NameTaken {
        name: String,
        free_name: String,
    },
    /// Anything else, described for the operator.
    Other(String),
}

impl std::fmt::Display for RestoreError {
    /// Describes the failure for the operator, with both ways out of a taken name.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NameTaken { name, free_name } => write!(
                formatter,
                "A show named \"{name}\" already exists. Delete or rename that show, or restore \
                 this one as \"{free_name}\"."
            ),
            Self::Other(message) => formatter.write_str(message),
            Self::InvalidEntry => formatter.write_str("Invalid deleted show identifier"),
            Self::MissingEntry => formatter.write_str("Deleted show not found"),
        }
    }
}

impl From<String> for RestoreError {
    /// Wraps a plain failure description.
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

/// Move a trash entry's show back into the showfile root and remove the entry.
///
/// An entry that holds a show in the layout of an earlier version is converted instead, and the
/// entry stays until it expires.
///
/// The show comes back under `restore_as` when given, and under its own name otherwise. Returns
/// the name it was restored under. A name that another show uses is never overwritten: the error
/// carries the next free name to offer.
pub(super) fn restore_trashed_showfile_in_root(
    root: &Path,
    entry_id: &str,
    restore_as: Option<&str>,
) -> Result<String, RestoreError> {
    let entry_dir = trash_entry_dir(root, entry_id)?;
    let metadata = read_trash_entry_metadata(&entry_dir)?;
    let original_name = showfile_name_stem(Some(&metadata.showfile_name))?;
    let showfile_name = showfile_name_stem(Some(restore_as.unwrap_or(&original_name)))?;
    if validate_new_showfile_name_in_root(root, Some(&showfile_name)).is_err() {
        return Err(RestoreError::NameTaken {
            free_name: free_showfile_name_in_root(root, &original_name)?,
            name: showfile_name,
        });
    }

    // An entry that holds the show in the layout of an earlier version is converted into place
    // and stays in the trash as it is until it expires.
    let old_show = super::conversion::old_shows(&entry_dir)?
        .into_iter()
        .find(|show| show.name == original_name);
    if let Some(old_show) = old_show {
        super::conversion::convert_old_show(&entry_dir, &old_show, root, &showfile_name)?;
        return Ok(showfile_name);
    }
    // Acquire the root before the deletion, in the same order as discovery.
    let library = super::library::Library::open(root)?;
    let deleted = super::library::Library::open(&entry_dir)?;
    let [entry] = deleted.entries.as_slice() else {
        return Err(format!(
            "The deleted show \"{original_name}\" has missing or ambiguous files."
        )
        .into());
    };
    if entry.conflict {
        return Err("Repair the deleted show's folder before restoring it."
            .to_owned()
            .into());
    }
    library.publish(&entry.path, &showfile_name, Some(entry.show.id))?;
    drop(deleted);
    if let Err(error) = std::fs::remove_dir_all(&entry_dir) {
        tracing::warn!(
            "Failed to remove restored showfile trash entry {}: {}",
            entry_dir.display(),
            error
        );
    }
    Ok(showfile_name)
}

/// Remove every trash entry, including unreadable ones.
pub(super) fn empty_showfile_trash_in_root(root: &Path) -> Result<(), String> {
    let trash_root = trash_root_dir(root);
    match std::fs::remove_dir_all(&trash_root) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "failed to empty showfile trash {}: {}",
            trash_root.display(),
            error
        )),
    }
}

/// Purge expired entries and return the remaining recoverable shows, newest deletion first.
///
/// Entries whose metadata cannot be read are skipped rather than purged so a damaged entry is
/// never removed by an automatic cleanup; emptying the trash still removes it.
pub(super) fn list_deleted_showfiles_in_root(
    root: &Path,
    now_ms: u64,
) -> Result<Vec<DeletedShowfile>, String> {
    let trash_root = trash_root_dir(root);
    let entries = match std::fs::read_dir(&trash_root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(format!(
                "failed to read showfile trash {}: {}",
                trash_root.display(),
                error
            ));
        }
    };

    let retention_ms = SHOWFILE_TRASH_RETENTION.as_millis() as u64;
    let library = super::library::Library::open(root)?;
    let mut deleted = Vec::new();
    let mut groups = std::collections::HashMap::<String, Vec<usize>>::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            format!(
                "failed to read showfile trash entry in {}: {}",
                trash_root.display(),
                error
            )
        })?;
        let Some(id) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Ok(metadata) = read_trash_entry_metadata(&entry.path()) else {
            continue;
        };
        let expires_at_ms = metadata.deleted_at_ms.saturating_add(retention_ms);
        if expires_at_ms <= now_ms {
            if let Err(error) = std::fs::remove_dir_all(entry.path()) {
                tracing::warn!(
                    "Failed to purge expired showfile trash entry {}: {}",
                    entry.path().display(),
                    error
                );
            }
            continue;
        }
        let showfile_id =
            if !metadata.before_conversion && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                let deleted = super::library::Library::open(&entry.path())?;
                match deleted.entries.as_slice() {
                    [entry] if !entry.conflict => Some(entry.show.id),
                    _ => None,
                }
            } else {
                None
            };
        groups
            .entry(metadata.showfile_name.to_lowercase())
            .or_default()
            .push(deleted.len());
        deleted.push(DeletedShowfile {
            id,
            showfile_id,
            label: metadata.showfile_name.clone(),
            restore_name: library
                .free_name(&metadata.showfile_name)
                .unwrap_or_else(|_| metadata.showfile_name.clone()),
            name: metadata.showfile_name,
            deleted_at_ms: metadata.deleted_at_ms,
            expires_at_ms,
            before_conversion: metadata.before_conversion,
        });
    }
    for group in groups.values().filter(|group| group.len() > 1) {
        let ids: Vec<_> = group
            .iter()
            .filter_map(|&i| deleted[i].showfile_id)
            .collect();
        for &index in group {
            let entry = &mut deleted[index];
            entry.label = match entry.showfile_id {
                Some(id) if ids.iter().filter(|&&other| other == id).count() == 1 => {
                    super::library::distinct_label(&entry.name, id, &ids)
                }
                // Only the deletion event distinguishes repeated or legacy snapshots.
                _ => entry.id.clone(),
            };
        }
    }
    deleted.sort_by(|left, right| {
        right
            .deleted_at_ms
            .cmp(&left.deleted_at_ms)
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Create a show folder with a marker file so moves can be verified by content.
    fn write_show_dir(path: &Path, marker: &str) {
        std::fs::create_dir_all(path).unwrap();
        std::fs::write(path.join("showfile.json.gz"), marker).unwrap();
    }

    /// Read back the marker written by [`write_show_dir`].
    fn read_marker(path: &Path) -> String {
        std::fs::read_to_string(path.join("showfile.json.gz")).unwrap()
    }

    /// Resolve a migrated folder by its manifest name in either scope.
    fn show(root: &Path, name: &str) -> PathBuf {
        crate::showfiles::paths::library_path(root, Some(name)).unwrap()
    }

    /// Select the fixture by its identity before deleting it.
    fn delete(root: &Path, name: &str, time: u64) -> Result<String, String> {
        let id = crate::showfiles::library::Library::open(root)?
            .lookup(Some(name))?
            .ok_or("missing fixture")?
            .show
            .id;
        trash_showfile_in_root(root, id, time)
    }

    /// Lay out a show with a draft, and an unrelated show, under one root.
    fn seed_root(root: &Path) {
        write_show_dir(&root.join("Tour.nightfall-show/revisions/one"), "saved");
        write_show_dir(&root.join("Tour.nightfall-show/draft"), "draft");
        write_show_dir(&root.join("Other.nightfall-show/draft"), "other");
    }

    /// Identical deletion times and case-only name differences still get distinct labels.
    #[test]
    fn trash_labels_distinguish_shows_without_renaming_them() {
        let root = tempfile::tempdir().unwrap();
        seed_root(root.path());
        delete(root.path(), "Tour", 1_000).unwrap();
        let staging = tempfile::tempdir_in(root.path()).unwrap();
        write_show_dir(&staging.path().join("draft"), "second");
        crate::showfiles::library::Library::open(root.path())
            .unwrap()
            .publish(staging.path(), "tour", None)
            .unwrap();
        delete(root.path(), "tour", 1_000).unwrap();
        let rows = list_deleted_showfiles_in_root(root.path(), 1_001).unwrap();
        assert_eq!(rows.len(), 2);
        assert_ne!(rows[0].showfile_id, rows[1].showfile_id);
        for row in rows {
            assert_eq!(row.restore_name, row.name);
            assert_eq!(
                row.label,
                format!("{} ({})", row.name, &row.showfile_id.unwrap().digits()[..8])
            );
        }
    }

    /// Deleting moves the show's folder with its saves and draft and leaves other shows alone.
    #[test]
    fn trash_moves_the_whole_show_folder() {
        let root = tempfile::tempdir().unwrap();
        seed_root(root.path());

        let id = delete(root.path(), "Tour", 1_000).unwrap();

        assert!(!root.path().join("Tour.nightfall-show").exists());
        let entry = root.path().join("trash").join(&id);
        assert_eq!(
            read_marker(&show(&entry, "Tour").join("revisions/one")),
            "saved"
        );
        assert_eq!(read_marker(&show(&entry, "Tour").join("draft")), "draft");
        assert_eq!(
            read_marker(&show(root.path(), "Other").join("draft")),
            "other"
        );
    }

    /// Deleting a show that has no stored folders fails without creating a trash entry.
    #[test]
    fn trash_rejects_missing_shows() {
        let root = tempfile::tempdir().unwrap();
        assert!(
            trash_showfile_in_root(
                root.path(),
                nightfall::prelude::ShowfileId::allocate(),
                1_000
            )
            .is_err()
        );
        assert!(!root.path().join("trash").exists());
    }

    /// Restoring puts the show back where it was and removes the trash entry.
    #[test]
    fn restore_round_trips_the_show_folder() {
        let root = tempfile::tempdir().unwrap();
        seed_root(root.path());
        let id = delete(root.path(), "Tour", 1_000).unwrap();

        let restored = restore_trashed_showfile_in_root(root.path(), &id, None).unwrap();

        assert_eq!(restored, "Tour");
        assert_eq!(
            read_marker(&show(root.path(), "Tour").join("revisions/one")),
            "saved"
        );
        assert_eq!(
            read_marker(&show(root.path(), "Tour").join("draft")),
            "draft"
        );
        assert!(!root.path().join("trash").join(&id).exists());
    }

    /// Verify that a show deleted by a build that named the entry's fields in camelCase can still
    /// be restored.
    #[test]
    fn metadata_reads_camel_case_names() {
        let metadata: ShowfileTrashEntryMetadata =
            serde_json::from_str(r#"{"showfileName": "tour", "deletedAtMs": 10}"#)
                .expect("entry should parse");
        assert_eq!(metadata.showfile_name, "tour");
        assert_eq!(metadata.deleted_at_ms, 10);
    }

    /// Restoring never overwrites a show that reused the deleted name. The failure names the
    /// next free name, and restoring under that name keeps both shows.
    #[test]
    fn restore_offers_a_free_name_when_the_name_is_taken() {
        let root = tempfile::tempdir().unwrap();
        seed_root(root.path());
        let id = delete(root.path(), "Tour", 1_000).unwrap();
        write_show_dir(&root.path().join("tour.nightfall-show/draft"), "new");

        let listed = list_deleted_showfiles_in_root(root.path(), 2_000).unwrap();
        assert_eq!(listed[0].restore_name, "Tour (2)");
        let error = restore_trashed_showfile_in_root(root.path(), &id, None).unwrap_err();
        assert_eq!(
            error,
            RestoreError::NameTaken {
                name: "Tour".to_string(),
                free_name: "Tour (2)".to_string(),
            }
        );
        assert!(error.to_string().contains("Delete or rename that show"));
        assert!(root.path().join("trash").join(&id).exists());
        assert_eq!(
            read_marker(&root.path().join("tour.nightfall-show/draft")),
            "new"
        );

        let restored =
            restore_trashed_showfile_in_root(root.path(), &id, Some("Tour (2)")).unwrap();
        assert_eq!(restored, "Tour (2)");
        assert_eq!(
            read_marker(&show(root.path(), "Tour (2)").join("draft")),
            "draft"
        );
        assert_eq!(
            read_marker(&root.path().join("tour.nightfall-show/draft")),
            "new"
        );
        assert!(!root.path().join("trash").join(&id).exists());
    }

    /// Client-supplied ids cannot escape the trash folder.
    #[test]
    fn restore_rejects_path_ids() {
        let root = tempfile::tempdir().unwrap();
        seed_root(root.path());
        delete(root.path(), "Tour", 1_000).unwrap();
        for id in ["..", "../Other.nightfall-show", "a/b", "", "a\\b"] {
            assert!(restore_trashed_showfile_in_root(root.path(), id, None).is_err());
        }
    }

    /// Listing reports expiry times, orders newest first, and purges expired entries.
    #[test]
    fn listing_purges_expired_entries() {
        let root = tempfile::tempdir().unwrap();
        seed_root(root.path());
        let retention_ms = SHOWFILE_TRASH_RETENTION.as_millis() as u64;
        let show_id = |name: &str| {
            crate::showfiles::library::ShowManifest::read(&show(root.path(), name))
                .unwrap()
                .unwrap()
                .id
        };
        let tour = show_id("Tour");
        let other = show_id("Other");
        let old_id = delete(root.path(), "Other", 1_000).unwrap();
        let new_id = delete(root.path(), "Tour", 5_000).unwrap();

        let listed = list_deleted_showfiles_in_root(root.path(), 2_000).unwrap();
        assert_eq!(
            listed,
            vec![
                DeletedShowfile {
                    id: new_id.clone(),
                    showfile_id: Some(tour),
                    label: "Tour".to_string(),
                    name: "Tour".to_string(),
                    deleted_at_ms: 5_000,
                    expires_at_ms: 5_000 + retention_ms,
                    restore_name: "Tour".to_string(),
                    before_conversion: false,
                },
                DeletedShowfile {
                    id: old_id.clone(),
                    showfile_id: Some(other),
                    label: "Other".to_string(),
                    name: "Other".to_string(),
                    deleted_at_ms: 1_000,
                    expires_at_ms: 1_000 + retention_ms,
                    restore_name: "Other".to_string(),
                    before_conversion: false,
                },
            ]
        );

        let listed = list_deleted_showfiles_in_root(root.path(), 1_000 + retention_ms).unwrap();
        assert_eq!(
            listed.iter().map(|entry| &entry.id).collect::<Vec<_>>(),
            [&new_id]
        );
        assert!(!root.path().join("trash").join(old_id).exists());
    }

    /// Emptying the trash removes every entry immediately.
    #[test]
    fn empty_trash_removes_all_entries() {
        let root = tempfile::tempdir().unwrap();
        seed_root(root.path());
        delete(root.path(), "Tour", 1_000).unwrap();

        empty_showfile_trash_in_root(root.path()).unwrap();

        assert!(!root.path().join("trash").exists());
        assert!(
            list_deleted_showfiles_in_root(root.path(), 1_000)
                .unwrap()
                .is_empty()
        );
        empty_showfile_trash_in_root(root.path()).unwrap();
    }
}
