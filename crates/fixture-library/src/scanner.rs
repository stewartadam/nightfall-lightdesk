// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! File system scanner for fixture files

use std::path::{Path, PathBuf};

use crate::commands::UnloadableFixtureFile;
use crate::definition_file::DefinitionFile;
use crate::gdtf_metadata::GdtfMetadata;
use crate::{FixtureProfile, FixtureSource, Result};

/// What one library folder held: the definitions that loaded and the ones that did not.
#[derive(Debug, Default)]
pub struct LibraryScan {
    /// Fixture definitions that loaded.
    pub profiles: Vec<FixtureProfile>,
    /// Definition files that failed to load, by file name.
    pub unloadable: Vec<UnloadableFixtureFile>,
}

/// Fixture file scanner
pub struct FixtureScanner {
    library_path: PathBuf,
}

impl FixtureScanner {
    /// Create a new scanner for the given library path
    pub fn new(library_path: &Path) -> Self {
        Self {
            library_path: library_path.to_path_buf(),
        }
    }

    /// Scans the library directory, loading every fixture definition it holds and
    /// recording each definition file that fails to load with the parser's error.
    /// Files in other formats are skipped silently.
    pub fn scan(&self) -> Result<LibraryScan> {
        if !self.library_path.exists() {
            return Ok(LibraryScan::default());
        }
        let mut files = vec![];
        for entry in std::fs::read_dir(&self.library_path)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() {
                files.push(DefinitionFile::Library(path));
            }
        }
        Ok(scan_files(files))
    }
}

/// Loads the given definition files.
///
/// Files that cannot be opened or parsed are recorded with the error, and files in other formats
/// are skipped silently, as in [`FixtureScanner::scan`].
pub fn scan_files(files: impl IntoIterator<Item = DefinitionFile>) -> LibraryScan {
    let mut scan = LibraryScan::default();
    for file in files {
        match try_parse_file(&file) {
            Ok(Some(profile)) => {
                tracing::trace!(
                    make = %profile.make,
                    model = %profile.model,
                    file = ?file.reference(),
                    "Found fixture"
                );
                scan.profiles.push(profile)
            }
            Ok(None) => {} // Not a fixture file, skip silently
            Err(e) => {
                tracing::warn!(
                    file = ?file.reference(),
                    error = %e,
                    "Failed to parse fixture file, it is listed as one that cannot be loaded"
                );
                scan.unloadable.push(UnloadableFixtureFile {
                    file_name: file.file_name().unwrap_or_default(),
                    in_showfile: false,
                    error: e.to_string(),
                });
            }
        }
    }
    scan
}

/// Try to parse a file as a fixture definition
/// Returns Ok(None) if the file is not a recognized fixture format
/// Returns Err on parsing errors
fn try_parse_file(file: &DefinitionFile) -> Result<Option<FixtureProfile>> {
    let known_as = PathBuf::from(file.reference().unwrap_or_default());
    let extension = known_as
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase());
    if !matches!(extension.as_deref(), Some("gdtf" | "json")) {
        return Ok(None);
    }
    let path = file.path()?;
    let (source, make, model) = if extension.as_deref() == Some("gdtf") {
        let metadata = GdtfMetadata::from_file(&path)?;
        let (make, model) = (metadata.manufacturer.clone(), metadata.model.clone());
        (FixtureSource::Gdtf(metadata), make, model)
    } else if is_non_fixture_json(&path)? {
        return Ok(None);
    } else {
        // The manufacturer comes from the name the file is known by, not from its stored name.
        let ofl = open_fixture_library::OflFixture::from_file_named(&path, &known_as)?;
        let (make, model) = (ofl.manufacturer().to_string(), ofl.name().to_string());
        (FixtureSource::Ofl(Box::new(ofl)), make, model)
    };
    Ok(Some(FixtureProfile {
        source,
        make,
        model,
        revision: crate::manager::fixture_source_version(&path)?,
        modified: std::fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .ok(),
        file: file.clone(),
    }))
}

/// Identify JSON files that are not fixture profiles: Nightfall visualizer definitions
/// and other Open Fixture Library files such as redirects (which only point a renamed
/// Files declaring the OFL fixture schema always go through the OFL parser so malformed
/// Other files declaring an OFL schema always go through the OFL parser so malformed
/// fixture definitions still produce the scanner's normal warning.
fn is_non_fixture_json(path: &Path) -> Result<bool> {
    let content = std::fs::read_to_string(path)?;
    let definition: serde_json::Value =
        serde_json::from_str(&content).map_err(open_fixture_library::OflError::from)?;

    if definition["$schema"].as_str().is_some_and(|schema| {
        schema.contains("/open-fixture-library/") && !schema.ends_with("/schemas/fixture.json")
    }) {
        return Ok(true);
    }

    Ok(definition.get("$schema").is_none()
        && definition["schemaVersion"].is_u64()
        && definition["make"].is_string()
        && definition["model"].is_string()
        && definition["behavior"].is_string()
        && definition["geometry"].is_object())
}

#[cfg(test)]
mod tests {
    use nightfall_show_assets::prelude::*;

    use super::*;

