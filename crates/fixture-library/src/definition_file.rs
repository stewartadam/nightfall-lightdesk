// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Where the library reads a fixture definition from.

use std::io;
use std::path::PathBuf;

use nightfall_show_assets::prelude::*;

/// Folder of a show that holds its fixture definitions.
pub const SHOW_FIXTURES_DIR: &str = "fixtures";

/// The file behind a fixture definition.
///
/// A show's file is known by its name, because a save or an upload can change where the show
/// keeps it. Ask for [`Self::path`] each time the file is opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefinitionFile {
    /// The definition is compiled into the program.
    BuiltIn,
    /// A file in the installed library, by its path.
    Library(PathBuf),
    /// A file of the open show.
    Show {
        /// The show's files.
        assets: ShowAssets,
        /// Name of the file inside the show's [`SHOW_FIXTURES_DIR`].
        file_name: String,
    },
}

/// Returns the name under which a show lists the definition file `file_name`.
fn show_name(file_name: &str) -> String {
    format!("{SHOW_FIXTURES_DIR}/{file_name}")
}

impl DefinitionFile {
    /// Returns where the file is now. Built-in definitions and files that are gone from the show
    /// give an error of kind `NotFound`.
    pub fn path(&self) -> io::Result<PathBuf> {
        match self {
            Self::BuiltIn => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "a built-in fixture has no file",
            )),
            Self::Library(path) => Ok(path.clone()),
            Self::Show { assets, file_name } => assets.path(&show_name(file_name)),
        }
    }

    /// Returns the file name users know the definition by. Built-in definitions have none.
    pub fn file_name(&self) -> Option<String> {
        match self {
            Self::BuiltIn => None,
            Self::Library(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            Self::Show { file_name, .. } => Some(file_name.clone()),
        }
    }

    /// Returns the reference clients use to ask for the file's meshes and images: the path of a
    /// library file or the name of a show's file.
    pub fn reference(&self) -> Option<String> {
        match self {
            Self::BuiltIn => None,
            Self::Library(path) => Some(path.to_string_lossy().into_owned()),
            Self::Show { file_name, .. } => Some(show_name(file_name)),
        }
    }

    /// Deletes the file and returns whether it was still there. A show's earlier saves keep it.
    pub(crate) fn remove(&self) -> io::Result<bool> {
        match self {
            Self::BuiltIn => Ok(false),
            Self::Library(path) => match std::fs::remove_file(path) {
                Ok(()) => Ok(true),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
                Err(error) => Err(error),
            },
            Self::Show { assets, file_name } => assets.remove(&show_name(file_name)),
        }
    }
}
