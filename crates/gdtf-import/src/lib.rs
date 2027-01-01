// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Converts parsed GDTF fixture types into Nightfall fixtures and geometry.
//!
//! The conversion works on archives already in memory and needs no file system,
//! network or async runtime, so the desk and the browser demo share it. Reading
//! archives from disk, repairing them and keeping a library of them stay with the
//! fixture library.

use std::path::PathBuf;

mod convert;
pub mod functions;
mod links;
pub mod resolve;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;

#[cfg(test)]
mod convert_tests;
#[cfg(test)]
mod joint_tests;
#[cfg(test)]
mod link_tests;
#[cfg(test)]
mod wire_tests;

pub use convert::{
    ConvertedGdtfMode, convert_beam_optics, convert_gdtf_mode, convert_gdtf_to_fixture,
    map_gdtf_attribute_to_nightfall, map_gdtf_beam_type,
};
pub use resolve::GdtfDiagnostic;

/// The fixture type an archive describes, as its library entry names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GdtfSource {
    /// Manufacturer name.
    pub manufacturer: String,
    /// Fixture model name.
    pub model: String,
    /// Where the archive is stored, or its name in the show that holds it. Recorded on the
    /// geometry so meshes can be read from the archive later; `None` for archives compiled into
    /// the program.
    pub file_path: Option<PathBuf>,
}

/// Why a GDTF mode could not be converted.
#[derive(Debug, thiserror::Error)]
pub enum GdtfImportError {
    /// The archive could not be read or parsed.
    #[error("GDTF error: {0}")]
    Gdtf(String),
    /// The archive has no fixture type.
    #[error("No fixture types found")]
    NoFixtureType,
    /// The fixture type has no mode with the requested name.
    #[error("Mode '{mode}' not found for {make} {model}")]
    ModeNotFound {
        /// Manufacturer name.
        make: String,
        /// Model name.
        model: String,
        /// Requested mode name.
        mode: String,
    },
}

/// Result of a GDTF conversion.
pub type Result<T> = std::result::Result<T, GdtfImportError>;
