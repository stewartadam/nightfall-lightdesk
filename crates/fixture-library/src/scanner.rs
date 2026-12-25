// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! File system scanner for fixture files

use std::path::{Path, PathBuf};

use crate::commands::UnloadableFixtureFile;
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
                files.push((entry.file_name().to_string_lossy().into_owned(), path));
            }
        }
        Ok(self.scan_files(files))
    }

    /// Loads the given definition files, each listed under the file name it is known by, which
    /// can differ from the name of the file that holds its contents.
    ///
    /// Files that fail to load are recorded with the parser's error and files in other formats
    /// are skipped silently, as in [`Self::scan`].
    pub fn scan_files(&self, files: impl IntoIterator<Item = (String, PathBuf)>) -> LibraryScan {
        let mut scan = LibraryScan::default();
        for (file_name, path) in files {
            match self.try_parse_named_file(&path, &self.library_path.join(&file_name)) {
                Ok(Some(profile)) => {
                    tracing::trace!(
                        make = %profile.make,
                        model = %profile.model,
                        file_path = ?profile.file_path,
                        "Found fixture"
                    );
                    scan.profiles.push(profile)
                }
                Ok(None) => {} // Not a fixture file, skip silently
                Err(e) => {
                    tracing::warn!(
                        path = %path.display(),
                        error = %e,
                        "Failed to parse fixture file"
                    );
                    scan.unloadable.push(UnloadableFixtureFile {
                        file_name,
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
    #[cfg(test)]
    fn try_parse_file(&self, path: &Path) -> Result<Option<FixtureProfile>> {
        self.try_parse_named_file(path, path)
    }

    /// Try to parse the file at `path` as a fixture definition that is known under the path
    /// `named`. Formats that read details from the file's name, such as the manufacturer of an
    /// Open Fixture Library file, read them from `named`.
    fn try_parse_named_file(&self, path: &Path, named: &Path) -> Result<Option<FixtureProfile>> {
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase());

        match extension.as_deref() {
            Some("gdtf") => self.parse_gdtf(path).map(Some),
            Some("json") if is_non_fixture_json(path)? => Ok(None),
            Some("json") => self.parse_ofl(path, named).map(Some),
            _ => Ok(None),
        }
    }

    /// Parse a GDTF file
    fn parse_gdtf(&self, path: &Path) -> Result<FixtureProfile> {
        // Extract metadata from GDTF file
        let metadata = GdtfMetadata::from_file(path)?;

        let make = metadata.manufacturer.clone();
        let model = metadata.model.clone();

        Ok(FixtureProfile {
            source: FixtureSource::Gdtf(metadata),
            make,
            model,
            revision: crate::manager::fixture_source_version(path)?,
            file_path: path.to_path_buf(),
            package_file: None,
        })
    }

    /// Parse the OFL JSON file at `path`, taking its manufacturer from the path `named`.
    fn parse_ofl(&self, path: &Path, named: &Path) -> Result<FixtureProfile> {
        let ofl_fixture = open_fixture_library::OflFixture::from_file_named(path, named)?;

        let make = ofl_fixture.manufacturer().to_string();
        let model = ofl_fixture.name().to_string();

        Ok(FixtureProfile {
            source: FixtureSource::Ofl(Box::new(ofl_fixture)),
            make,
            model,
            revision: crate::manager::fixture_source_version(path)?,
            file_path: path.to_path_buf(),
            package_file: None,
        })
    }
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
            assert!(scanner.try_parse_file(&path).unwrap().is_none());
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
        assert_eq!(profiles[0].file_path, ofl_path);
    }

    /// A definition that is stored under another file name than the one it is known by takes
    /// its manufacturer from the known name, not from the stored file or its folder.
    #[test]
    fn scan_files_reads_the_manufacturer_from_the_known_name() {
        let library = tempfile::tempdir().unwrap();
        let assets = tempfile::tempdir().unwrap();
        let stored = assets.path().join("test-maker_test-fixture-0a1b2c3d.json");
        std::fs::write(&stored, ofl_definition().to_string()).unwrap();

        let scan = FixtureScanner::new(library.path())
            .scan_files([("test-maker@test-fixture.json".to_owned(), stored.clone())]);

        assert!(scan.unloadable.is_empty());
        assert_eq!(scan.profiles[0].make, "Test Maker");
        assert_eq!(scan.profiles[0].file_path, stored);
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
        let scanner = FixtureScanner::new(library.path());
        let path = library.path().join("invalid.json");
        std::fs::write(&path, "{").unwrap();
        assert!(scanner.try_parse_file(&path).is_err());

        let mut definition = ofl_definition();
        definition.as_object_mut().unwrap().remove("$schema");
        std::fs::write(&path, definition.to_string()).unwrap();
        assert!(scanner.try_parse_file(&path).is_err());

        let mut definition: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/visualizer/moving-head-spot.json"
        ))
        .unwrap();
        definition["$schema"] = ofl_definition()["$schema"].clone();
        std::fs::write(&path, definition.to_string()).unwrap();
        assert!(scanner.try_parse_file(&path).is_err());
    }
}
