// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::path::{Component, Path, PathBuf};

/// Working draft folder inside a show folder.
pub(super) const SHOWFILE_DRAFT_DIR: &str = nightfall_showfile_storage::DRAFT_DIR;
pub(super) const SHOWFILE_TRASH_DIR: &str = "trash";
pub(super) const SHOWFILE_FOLDER_EXTENSION: &str = "nightfall-show";
pub(super) const SHOWFILE_SNAPSHOT_FILENAME: &str = "showfile.json";
pub(super) const SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME: &str = "showfile.json.gz";
pub(super) const SHOWFILE_MANIFEST_FILENAME: &str = nightfall_showfile_storage::MANIFEST;
/// Manifest file name that earlier versions wrote beside the show data.
pub(super) const EARLIER_SHOWFILE_MANIFEST_FILENAME: &str = "showfile-manifest.json";
pub(super) const LEGACY_SHOWFILE_DRAFT_METADATA_FILENAME: &str = "metadata.json";
pub(super) const DEFAULT_SHOWFILE_NAME: &str = "default";

/// Normalize a loaded showfile name for active runtime state.
pub(super) fn current_showfile_name(name: Option<&str>) -> Result<Option<String>, String> {
    let stem = showfile_name_stem(name)?;
    if stem == DEFAULT_SHOWFILE_NAME {
        Ok(None)
    } else {
        Ok(Some(stem))
    }
}

/// Resolve the folder for the canonical or named showfile.
pub(super) fn showfile_dir_path(name: Option<&str>) -> Result<PathBuf, String> {
    let root = showfile_root_dir_path()?;
    if nightfall::show_storage_is_failover() {
        let draft = nightfall::active_show_data_dir().ok_or("No active mirror.")?;
        let folder = draft
            .parent()
            .filter(|dir| dir.parent() == Some(&root))
            .ok_or("Missing mirror folder.")?;
        return Ok(folder.to_owned());
    }
    library_path(&root, name)
}

/// Resolve a library show without allocating a new identity on a read.
pub(super) fn library_path(root: &Path, name: Option<&str>) -> Result<PathBuf, String> {
    let library = super::library::Library::open(root)?;
    let stem = showfile_name_stem(name)?;
    library
        .lookup(name)?
        .map(|e| e.path.clone())
        .ok_or_else(|| format!("Show not found: {stem}"))
}

/// A selection inside the library must still have its original identity when the
/// engine prepares the swap. Only external sources need a new destination.
pub(super) fn session_folder(source: &Path, name: Option<&str>) -> Result<Option<PathBuf>, String> {
    let root = showfile_root_dir_path()?;
    if let Ok(relative) = source.strip_prefix(&root)
        && let Some(Component::Normal(folder)) = relative.components().next()
        && Path::new(folder)
            .extension()
            .is_some_and(|ext| ext == SHOWFILE_FOLDER_EXTENSION)
    {
        let path = root.join(folder);
        if nightfall::show_storage_is_failover() {
            let id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or("Missing mirror identity.")?
                .parse()?;
            return super::library::record_mirror(id, name).map(Some);
        }
        let manifest =
            super::library::ShowManifest::read(&path)?.ok_or("The selected show is missing.")?;
        let library = super::library::Library::open(&root)?;
        if library.by_id(manifest.id)?.path != path {
            return Err("The selected folder changed. Refresh the show list.".into());
        }
        return Ok(Some(path));
    }
    if nightfall::show_storage_is_failover() {
        return Err("The selected mirror is missing its source ID.".into());
    }
    Ok(None)
}

/// Keep saves addressed to their original folder and reject a missing or copied ID.
pub(super) fn save_folder(
    name: Option<&str>,
    id: Option<nightfall::prelude::ShowfileId>,
) -> Result<PathBuf, String> {
    if let Some(id) = id {
        if nightfall::show_storage_is_failover() {
            let folder = showfile_dir_path(name)?;
            if !super::library::ShowManifest::read(&folder)?.is_some_and(|show| show.id == id) {
                return Err("The active mirror changed before saving.".into());
            }
            return Ok(folder);
        }
        let library = super::library::Library::open(&showfile_root_dir_path()?)?;
        return Ok(library.by_id(id)?.path.clone());
    }
    writable_show_dir(name)
}

