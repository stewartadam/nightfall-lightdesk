// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! GDTF metadata extraction
//!
//! Since `gdtf::GdtfFile` contains non-Clone, non-Send types (ZIP archive handles),
//! we extract only the metadata we need into cloneable structures.

use std::path::Path;

use nightfall_fixtures::library::commands::GdtfRevisionNote;
use nightfall_fixtures::prelude::{Fixture, FixtureGeometry};
use nightfall_gdtf_import::{GdtfSource, convert_gdtf_mode};
use serde::{Deserialize, Serialize};

use crate::definition_file::DefinitionFile;
use crate::gdtf_repair::{open_gdtf, open_gdtf_description};
use crate::{FixtureLibraryError, Result};

/// Metadata extracted from a GDTF file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GdtfMetadata {
    #[serde(skip)]
    pub(crate) media: crate::http_routes::DeclaredMedia,
    /// Manufacturer name
    pub manufacturer: String,
    /// Fixture model name
    pub model: String,
    /// Available DMX modes
    pub modes: Vec<String>,
    /// Lowercase `FixtureTypeID`, shared by every revision of the fixture type; `None` when
    /// the archive leaves it nil.
    #[serde(default)]
    pub fixture_type_id: Option<String>,
    /// Text of the archive's latest `Revision` entry, which GDTF Share lists as the
    /// revision's name; `None` when the archive records no revision text.
    #[serde(default)]
    pub revision: Option<String>,
    /// Date of the archive's latest `Revision` entry as the archive writes it, such as
    /// `2024-03-01T12:00:00`; `None` when it records no revision or leaves the date empty.
    #[serde(default)]
    pub revision_date: Option<String>,
    /// The GDTF specification version the description is written against, such as `1.2`.
    #[serde(default)]
    pub data_version: Option<String>,
    /// Every `Revision` entry with text, oldest first, so an update can show what changed.
    #[serde(default)]
    pub revision_notes: Vec<GdtfRevisionNote>,
    /// Whether any of the fixture type's models has a 3D mesh in the archive. Without one the
    /// visualizer can only draw the models' primitive shapes, or a placeholder when they
    /// define none.
    #[serde(default = "has_models_by_default")]
    pub has_models: bool,
}

impl GdtfMetadata {
    /// Extract metadata from a GDTF file
    pub fn from_file(path: &Path) -> Result<Self> {
        let (gdtf_file, _) = open_gdtf_description(path)
            .map_err(|e| FixtureLibraryError::Gdtf(format!("Failed to parse GDTF file: {}", e)))?;

        // Extract manufacturer and model from description
        let (manufacturer, model) = extract_fixture_info(&gdtf_file);

        // Extract mode names
        let modes = extract_mode_names(&gdtf_file);

        Ok(Self {
            manufacturer,
            model,
            modes,
            fixture_type_id: extract_fixture_type_id(&gdtf_file),
            revision: extract_revision(&gdtf_file),
            revision_date: extract_revision_date(&gdtf_file),
            data_version: Some(gdtf_file.description.data_version.to_string()),
            revision_notes: extract_revision_notes(&gdtf_file),
            media: crate::http_routes::DeclaredMedia::from_description(&gdtf_file),
            has_models: has_model_meshes(&gdtf_file, path),
        })
    }

    /// Names the fixture type and the file it is read from, for conversion.
    pub fn source(&self, file: &DefinitionFile) -> GdtfSource {
        GdtfSource {
            manufacturer: self.manufacturer.clone(),
            model: self.model.clone(),
            file_path: file.reference().map(Into::into),
        }
    }

    /// Re-reads `file`, repairing it where needed, and converts one of its modes, logging
    /// the diagnostics resolving the mode produced.
    pub fn convert_mode(
        &self,
        file: &DefinitionFile,
        mode_name: &str,
        id: u32,
    ) -> Result<(Fixture, Option<FixtureGeometry>)> {
        let mut gdtf = reparse(file)?;
        let converted = convert_gdtf_mode(&mut gdtf, &self.source(file), mode_name, id)?;
        for diagnostic in &converted.diagnostics {
            tracing::warn!(
                make = %self.manufacturer,
                model = %self.model,
                mode = mode_name,
                ?diagnostic,
                "GDTF mode resolved with a diagnostic"
            );
        }
        Ok((converted.fixture, converted.geometry))
    }
}

/// Parses a GDTF file again for conversion.
pub fn reparse(file: &DefinitionFile) -> Result<gdtf::GdtfFile> {
    let path = file.path()?;
    open_gdtf(&path)
        .map(|(gdtf_file, _)| gdtf_file)
        .map_err(|e| FixtureLibraryError::Gdtf(format!("Failed to re-parse GDTF file: {}", e)))
}

