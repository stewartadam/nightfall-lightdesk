// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Backup revision resolution and non-destructive loading.

use std::path::PathBuf;

use super::*;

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
    super::saved_show::revisions(&show_data_dir)?
        .into_iter()
        .find(|(name, _, _)| *name == revision_name)
        .map(|(_, path, _)| path)
        .ok_or_else(|| format!("showfile revision not found: {revision_name}"))
}
