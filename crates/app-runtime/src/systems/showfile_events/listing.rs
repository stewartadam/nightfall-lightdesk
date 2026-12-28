// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::{path::Path, time::UNIX_EPOCH};

use serde::Serialize;

use super::{
    conversion::PendingConversion,
    manifest::read_current_showfile_manifest_from_dir,
    paths::{
        DEFAULT_SHOWFILE_NAME, SHOWFILE_FOLDER_EXTENSION, draft_dir_in_show, showfile_folder_name,
        showfile_name_from_dir, showfile_name_stem, showfile_snapshot_path_in_dir,
    },
    trash::DeletedShowfile,
};

/// Validation state reported by metadata-only showfile discovery.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum AvailableShowfileValidationStatus {
    /// Snapshot contents have not been parsed during discovery.
    Unchecked,
}

/// Metadata for a showfile available in the app data directory.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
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
#[serde(rename_all = "camelCase")]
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
#[serde(rename_all = "camelCase")]
pub(super) struct AvailableShowfileRevision {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) modified_ms: Option<u64>,
    pub(super) validation_status: AvailableShowfileValidationStatus,
}

/// Response returned by the available showfiles HTTP endpoint.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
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
#[serde(rename_all = "camelCase")]
pub(super) struct AvailableShowfileDraftResponse {
    pub(super) draft: Option<AvailableShowfileDraft>,
}

/// What the newest save of a show says about it, read from its manifest alone.
struct SavedShow {
    revision: String,
    state_hash: String,
    saved_ms: u64,
}

/// Read the newest save of a show folder without parsing show data.
fn saved_show(show_dir: &Path) -> Option<SavedShow> {
    if !super::history::managed(show_dir) {
        return None;
    }
    let history = match super::history::open(show_dir) {
        Ok(history) => history,
        Err(error) => {
            tracing::warn!("{error}");
            return None;
        }
    };
    let (revision, manifest) = history.newest()?;
    Some(SavedShow {
        revision: revision.to_owned(),
        state_hash: manifest.state_hash.clone(),
        saved_ms: manifest.timestamp_ms,
    })
}

/// Return whether a show folder holds a save that cannot be read.
fn has_unreadable_save(show_dir: &Path) -> bool {
    super::history::managed(show_dir)
        && super::history::open(show_dir).is_ok_and(|history| !history.damaged().is_empty())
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
        let saved = saved_show(&path);
        let draft = available_showfile_draft_from_dir(&name, &path, saved.as_ref())?;
        let unreadable = saved.is_none() && has_unreadable_save(&path);
        if saved.is_none() && draft.is_none() && !unreadable {
            continue;
        }
        showfiles.push(AvailableShowfile {
            name,
            path: path.display().to_string(),
            has_saved_snapshot: saved.is_some() || unreadable,
            modified_ms: saved.as_ref().map(|saved| saved.saved_ms),
            validation_status: AvailableShowfileValidationStatus::Unchecked,
            draft,
            revisions: list_showfile_revisions(&path),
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
    available_showfile_draft_from_dir(&name, &show_dir, saved_show(&show_dir).as_ref())
}

/// Return draft metadata for a show folder when its draft holds more than the newest save.
fn available_showfile_draft_from_dir(
    showfile_name: &str,
    show_dir: &Path,
    saved: Option<&SavedShow>,
) -> Result<Option<AvailableShowfileDraft>, String> {
    let draft_dir = draft_dir_in_show(show_dir);
    let snapshot_path = showfile_snapshot_path_in_dir(&draft_dir);
    if !snapshot_path.is_file() {
        return Ok(None);
    }
    let manifest = read_current_showfile_manifest_from_dir(&draft_dir).ok();
    if manifest.as_ref().is_some_and(|manifest| {
        manifest.is_clean_draft_of(
            saved.map(|saved| saved.revision.as_str()),
            saved.map(|saved| saved.state_hash.as_str()),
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
        saved_modified_ms: saved.map(|saved| saved.saved_ms),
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
fn list_showfile_revisions(show_data_dir: &Path) -> Vec<AvailableShowfileRevision> {
    let revisions = super::history::revisions(show_data_dir).unwrap_or_else(|error| {
        tracing::warn!(
            "Could not list revisions of {}: {error}",
            show_data_dir.display()
        );
        Vec::new()
    });
    revisions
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