/// Extract manufacturer and model from GDTF file
fn extract_fixture_info(gdtf: &gdtf::GdtfFile) -> (String, String) {
    if let Some(fixture_type) = gdtf.description.fixture_types.first() {
        let manufacturer = fixture_type.manufacturer.clone();
        // Some archives leave LongName empty; the required Name identifies the type.
        let model = if fixture_type.long_name.trim().is_empty() {
            fixture_type
                .name
                .as_ref()
                .map(|name| name.to_string())
                .unwrap_or_default()
        } else {
            fixture_type.long_name.clone()
        };
        return (manufacturer, model);
    }

    // Fallback
    ("Unknown".to_string(), "Unknown".to_string())
}

/// Extracts the fixture type id, which GDTF Share also lists, so library and online
/// entries for one fixture type can be matched.
fn extract_fixture_type_id(gdtf: &gdtf::GdtfFile) -> Option<String> {
    gdtf.description
        .fixture_types
        .first()
        .map(|fixture_type| fixture_type.fixture_type_id)
        .filter(|id| !id.is_nil())
        .map(|id| id.to_string())
}

/// Extracts the text of the last `Revision` entry, the one written by whoever last edited
/// or uploaded the archive, so a library copy can be matched to the GDTF Share revision
/// it came from.
fn extract_revision(gdtf: &gdtf::GdtfFile) -> Option<String> {
    gdtf.description
        .fixture_types
        .first()?
        .revisions
        .last()
        .map(|revision| revision.text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// Extracts the date of the last `Revision` entry, so users can tell revisions of one
/// fixture type apart by when they were made.
fn extract_revision_date(gdtf: &gdtf::GdtfFile) -> Option<String> {
    gdtf.description
        .fixture_types
        .first()?
        .revisions
        .last()
        .map(|revision| revision.date.trim().to_string())
        .filter(|date| !date.is_empty())
}

/// Extracts every `Revision` entry that has text, oldest first, trimmed, with the date the
/// archive records for it.
fn extract_revision_notes(gdtf: &gdtf::GdtfFile) -> Vec<GdtfRevisionNote> {
    let Some(fixture_type) = gdtf.description.fixture_types.first() else {
        return Vec::new();
    };
    fixture_type
        .revisions
        .iter()
        .filter(|revision| !revision.text.trim().is_empty())
        .map(|revision| GdtfRevisionNote {
            text: revision.text.trim().to_string(),
            date: revision.date.trim().to_string(),
        })
        .collect()
}

/// Metadata saved before the 3D model check existed is assumed to have models, so it is not
/// flagged until the file is scanned again.
fn has_models_by_default() -> bool {
    true
}

/// Whether any model of the fixture type names a non-empty mesh in the archive at `path`, as
/// glTF or 3DS, the formats the visualizer draws. Reads the original archive's entry list
/// rather than the parsed one, which holds only the description when the file needed repair.
/// Nothing is decompressed.
fn has_model_meshes(gdtf: &gdtf::GdtfFile, path: &Path) -> bool {
    let Some(fixture_type) = gdtf.description.fixture_types.first() else {
        return false;
    };
    let Some(mut archive) = std::fs::File::open(path)
        .ok()
        .and_then(|file| zip::ZipArchive::new(file).ok())
    else {
        return false;
    };
    fixture_type
        .models
        .iter()
        .filter_map(|model| model.file.as_deref())
        .any(|file| {
            [
                format!("models/gltf/{file}.glb"),
                format!("models/3ds/{file}.3ds"),
            ]
            .iter()
            .any(|entry| archive.by_name(entry).is_ok_and(|mesh| mesh.size() > 0))
        })
}

/// Extract DMX mode names from GDTF file
fn extract_mode_names(gdtf: &gdtf::GdtfFile) -> Vec<String> {
    if let Some(fixture_type) = gdtf.description.fixture_types.first() {
        return fixture_type
            .dmx_modes
            .iter()
            .filter_map(|mode| mode.name.as_ref().map(|n| n.to_string()))
            .collect();
    }

    vec![]
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use nightfall_gdtf_import::testing::{GdtfBuilder, GeometrySpec, ModeSpec};

    use super::{GdtfMetadata, GdtfRevisionNote};

    /// Reads the library metadata of synthetic archives.
    trait LibraryMetadata {
        /// Writes the archive into `dir` and reads it as the library would.
        fn library_metadata(&self, dir: &Path) -> GdtfMetadata;
    }

    impl LibraryMetadata for GdtfBuilder {
        /// Writes `<name>.gdtf` into `dir` and reads it with [`GdtfMetadata::from_file`].
        fn library_metadata(&self, dir: &Path) -> GdtfMetadata {
            GdtfMetadata::from_file(&self.write_archive(dir)).expect("synthetic GDTF metadata")
        }
    }

    /// Verifies an empty `LongName` falls back to the fixture type's `Name`.
    #[test]
    fn empty_long_name_falls_back_to_name() {
        let dir = tempfile::tempdir().unwrap();
        let metadata = GdtfBuilder::new("Test", "Pixel Line")
            .long_name("")
            .geometry(GeometrySpec::generic("Body"))
            .mode(ModeSpec::new("Mode", "Body"))
            .library_metadata(dir.path());
        assert_eq!(metadata.model, "Pixel Line");
    }

    /// A fixture type has models only when one of its models names a mesh the archive holds;
    /// primitive-only models and empty mesh files do not count.
    #[test]
    fn detects_model_meshes() {
        let dir = tempfile::tempdir().unwrap();
        let primitive_only = GdtfBuilder::new("Test", "Box")
            .model("Body", "Cube", [0.3, 0.3, 0.3])
            .geometry(GeometrySpec::generic("Body").with_model("Body"))
            .mode(ModeSpec::new("Mode", "Body"))
            .library_metadata(dir.path());
        assert!(!primitive_only.has_models);

        let meshed = GdtfBuilder::new("Test", "Meshed")
            .model("Body", "Cube", [0.3, 0.3, 0.3])
            .mesh("body", b"glTF")
            .geometry(GeometrySpec::generic("Body").with_model("Body"))
            .mode(ModeSpec::new("Mode", "Body"))
            .library_metadata(dir.path());
        assert!(meshed.has_models);

        let empty_mesh = GdtfBuilder::new("Test", "Empty Mesh")
            .model("Body", "Cube", [0.3, 0.3, 0.3])
            .mesh("body", b"")
            .geometry(GeometrySpec::generic("Body").with_model("Body"))
            .mode(ModeSpec::new("Mode", "Body"))
            .library_metadata(dir.path());
        assert!(!empty_mesh.has_models);
    }

    /// Reads the archive's `FixtureTypeID`, which GDTF Share lists for the same fixture type.
    #[test]
    fn reads_the_fixture_type_id() {
        let dir = tempfile::tempdir().unwrap();
        let metadata = GdtfBuilder::new("Test", "Spot")
            .geometry(GeometrySpec::generic("Body"))
            .mode(ModeSpec::new("Mode", "Body"))
            .library_metadata(dir.path());
        assert_eq!(
            metadata.fixture_type_id.as_deref(),
            Some("00000000-0000-0000-0000-000000000001")
        );
    }

    /// Reports the last revision's text, which GDTF Share lists as the revision name, and its
    /// date, nothing for an archive without revisions, and the GDTF data version either way.
    #[test]
    fn reads_the_latest_revision_text() {
        let dir = tempfile::tempdir().unwrap();
        let builder = GdtfBuilder::new("Test", "Spot")
            .geometry(GeometrySpec::generic("Body"))
            .mode(ModeSpec::new("Mode", "Body"));
        let bare = builder.library_metadata(dir.path());
        assert_eq!(bare.revision, None);
        assert_eq!(bare.revision_date, None);
        let metadata = builder
            .revision("Created")
            .revision("  added white channel ")
            .library_metadata(dir.path());
        assert_eq!(metadata.revision.as_deref(), Some("added white channel"));
        assert_eq!(
            metadata.revision_date.as_deref(),
            Some("2024-01-01T00:00:00")
        );
        assert!(metadata.data_version.is_some());
    }

    /// Lists every revision with text, oldest first and trimmed, with its recorded date,
    /// skipping entries whose text is blank.
    #[test]
    fn lists_revision_notes_oldest_first() {
        let dir = tempfile::tempdir().unwrap();
        let metadata = GdtfBuilder::new("Test", "Spot")
            .geometry(GeometrySpec::generic("Body"))
            .mode(ModeSpec::new("Mode", "Body"))
            .revision("Created")
            .revision("   ")
            .revision(" added white channel ")
            .library_metadata(dir.path());
        let note = |text: &str| GdtfRevisionNote {
            text: text.to_string(),
            date: "2024-01-01T00:00:00".to_string(),
        };
        assert_eq!(
            metadata.revision_notes,
            vec![note("Created"), note("added white channel")]
        );
    }
}