/// Allocate a new folder only when a write has no existing destination.
pub(super) fn writable_show_dir(name: Option<&str>) -> Result<PathBuf, String> {
    if nightfall::show_storage_is_failover() {
        return showfile_dir_path(name);
    }
    let root = showfile_library_root_path()?;
    let library = super::library::Library::open(&root)?;
    if let Some(entry) = library.lookup(name)? {
        return Ok(entry.path.clone());
    }
    let staging = tempfile::tempdir_in(&root).map_err(|error| error.to_string())?;
    library.publish(staging.path(), &showfile_name_stem(name)?, None)
}

/// Build the folder name used for the canonical or named showfile.
pub(super) fn showfile_folder_name(name: Option<&str>) -> Result<String, String> {
    let stem = showfile_name_stem(name)?;
    Ok(format!("{stem}.{SHOWFILE_FOLDER_EXTENSION}"))
}

/// Build the logical name stem used for showfile folders and backup folders.
pub(super) fn showfile_name_stem(name: Option<&str>) -> Result<String, String> {
    let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) else {
        return Ok(DEFAULT_SHOWFILE_NAME.to_string());
    };

    let path = Path::new(name);
    let mut components = path.components();
    let Some(Component::Normal(filename)) = components.next() else {
        return Err(format!("invalid showfile name: {name}"));
    };
    if components.next().is_some() {
        return Err(format!("invalid showfile name: {name}"));
    }

    let filename = filename
        .to_str()
        .ok_or_else(|| format!("invalid showfile name: {name}"))?;
    if filename != name || filename.contains(['/', '\\', '\0']) {
        return Err(format!("invalid showfile name: {name}"));
    }

    let extension = format!(".{SHOWFILE_FOLDER_EXTENSION}");
    let stem = if let Some(stem) = filename.strip_suffix(&extension) {
        stem
    } else {
        filename
    };
    if stem.trim().is_empty() || matches!(stem, "." | "..") || stem.ends_with(&extension) {
        return Err(format!("invalid showfile name: {name}"));
    }

    Ok(stem.to_string())
}

/// Return the logical showfile name stem for a show folder path.
pub(super) fn showfile_name_from_dir(show_data_dir: &Path) -> Result<String, String> {
    if let Some(show) = super::library::ShowManifest::read(show_data_dir)? {
        return Ok(show.name);
    }
    let file_name = show_data_dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("invalid showfile directory {}", show_data_dir.display()))?;
    file_name
        .strip_suffix(&format!(".{SHOWFILE_FOLDER_EXTENSION}"))
        .filter(|stem| !stem.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("invalid showfile directory {}", show_data_dir.display()))
}

/// Resolve the working draft folder inside a show folder.
pub(super) fn draft_dir_in_show(show_dir: &Path) -> PathBuf {
    show_dir.join(SHOWFILE_DRAFT_DIR)
}

/// Resolve the draft folder for a showfile in the configured app data root.
pub(super) fn showfile_draft_dir_path(name: Option<&str>) -> Result<PathBuf, String> {
    Ok(draft_dir_in_show(&showfile_dir_path(name)?))
}

/// Resolve the draft folder for a showfile under an explicit showfile root.
pub(super) fn showfile_draft_dir_path_in_root(
    root: &Path,
    name: Option<&str>,
) -> Result<PathBuf, String> {
    Ok(draft_dir_in_show(&library_path(root, name)?))
}

/// Resolve the stored gzip snapshot, or the plain JSON interchange snapshot in a show folder.
pub(super) fn showfile_snapshot_path_in_dir(path: &Path) -> PathBuf {
    let compressed = path.join(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME);
    if compressed.exists() {
        compressed
    } else {
        path.join(SHOWFILE_SNAPSHOT_FILENAME)
    }
}

/// Resolve a snapshot path from either a show folder or a direct JSON or gzip path.
pub(super) fn showfile_snapshot_path_from_path(path: &Path) -> PathBuf {
    if path.is_dir() {
        showfile_snapshot_path_in_dir(path)
    } else {
        path.to_path_buf()
    }
}

/// Resolve the show folder containing a snapshot path.
pub(super) fn showfile_snapshot_dir_from_path(path: &Path) -> Result<&Path, String> {
    if path.is_dir() {
        return Ok(path);
    }

    path.parent().ok_or_else(|| {
        format!(
            "failed to resolve import showfile directory for {}",
            path.display()
        )
    })
}

