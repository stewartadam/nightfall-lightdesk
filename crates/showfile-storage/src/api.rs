// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Request handling behind the showfile HTTP routes, shared by every host that serves them.
//!
//! The desktop app answers these routes from its web server and the browser demo answers them
//! from its engine worker. Both parse requests and write responses their own way and call these
//! functions for everything in between, so a route behaves the same in either runtime.

use std::path::{Component, Path, PathBuf};

use nightfall::prelude::{BOARD_IMAGE_DIR, is_board_image_id};
use nightfall_showfile::ShowfileSnapshot;
use serde::{Deserialize, Serialize};

use crate::export::{ShowfileExportPolicy, prepare_showfile_export};
use crate::listing::{
    AvailableShowfileDraftResponse, AvailableShowfilesResponse,
    available_showfile_draft_for_name_in_root, list_available_showfiles_in_root,
};
use crate::paths::{
    SHOWFILE_SNAPSHOT_FILENAME, showfile_folder_name, showfile_library_root_path,
    showfile_snapshot_path_in_dir,
};
use crate::trash::{list_deleted_showfiles_in_root, now_ms};

/// Cache policy for anything read from the open show, which can change at any time.
pub const NO_STORE: &str = "no-store";

/// Cache policy for board images, whose names are hashes of their contents and so never point
/// at different bytes.
pub const BOARD_IMAGE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

/// Content policy for board images, so an uploaded SVG opened directly instead of through an
/// image element cannot run script or load anything.
pub const BOARD_IMAGE_CONTENT_SECURITY_POLICY: &str =
    "default-src 'none'; style-src 'unsafe-inline'; sandbox";

/// Header carrying how many warnings an exported showfile ZIP holds.
pub const EXPORT_WARNINGS_HEADER: &str = "x-showfile-export-warnings";

/// Name proposed by the new-show dialog.
#[derive(Debug, Deserialize)]
pub struct NewShowNameQuery {
    /// Show name the user typed.
    pub name: String,
}

/// Requests a named live showfile copy without saving or changing the current show.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShowfileExportRequest {
    /// Folder name the exported show gets inside the ZIP.
    pub name: String,
    /// How much supporting data the export carries.
    pub policy: ShowfileExportPolicy,
}

/// Body returned after storing an uploaded board image.
#[derive(Debug, Serialize)]
pub struct BoardImageUploadResponse {
    /// ID to store on the board element.
    pub image: String,
}

/// What a resource path under the open show names, which decides how it is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowfileResourceKind {
    /// The show's snapshot, served as plain JSON whatever its stored encoding.
    Snapshot,
    /// A board image, served with [`BOARD_IMAGE_CACHE_CONTROL`] and
    /// [`BOARD_IMAGE_CONTENT_SECURITY_POLICY`].
    BoardImage,
    /// Any other file in the show folder, served as is and never cached.
    File,
}

/// Lists the shows in the showfile library plus recoverable deleted shows.
///
/// Listing the trash also purges entries past their retention period.
pub fn available_showfiles() -> Result<AvailableShowfilesResponse, String> {
    let root = showfile_library_root_path()?;
    Ok(AvailableShowfilesResponse {
        showfiles: list_available_showfiles_in_root(&root)?,
        trash: list_deleted_showfiles_in_root(&root, now_ms())?,
    })
}

/// Returns the recoverable draft for one show in the showfile library, if it has one.
pub fn available_showfile_draft(
    showfile_name: &str,
) -> Result<AvailableShowfileDraftResponse, String> {
    let root = showfile_library_root_path()?;
    Ok(AvailableShowfileDraftResponse {
        draft: available_showfile_draft_for_name_in_root(&root, showfile_name)?,
    })
}

/// Resolves a URL resource path beneath the open show's folder and says what it names.
///
/// Only plain relative paths are accepted: no parent or root components and no backslashes,
/// so a request cannot reach outside the show folder. Hosts with symbolic links should also
/// check that the canonical path stays inside the folder.
pub fn resolve_showfile_resource(
    show_data_dir: &Path,
    resource_path: &str,
) -> Result<(PathBuf, ShowfileResourceKind), String> {
    if resource_path.trim().is_empty() || resource_path.contains('\\') {
        return Err("invalid showfile resource path".to_string());
    }
    let relative_path = Path::new(resource_path);
    if relative_path.is_absolute()
        || !relative_path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err("invalid showfile resource path".to_string());
    }

    if resource_path == SHOWFILE_SNAPSHOT_FILENAME {
        return Ok((
            showfile_snapshot_path_in_dir(show_data_dir),
            ShowfileResourceKind::Snapshot,
        ));
    }
    let is_board_image = resource_path
        .strip_prefix(BOARD_IMAGE_DIR)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(is_board_image_id);
    let kind = if is_board_image {
        ShowfileResourceKind::BoardImage
    } else {
        ShowfileResourceKind::File
    };
    Ok((show_data_dir.join(relative_path), kind))
}

/// Writes `snapshot` and the files it references from `asset_root` into a ZIP holding a show
/// folder named after the request, returning the file and how many warnings it carries.
///
/// `extra_warnings` are added to the export's own, such as a note that the host could not
/// capture live state and exported the stored show instead.
pub fn export_showfile_zip(
    snapshot: ShowfileSnapshot,
    asset_root: &Path,
    request: &ShowfileExportRequest,
    extra_warnings: Vec<String>,
) -> Result<(tempfile::NamedTempFile, usize), String> {
    showfile_folder_name(Some(&request.name))?;
    let app_data =
        nightfall::nightfall_data_dir().ok_or("Application data directory unavailable")?;
    let mut prepared = prepare_showfile_export(snapshot, asset_root, &app_data, request.policy)?;
    prepared.warnings.extend(extra_warnings);
    let file = prepared.write_zip(&request.name)?;
    Ok((file, prepared.warnings.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Resource paths remain relative to the mounted showfile directory.
    #[test]
    fn showfile_resource_paths_resolve_beneath_mount() {
        let (resolved, kind) =
            resolve_showfile_resource(Path::new("/show-data"), "timeline-audio/abc123/track.wav")
                .expect("resource path should resolve");

        assert_eq!(
            resolved,
            Path::new("/show-data/timeline-audio/abc123/track.wav")
        );
        assert_eq!(kind, ShowfileResourceKind::File);
    }

    /// The snapshot name maps to the stored snapshot file, whatever its encoding.
    #[test]
    fn snapshot_resource_resolves_to_stored_snapshot() {
        let (resolved, kind) =
            resolve_showfile_resource(Path::new("/show-data"), SHOWFILE_SNAPSHOT_FILENAME)
                .expect("snapshot path should resolve");

        assert_eq!(
            resolved,
            showfile_snapshot_path_in_dir(Path::new("/show-data"))
        );
        assert_eq!(kind, ShowfileResourceKind::Snapshot);
    }

    /// Parent components cannot escape the mounted showfile directory.
    #[test]
    fn showfile_resource_paths_reject_parent_components() {
        let error =
            resolve_showfile_resource(Path::new("/show-data"), "timeline-audio/../outside.wav")
                .expect_err("parent path should be rejected");

        assert_eq!(error, "invalid showfile resource path");
    }

    /// Backslash separators cannot bypass URL-path validation on any host platform.
    #[test]
    fn showfile_resource_paths_reject_backslashes() {
        let error =
            resolve_showfile_resource(Path::new("/show-data"), "timeline-audio\\..\\outside.wav")
                .expect_err("backslash path should be rejected");

        assert_eq!(error, "invalid showfile resource path");
    }
}