    /// Build an OFL document with all required fields for scanner tests.
    fn ofl_definition() -> serde_json::Value {
        serde_json::json!({
            "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
            "name": "Test Fixture",
            "categories": ["Other"],
            "meta": {
                "authors": ["Nightfall"],
                "createDate": "2026-09-05",
                "lastModifyDate": "2026-09-05"
            },
            "availableChannels": {},
            "modes": []
        })
    }

    /// Scanning a mixed library skips generic visualizer samples and loads OFL.
    #[test]
    fn scan_skips_visualizer_definitions() {
        let library = tempfile::tempdir().unwrap();
        let scanner = FixtureScanner::new(library.path());
        let definitions = [
            include_str!("../tests/fixtures/visualizer/strobe-matrix.json"),
            include_str!("../tests/fixtures/visualizer/moving-head-spot.json"),
            include_str!("../tests/fixtures/visualizer/rgb-pixel-tape.json"),
            include_str!("../tests/fixtures/visualizer/led-bar.json"),
        ];
        for (index, definition) in definitions.iter().enumerate() {
            let path = library.path().join(format!("visualizer-{index}.json"));
            std::fs::write(&path, definition).unwrap();
            assert!(
                try_parse_file(&DefinitionFile::Library(path))
                    .unwrap()
                    .is_none()
            );
        }

        let ofl_path = library.path().join("test-maker@test-fixture.json");
        std::fs::write(&ofl_path, ofl_definition().to_string()).unwrap();
        let LibraryScan {
            profiles,
            unloadable,
        } = scanner.scan().unwrap();
        assert!(unloadable.is_empty());
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].make, "Test Maker");
        assert_eq!(profiles[0].model, "Test Fixture");
        assert_eq!(profiles[0].file, DefinitionFile::Library(ofl_path));
    }

    /// A show's definition, which is stored under another file name than the one the show knows it
    /// by, takes its manufacturer from the known name, not from the stored file or its folder.
    #[test]
    fn show_definitions_read_the_manufacturer_from_the_known_name() {
        let show = tempfile::tempdir().unwrap();
        let assets = ShowAssets::at(&show.path().join(DRAFT_DIR));
        assets
            .add(
                "fixtures/test-maker@test-fixture.json",
                ofl_definition().to_string().as_bytes(),
            )
            .unwrap();

        let scan = scan_files([DefinitionFile::Show {
            assets,
            file_name: "test-maker@test-fixture.json".to_owned(),
        }]);

        assert!(scan.unloadable.is_empty());
        assert_eq!(scan.profiles[0].make, "Test Maker");
    }

    /// OFL redirect files, which only point a renamed fixture at its new file, and OFL's
    /// `manufacturers.json` are skipped
    /// instead of being reported as fixtures that fail to load.
    #[test]
    fn scan_skips_ofl_files_that_are_not_fixtures() {
        let library = tempfile::tempdir().unwrap();
        let redirect = serde_json::json!({
            "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture-redirect.json",
            "name": "ts60",
            "redirectTo": "cameo/ts-60-rgbw",
            "reason": "FixtureRenamed"
        });
        std::fs::write(library.path().join("cameo@ts60.json"), redirect.to_string()).unwrap();
        let manufacturers = serde_json::json!({
            "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/manufacturers.json",
            "cameo": { "name": "Cameo" }
        });
        std::fs::write(
            library.path().join("manufacturers.json"),
            manufacturers.to_string(),
        )
        .unwrap();

        let scan = FixtureScanner::new(library.path()).scan().unwrap();
        assert!(scan.profiles.is_empty());
        assert!(scan.unloadable.is_empty());
    }

    /// A scan reports each definition file that fails to load by name with its parse error,
    /// while files in other formats stay unreported.
    #[test]
    fn scan_reports_files_that_fail_to_load() {
        let library = tempfile::tempdir().unwrap();
        std::fs::write(library.path().join("broken.gdtf"), b"not a zip").unwrap();
        std::fs::write(library.path().join("broken.json"), "{").unwrap();
        std::fs::write(library.path().join("notes.txt"), "not a fixture").unwrap();

        let scan = FixtureScanner::new(library.path()).scan().unwrap();
        assert!(scan.profiles.is_empty());
        let mut names: Vec<_> = scan
            .unloadable
            .iter()
            .map(|file| file.file_name.as_str())
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["broken.gdtf", "broken.json"]);
        assert!(scan.unloadable.iter().all(|file| !file.error.is_empty()));
    }

    /// Invalid JSON and OFL documents must remain errors instead of being skipped.
    #[test]
    fn scan_preserves_json_and_ofl_errors() {
        let library = tempfile::tempdir().unwrap();
        let path = library.path().join("invalid.json");
        let file = DefinitionFile::Library(path.clone());
        std::fs::write(&path, "{").unwrap();
        assert!(try_parse_file(&file).is_err());

        let mut definition = ofl_definition();
        definition.as_object_mut().unwrap().remove("$schema");
        std::fs::write(&path, definition.to_string()).unwrap();
        assert!(try_parse_file(&file).is_err());

        let mut definition: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/visualizer/moving-head-spot.json"
        ))
        .unwrap();
        definition["$schema"] = ofl_definition()["$schema"].clone();
        std::fs::write(&path, definition.to_string()).unwrap();
        assert!(try_parse_file(&file).is_err());
    }
}
