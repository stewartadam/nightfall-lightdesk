// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Select the snapshot to open before building the replacement world.

use std::path::{Path, PathBuf};

use nightfall_show_assets::prelude::*;
use nightfall_showfile_storage::RevisionContents;

use crate::showfiles::{
    ShowfileSnapshot,
    paths::{draft_dir_in_show, showfile_snapshot_path_in_dir},
    read_showfile_snapshot_from_path, revisions, validate_showfile_asset_versions,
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
    let selected = if revisions::managed(requested_dir) {
        let storage = revisions::open(requested_dir)?;
        if let Some(unreadable) = revisions::unreadable_latest(&storage) {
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
        revisions::selected(requested_dir)?
    };
    let (contents, saved_id) = if let Some((storage, id)) = selected {
        source_dir = storage.root().to_owned();
        (revisions::decode(&storage, &id)?, Some(id))
    } else {
        let snapshot = read_showfile_snapshot_from_path(&source_dir)?;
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
