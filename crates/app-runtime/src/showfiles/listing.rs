// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::{
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use nightfall_showfile::ShowfileRevisionSelection;
use nightfall_showfile_storage::{Manifest, ShowStorage, read_current_showfile_manifest_from_dir};
use serde::Serialize;

use super::{
    conversion::PendingConversion,
    paths::{
        DEFAULT_SHOWFILE_NAME, SHOWFILE_FOLDER_EXTENSION, draft_dir_in_show,
        library_showfile_dir_path, showfile_folder_name, showfile_name_from_dir,
        showfile_name_stem, showfile_snapshot_path_in_dir,
    },
    trash::DeletedShowfile,
};

/// Validation state reported by metadata-only showfile discovery.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum AvailableShowfileValidationStatus {
    /// Snapshot contents have not been parsed during discovery.
    Unchecked,
}

/// Metadata for a showfile available in the app data directory.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(super) struct AvailableShowfile {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) has_saved_snapshot: bool,
    pub(super) modified_ms: Option<u64>,
    pub(super) validation_status: AvailableShowfileValidationStatus,
    pub(super) draft: Option<AvailableShowfileDraft>,
    pub(super) revisions: Vec<AvailableShowfileRevision>,
}

/// Metadata for a single recoverable draft available for a showfile.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(super) struct AvailableShowfileDraft {
    pub(super) showfile_name: String,
    pub(super) name: String,
    pub(super) path: String,
    pub(super) modified_ms: Option<u64>,
    pub(super) saved_modified_ms: Option<u64>,
    pub(super) validation_status: AvailableShowfileValidationStatus,
}

/// Metadata for a restorable showfile backup revision.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(super) struct AvailableShowfileRevision {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) modified_ms: Option<u64>,
    pub(super) validation_status: AvailableShowfileValidationStatus,
}

/// Response returned by the available showfiles HTTP endpoint.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(super) struct AvailableShowfilesResponse {
    pub(super) showfiles: Vec<AvailableShowfile>,
    /// Recently deleted shows that can still be restored.
    pub(super) trash: Vec<DeletedShowfile>,
    /// Shows of an earlier version that are waiting to be converted, if there are any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) conversion: Option<PendingConversion>,
}

/// Response returned by the targeted available-draft endpoint.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(super) struct AvailableShowfileDraftResponse {
    pub(super) draft: Option<AvailableShowfileDraft>,
}

/// Read manifests once per listing. A failed scan still leaves the draft discoverable.
fn listed_storage(path: &Path) -> Option<ShowStorage> {
    if !ShowStorage::is_show(path) {
        return None;
    }
    super::open::open_storage(path)
        .map_err(|error| {
            tracing::warn!("Could not list saves. Checking the draft alone: {error}");
        })
        .ok()
}

/// Discover the shows in a root directory.
///
/// A show is listed when it has a save or a draft. Only manifests are read, so a damaged save
/// still appears and is reported when it is opened. That holds for a show whose saves are all
/// unreadable too: its folder keeps its name taken, so the list has to show what holds it.
pub(super) fn list_available_showfiles_in_root(
    root: &Path,
) -> Result<Vec<AvailableShowfile>, String> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(format!(
                "failed to read showfile directory {}: {}",
                root.display(),
                error
            ));
        }
    };

    let mut showfiles = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            format!(
                "failed to read showfile directory entry in {}: {}",
                root.display(),
                error
            )
        })?;
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if file_name.starts_with('.')
            || !file_name.ends_with(&format!(".{SHOWFILE_FOLDER_EXTENSION}"))
            || !path.is_dir()
        {
            continue;
        }
        let name = showfile_name_from_dir(&path)?;
        let storage = listed_storage(&path);
        let saved = storage.as_ref().and_then(ShowStorage::newest);
        let draft = available_showfile_draft_from_dir(&name, &path, saved)?;
        let unreadable = storage
            .as_ref()
            .is_some_and(|show| !show.damaged().is_empty());
        if saved.is_none() && draft.is_none() && !unreadable {
            continue;
        }
        showfiles.push(AvailableShowfile {
            revisions: list_showfile_revisions(&name, storage.as_ref()),
            name,
            path: path.display().to_string(),
            has_saved_snapshot: saved.is_some() || unreadable,
            modified_ms: saved.map(|(_, manifest)| manifest.timestamp_ms),
            validation_status: AvailableShowfileValidationStatus::Unchecked,
            draft,
        });
    }
    sort_available_showfiles(&mut showfiles);
    Ok(showfiles)
}

/// Discover the recoverable draft relevant to one showfile name.
pub(super) fn available_showfile_draft_for_name_in_root(
    root: &Path,
    requested_name: &str,
) -> Result<Option<AvailableShowfileDraft>, String> {
    let name = showfile_name_stem(Some(requested_name))?;
    let show_dir = root.join(showfile_folder_name(Some(&name))?);
    available_showfile_draft_from_dir(
        &name,
        &show_dir,
        listed_storage(&show_dir)
            .as_ref()
            .and_then(ShowStorage::newest),
    )
}

