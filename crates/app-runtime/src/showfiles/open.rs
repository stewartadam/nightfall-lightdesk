// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Select the snapshot to open before building the replacement world.

use std::path::{Path, PathBuf};

use nightfall_show_assets::prelude::*;
use nightfall_showfile_storage::{RevisionContents, ShowStorage};

use crate::showfiles::{
    ShowfileSnapshot,
    paths::{draft_dir_in_show, showfile_snapshot_path_in_dir},
    snapshot::{self, parse_compressed_snapshot},
    validate_showfile_asset_versions,
};

/// Keep the snapshot and the files it names together between validation and
/// draft preparation, even if another save appears while the world starts.
pub(crate) struct DecodedShowfile {
    /// The operator’s choice determines the baseline for unsaved changes.
    pub(super) requested_dir: PathBuf,
    /// The owning show for a save, or the folder to resume or copy.
    pub(super) source_dir: PathBuf,
    pub(super) contents: RevisionContents<ShowfileSnapshot>,
    /// Only a save from the destination show can become the draft’s base.
    pub(super) saved_id: Option<String>,
}

/// Read the show in `requested_dir` and check that this version of Nightfall can open it.
/// For a show folder, use its newest save, or its draft if it has never been saved.
/// Report an unreadable newest save so the operator can choose an earlier one.
///
/// Failure leaves the open show and its autosave destination intact.
/// Checking the contents of each file is a separate step in the Open dialog.
pub(crate) fn read_and_validate_showfile(requested_dir: &Path) -> Result<DecodedShowfile, String> {
    let mut source_dir = requested_dir.to_owned();
    let selected = if ShowStorage::is_show(requested_dir) {
        let storage = open_storage(requested_dir)?;
        if let Some(unreadable) = storage.unreadable_latest() {
            tracing::warn!(
                "The newest save {unreadable} of {} cannot be read. The show was not opened",
                requested_dir.display()
            );
            return Err(if storage.newer(unreadable).is_some() {
                "A newer version of Nightfall made the newest save of this show. Open an earlier save, or update Nightfall."
                    .to_owned()
            } else {
                "The newest save of this show is damaged. Open an earlier save.".to_owned()
            });
        }
        if let Some((id, _)) = storage.newest() {
            let id = id.to_owned();
            Some((storage, id))
        } else {
            source_dir = draft_dir_in_show(requested_dir);
            if !showfile_snapshot_path_in_dir(&source_dir).is_file() {
                return Err("This show has not been saved yet".into());
            }
            None
        }
    } else {
        selected(requested_dir)?
    };
    let (contents, saved_id) = if let Some((storage, id)) = selected {
        source_dir = storage.root().to_owned();
        (decode(&storage, &id)?, Some(id))
    } else {
        let snapshot = snapshot::read_folder_snapshot(&source_dir)?;
        validate_showfile_asset_versions(&snapshot)?;
        let assets = ShowAssets::at(&source_dir)
            .stored()
            .map_err(|error| format!("Cannot read files of {}: {error}", source_dir.display()))?;
        (RevisionContents { snapshot, assets }, None)
    };
    Ok(DecodedShowfile {
        requested_dir: requested_dir.to_owned(),
        source_dir,
        contents,
        saved_id,
    })
}

/// Open a show's saves for reading and report the folders that were left out.
pub(super) fn open_storage(root: &Path) -> Result<ShowStorage, String> {
    let storage = ShowStorage::open(root)
        .map_err(|error| format!("Cannot read the saves of {}: {error}", root.display()))?;
    if !storage.skipped().is_empty() {
        tracing::warn!(
            "Skipped saves of {} without a manifest: {}",
            root.display(),
            storage.skipped().join(", ")
        );
    }
    if !storage.damaged().is_empty() {
        tracing::warn!(
            "Skipped saves of {} with an unreadable manifest: {}",
            root.display(),
            storage.damaged().join(", ")
        );
    }
    Ok(storage)
}

/// Parse and migrate a revision the same way as a standalone show. Its assets are not checked.
pub(super) fn decode(
    storage: &ShowStorage,
    id: &str,
) -> Result<RevisionContents<ShowfileSnapshot>, String> {
    let contents = storage
        .contents(nightfall_showfile_storage::RevisionId::Saved(id))
        .map_err(|e| e.to_string())?;
    Ok(RevisionContents {
        snapshot: parse_compressed_snapshot(&contents.snapshot, id)?,
        assets: contents.assets,
    })
}

/// Resolve a path to the revision it selects: the newest one for a show folder, or a specific
/// one for a path inside its revisions folder. Returns `None` for standalone show folders.
pub(super) fn selected(path: &Path) -> Result<Option<(ShowStorage, String)>, String> {
    let Some((root, id)) = ShowStorage::saved_location(path) else {
        return Ok(None);
    };
    let storage = open_storage(root)?;
    let id = id
        .or_else(|| storage.newest().map(|(id, _)| id))
        .map(str::to_owned)
        .ok_or("This show has not been saved yet")?;
    if storage.manifest(&id).is_err() {
        return Err("This save is no longer available".into());
    }
    Ok(Some((storage, id)))
}

/// Read a snapshot for comparison or import without mounting it. An explicit path
/// to a managed snapshot still needs its save's checksum and schema checks.
pub(crate) fn read_showfile_snapshot_from_path(path: &Path) -> Result<ShowfileSnapshot, String> {
    if let Some((storage, id)) = selected(path)? {
        return decode(&storage, &id).map(|contents| contents.snapshot);
    }
    snapshot::read_folder_snapshot(path)
}
