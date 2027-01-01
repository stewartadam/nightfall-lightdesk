// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Fixture library management for Nightfall
//!
//! This crate provides fixture library management functionality, including:
//! - Scanning user data directory for GDTF and OFL fixture files
//! - Parsing fixture definitions using gdtf and open-fixture-library crates
//! - Converting fixture definitions to nightfall-fixtures types
//! - File system watching for hot-reloading
//! - Bevy plugin integration

#![warn(missing_docs)]

pub mod commands;
pub mod converters;
pub mod definition_file;
pub mod editor;
pub mod gdtf_metadata;
pub mod gdtf_repair;
pub mod gdtf_write;
pub mod http_routes;
pub mod manager;
pub mod mesh;
pub mod plugin;
pub mod scanner;
pub mod watcher;
pub mod websocket;
pub mod wheel_media;

pub use definition_file::DefinitionFile;
pub use gdtf_metadata::GdtfMetadata;
pub use manager::{FixtureLibraryManager, FixtureProfile, FixtureSource};
pub use plugin::FixtureLibraryPlugin;
use thiserror::Error;

/// Errors that can occur in the fixture library
#[derive(Debug, Error)]
pub enum FixtureLibraryError {
    /// GDTF parsing error
    #[error("GDTF error: {0}")]
    Gdtf(String),

    /// OFL parsing error
    #[error("OFL error: {0}")]
    Ofl(#[from] open_fixture_library::OflError),

    /// IO error
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    /// Fixture not found
    #[error("Fixture not found: {make} {model}")]
    NotFound {
        /// Manufacturer name
        make: String,
        /// Model name
        model: String,
    },

    /// The library does not list this file as one that failed to load
    #[error("{0} is not listed as a file that failed to load")]
    UnloadableNotFound(String),

    /// Mode not found
    #[error("Mode '{mode}' not found for {make} {model}")]
    ModeNotFound {
        /// Manufacturer name
        make: String,
        /// Model name
        model: String,
        /// Mode name
        mode: String,
    },

    /// Conversion error
    #[error("Conversion error: {0}")]
    Conversion(String),

    /// Invalid data directory
    #[error("Invalid data directory: {0}")]
    InvalidDataDirectory(String),
}

impl From<nightfall_gdtf_import::GdtfImportError> for FixtureLibraryError {
    /// Maps a conversion failure onto the library error that reports it to clients, keeping
    /// a missing mode distinct so callers can tell it apart from a broken archive.
    fn from(error: nightfall_gdtf_import::GdtfImportError) -> Self {
        use nightfall_gdtf_import::GdtfImportError;
        match error {
            GdtfImportError::Gdtf(message) => Self::Gdtf(message),
            GdtfImportError::NoFixtureType => Self::Conversion(error.to_string()),
            GdtfImportError::ModeNotFound { make, model, mode } => {
                Self::ModeNotFound { make, model, mode }
            }
        }
    }
}

/// Result type for fixture library operations
pub type Result<T> = std::result::Result<T, FixtureLibraryError>;

/// Prelude for convenient imports
pub mod prelude {
    pub use crate::FixtureLibraryError;
    pub use crate::commands::FixtureLibraryCommand;
    pub use crate::definition_file::DefinitionFile;
    pub use crate::gdtf_metadata::GdtfMetadata;
    pub use crate::manager::{FixtureLibraryManager, FixtureProfile, FixtureSource};
    pub use crate::plugin::FixtureLibraryPlugin;
    pub use crate::watcher::{FixtureLibraryEvent, FixtureLibraryWatcher};
}