/// Return draft metadata for a show folder when its draft holds more than the newest save.
fn available_showfile_draft_from_dir(
    showfile_name: &str,
    show_dir: &Path,
    saved: Option<(&str, &Manifest)>,
) -> Result<Option<AvailableShowfileDraft>, String> {
    let draft_dir = draft_dir_in_show(show_dir);
    let snapshot_path = showfile_snapshot_path_in_dir(&draft_dir);
    if !snapshot_path.is_file() {
        return Ok(None);
    }
    let manifest = read_current_showfile_manifest_from_dir(&draft_dir).ok();
    if manifest.as_ref().is_some_and(|manifest| {
        manifest.is_clean_draft_of(
            saved.map(|(id, _)| id),
            saved.map(|(_, save)| save.state_hash.as_str()),
        )
    }) {
        return Ok(None);
    }
    let modified_ms = snapshot_modified_ms(&snapshot_path);
    Ok(Some(AvailableShowfileDraft {
        showfile_name: showfile_name.to_string(),
        name: showfile_folder_name(Some(showfile_name))?,
        path: draft_dir.display().to_string(),
        modified_ms: manifest
            .as_ref()
            .map(|manifest| manifest.updated_at_unix_ms())
            .or(modified_ms),
        saved_modified_ms: saved.map(|(_, save)| save.timestamp_ms),
        validation_status: AvailableShowfileValidationStatus::Unchecked,
    }))
}

/// Sort available showfiles with the default show first and names stable after that.
fn sort_available_showfiles(showfiles: &mut [AvailableShowfile]) {
    showfiles.sort_by(|left, right| {
        (
            left.name != DEFAULT_SHOWFILE_NAME,
            left.name.to_ascii_lowercase(),
            &left.name,
        )
            .cmp(&(
                right.name != DEFAULT_SHOWFILE_NAME,
                right.name.to_ascii_lowercase(),
                &right.name,
            ))
    });
}

/// Return the earlier saves of one show folder in newest-first order.
fn list_showfile_revisions(
    name: &str,
    storage: Option<&ShowStorage>,
) -> Vec<AvailableShowfileRevision> {
    let Some(storage) = storage else {
        return Vec::new();
    };
    earlier_saves(name, storage)
        .into_iter()
        .map(|(name, path, time)| AvailableShowfileRevision {
            name,
            path: path.display().to_string(),
            modified_ms: Some(time),
            validation_status: AvailableShowfileValidationStatus::Unchecked,
        })
        .collect()
}

/// Return the filesystem modification timestamp for a snapshot when available.
fn snapshot_modified_ms(snapshot_path: &Path) -> Option<u64> {
    snapshot_path
        .metadata()
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
}

/// Return the name clients use for an earlier save of the show called `show_name`: the show's
/// name, the local save time and the save's number.
pub(super) fn revision_name(show_name: &str, manifest: &Manifest) -> String {
    let time = i64::try_from(manifest.timestamp_ms)
        .ok()
        .and_then(|time| jiff::Timestamp::from_millisecond(time).ok())
        .unwrap_or_default()
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .strftime("%Y%m%d-%H%M%S");
    format!(
        "{show_name}-{time}-{}.{SHOWFILE_FOLDER_EXTENSION}",
        manifest.sequence
    )
}

/// List the earlier revisions of a show, newest first, as display name, path and save time.
///
/// Names carry the save time and the save's sequence number, which keeps two saves within one
/// second apart. Only manifests are read, so a damaged save still appears here and is reported
/// when it is opened. When the show's latest save cannot be read at all, the newest save that
/// can is an earlier save too.
pub(super) fn revisions(root: &Path) -> Result<Vec<(String, PathBuf, u64)>, String> {
    if !ShowStorage::is_show(root) {
        return Ok(Vec::new());
    }
    let name = showfile_name_from_dir(root)?;
    let storage = super::open::open_storage(root)?;
    Ok(earlier_saves(&name, &storage))
}

/// Include the newest readable save when a later manifest is damaged.
fn earlier_saves(name: &str, storage: &ShowStorage) -> Vec<(String, PathBuf, u64)> {
    let mut revisions = vec![];
    let latest_is_listed = usize::from(storage.unreadable_latest().is_none());
    for (_, manifest, folder) in storage.saves().rev().skip(latest_is_listed) {
        revisions.push((revision_name(name, manifest), folder, manifest.timestamp_ms));
    }
    revisions
}

/// Resolve the folder of a selected earlier save without changing the show.
pub(super) fn resolve_showfile_revision_directory(
    selection: &ShowfileRevisionSelection,
) -> Result<PathBuf, String> {
    let showfile_name = showfile_name_stem(Some(&selection.showfile_name))?;
    let parsed_selection = ShowfileRevisionSelection::from_revision_name(&selection.revision_name)?;
    if parsed_selection.showfile_name != showfile_name {
        return Err(format!(
            "showfile revision {} does not belong to {showfile_name}",
            selection.revision_name
        ));
    }
    let show_data_dir = library_showfile_dir_path(Some(&showfile_name))?;
    let revision_stem = showfile_name_stem(Some(&selection.revision_name))?;
    let revision_name = format!("{revision_stem}.{SHOWFILE_FOLDER_EXTENSION}");
    revisions(&show_data_dir)?
        .into_iter()
        .find(|(name, _, _)| *name == revision_name)
        .map(|(_, path, _)| path)
        .ok_or_else(|| format!("showfile revision not found: {revision_name}"))
}
