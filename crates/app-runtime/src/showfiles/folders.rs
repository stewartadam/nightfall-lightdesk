// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Whole-folder operations for show folders: copy a folder tree, name a temporary folder beside
//! its target, and replace a folder with a prepared temporary one.

use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use clonetree::{Options, clone_tree};

/// Copy a directory tree recursively, preserving files and subdirectories.
pub(super) fn copy_directory_recursive(
    source_dir: &Path,
    destination_dir: &Path,
) -> Result<(), String> {
    copy_directory_recursive_excluding_names(source_dir, destination_dir, &[])
}

/// Copy a directory tree recursively while skipping the entries at its top with excluded names.
/// An entry with such a name deeper in the tree is a file of the show and is copied.
pub(super) fn copy_directory_recursive_excluding_names(
    source_dir: &Path,
    destination_dir: &Path,
    excluded_names: &[&str],
) -> Result<(), String> {
    let options = clone_tree_options_excluding_names(excluded_names);
    clone_tree(source_dir, destination_dir, &options).map_err(|error| {
        format!(
            "failed to clone show-data directory {} to {}: {}",
            source_dir.display(),
            destination_dir.display(),
            error
        )
    })
}

/// Build clonetree options that skip the entries at the top of the source with an excluded name.
fn clone_tree_options_excluding_names(excluded_names: &[&str]) -> Options {
    excluded_names.iter().fold(Options::new(), |options, name| {
        options.glob(format!("!/{name}"))
    })
}

/// Replace a show-data directory with a prepared temporary directory.
pub(super) fn replace_showfile_dir_with_temp(
    temp_dir: &Path,
    destination_dir: &Path,
) -> Result<(), String> {
    install_showfile_dir(temp_dir, destination_dir, || Ok(()))
}

/// Keep the old directory until the new one works at its final path. Fixture and asset
/// loaders remember paths, so they must see the installed draft during activation.
pub(super) fn install_showfile_dir<T>(
    temp_dir: &Path,
    destination_dir: &Path,
    activate: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let parent = destination_dir
        .parent()
        .ok_or("Missing show directory parent")?;
    let previous = temporary_showfile_dir(parent, "previous");
    let existing = destination_dir.try_exists().map_err(|e| e.to_string())?;
    if existing {
        std::fs::rename(destination_dir, &previous)
            .map_err(|e| format!("Could not preserve {}: {e}", destination_dir.display()))?;
    }
    let restore_previous = |error: String| {
        if existing && let Err(rollback) = std::fs::rename(&previous, destination_dir) {
            return format!(
                "{error}. Rollback failed: {rollback}. Previous show retained at {}",
                previous.display()
            );
        }
        error
    };
    if let Err(error) = std::fs::rename(temp_dir, destination_dir) {
        return Err(restore_previous(format!(
            "Could not install {}: {error}",
            destination_dir.display()
        )));
    }
    let (result, unused) = match activate() {
        Ok(value) if !existing => return Ok(value),
        Ok(value) => (Ok(value), previous.as_path()),
        Err(error) => {
            // Move the failed checkout aside. Never delete the original to make room.
            if let Err(rollback) = std::fs::rename(destination_dir, temp_dir) {
                let mut message =
                    format!("{error}. Could not move the rejected show aside: {rollback}");
                if existing {
                    message.push_str(&format!(
                        ". Previous show retained at {}",
                        previous.display()
                    ));
                }
                return Err(message);
            }
            (Err(restore_previous(error)), temp_dir)
        }
    };
    if let Err(error) = std::fs::remove_dir_all(unused) {
        tracing::warn!(
            "Could not remove unused show directory {}: {error}. Leaving it in place.",
            unused.display()
        );
    }
    result
}

/// Build a unique temporary directory path beside a show-data directory.
pub(super) fn temporary_showfile_dir(parent: &Path, folder_name: &str) -> PathBuf {
    parent.join(format!(
        ".{folder_name}.tmp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ))
}
