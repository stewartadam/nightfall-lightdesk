// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::path::{Component, Path, PathBuf};

pub(super) const SHOWFILE_TIMELINE_AUDIO_DIR: &str = "timeline-audio";
/// Working draft folder inside a show folder.
pub(super) const SHOWFILE_DRAFT_DIR: &str = nightfall_showfile_storage::draft::DRAFT_DIR;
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
    Ok(showfile_root_dir_path()?.join(showfile_folder_name(name)?))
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
    if filename.contains('/') || filename.contains('\\') {
        return Err(format!("invalid showfile name: {name}"));
    }

    let extension = format!(".{SHOWFILE_FOLDER_EXTENSION}");
    let stem = if let Some(stem) = filename.strip_suffix(&extension) {
        stem
    } else {
        filename
    };
    if stem.trim().is_empty() {
        return Err(format!("invalid showfile name: {name}"));
    }

    Ok(stem.to_string())
}

/// Return the logical showfile name stem for a show folder path.
pub(super) fn showfile_name_from_dir(show_data_dir: &Path) -> Result<String, String> {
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
    Ok(draft_dir_in_show(&root.join(showfile_folder_name(name)?)))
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
    Ok(showfile_library_root_path()?.join(showfile_folder_name(name)?))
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
    if existing_showfile_name(root, name)?.is_some() {
        return Err(format!(
            "A show named \"{}\" already exists. Choose a different name.",
            showfile_name_stem(name)?
        ));
    }
    Ok(())
}

/// Resolve a case-insensitive collision to its spelling on disk. Never guess between matches.
pub(super) fn existing_showfile_name(
    root: &Path,
    name: Option<&str>,
) -> Result<Option<String>, String> {
    let folder = showfile_folder_name(name)?.to_lowercase();
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Cannot check existing show names: {error}")),
    };
    let mut existing = None;
    for entry in entries {
        let entry = entry.map_err(|error| format!("Cannot check existing show names: {error}"))?;
        if entry.file_name().to_string_lossy().to_lowercase() == folder {
            if existing.is_some() {
                return Err("Multiple shows use this name. Choose a different name.".into());
            }
            let stem = showfile_name_from_dir(&entry.path())?;
            if showfile_folder_name(Some(&stem))? != entry.file_name().to_string_lossy() {
                return Err("Cannot replace this folder. Choose a different name.".into());
            }
            existing = Some(stem);
        }
    }
    Ok(existing)
}

/// Return the first of `name`, `name (2)`, `name (3)` and so on that no show in `root` uses.
pub(super) fn free_showfile_name_in_root(root: &Path, name: &str) -> Result<String, String> {
    let stem = showfile_name_stem(Some(name))?;
    if validate_new_showfile_name_in_root(root, Some(&stem)).is_ok() {
        return Ok(stem);
    }
    (2..10_000)
        .map(|number| format!("{stem} ({number})"))
        .find(|candidate| validate_new_showfile_name_in_root(root, Some(candidate)).is_ok())
        .ok_or_else(|| format!("Cannot find a free name for \"{stem}\""))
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
