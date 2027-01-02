// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Copy show folders while excluding private files.

use std::path::Path;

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