/// Resolve the mounted showfile data directory for runtime asset writes.
pub(super) fn show_data_dir_path() -> Result<PathBuf, String> {
    nightfall::active_show_data_dir()
        .ok_or_else(|| "could not determine active show data directory".to_string())
}

/// Resolve the root directory that holds the open show's saved folder, draft and backups: the
/// failover folder while this computer runs a failover pair's show, otherwise the showfiles root.
pub(super) fn showfile_root_dir_path() -> Result<PathBuf, String> {
    nightfall::show_storage_root()
        .ok_or_else(|| "could not determine Nightfall app data directory".to_string())
}

/// Resolve the root directory that contains this computer's own showfile folders, which the
/// showfile list, trash and imports work with whichever show is open.
pub(super) fn showfile_library_root_path() -> Result<PathBuf, String> {
    nightfall::showfile_library_dir()
        .ok_or_else(|| "could not determine Nightfall app data directory".to_string())
}

/// Resolve the saved folder of one of this computer's own showfiles.
pub(super) fn library_showfile_dir_path(name: Option<&str>) -> Result<PathBuf, String> {
    library_path(&showfile_library_root_path()?, name)
}

/// Resolve the working draft folder of one of this computer's own showfiles.
pub(super) fn library_showfile_draft_dir_path(name: Option<&str>) -> Result<PathBuf, String> {
    showfile_draft_dir_path_in_root(&showfile_library_root_path()?, name)
}

/// Stores the show about to open from `source` in the failover folder when it comes from there,
/// and with this computer's own showfiles otherwise, so a failover pair's show and its drafts and
/// saves never land among the local showfiles.
pub(crate) fn select_show_storage_for_source(source: &Path) {
    let failover =
        nightfall::failover_data_dir().is_some_and(|failover_dir| source.starts_with(failover_dir));
    nightfall::set_show_storage_failover(failover);
}

/// Stores a newly created show with this computer's own showfiles.
pub(crate) fn select_library_show_storage() {
    nightfall::set_show_storage_failover(false);
}

/// Reject names already occupied by this computer's shows, including case variants.
pub(super) fn validate_new_showfile_name(name: Option<&str>) -> Result<(), String> {
    validate_new_showfile_name_in_root(&showfile_library_root_path()?, name)
}

/// Check the show folders without relying on readable snapshot or manifest contents.
pub(super) fn validate_new_showfile_name_in_root(
    root: &Path,
    name: Option<&str>,
) -> Result<(), String> {
    super::library::Library::open(root)?.check_name(&showfile_name_stem(name)?)
}

/// Return the first of `name`, `name (2)`, `name (3)` and so on that no show in `root` uses.
pub(super) fn free_showfile_name_in_root(root: &Path, name: &str) -> Result<String, String> {
    super::library::Library::open(root)?.free_name(name)
}

#[cfg(test)]
mod name_tests {
    use super::*;

    /// Show folders reserve names regardless of casing or of what they contain, and a taken
    /// name gets the next free number.
    #[test]
    fn new_names_reject_collisions_and_find_a_free_number() {
        let root = tempfile::tempdir().unwrap();
        let existing = root.path().join("Tour.nightfall-show");
        std::fs::create_dir(&existing).unwrap();
        std::fs::write(existing.join("showfile.json"), b"preserve me").unwrap();
        for name in ["Tour", " tour ", "Tour.nightfall-show"] {
            assert!(validate_new_showfile_name_in_root(root.path(), Some(name)).is_err());
        }
        assert!(validate_new_showfile_name_in_root(root.path(), Some("Other")).is_ok());
        assert_eq!(
            free_showfile_name_in_root(root.path(), "Other").unwrap(),
            "Other"
        );
        assert_eq!(
            free_showfile_name_in_root(root.path(), "Tour").unwrap(),
            "Tour (2)"
        );
        std::fs::create_dir(root.path().join("tour (2).nightfall-show")).unwrap();
        assert_eq!(
            free_showfile_name_in_root(root.path(), "Tour").unwrap(),
            "Tour (3)"
        );
        assert_eq!(
            std::fs::read(existing.join("showfile.json")).unwrap(),
            b"preserve me"
        );
    }
}
