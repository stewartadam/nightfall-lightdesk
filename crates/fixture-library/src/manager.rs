// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Fixture library manager

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use bevy_ecs::prelude::*;
use nightfall_fixture_model::prelude::*;
use nightfall_fixtures::prelude::{Fixture, FixtureGeometry};
use uuid::Uuid;

use crate::commands::{UnloadableFixtureFile, UnloadableFixtureFileId};
use crate::gdtf_metadata::GdtfMetadata;
use crate::{FixtureLibraryError, Result};

/// Source of a fixture definition
#[derive(Debug, Clone)]
pub enum FixtureSource {
    /// GDTF fixture (metadata only - re-parse file for conversion)
    Gdtf(GdtfMetadata),
    /// OFL fixture (boxed to reduce enum size - OflFixture is ~752 bytes vs ~96 for GdtfMetadata)
    Ofl(Box<open_fixture_library::OflFixture>),
    /// Built-in nightfall fixture definition.
    BuiltIn {
        /// User-facing mode names exposed through the patch wizard, default first.
        modes: Vec<String>,
        /// Deterministic version string for the built-in definition.
        asset_etag: String,
    },
}

/// Default-selection precedence of a profile: source layer, file modification
/// time, then path.
type DefaultRank = (u8, Option<std::time::SystemTime>, PathBuf);

/// A fixture profile from the library
#[derive(Debug, Clone)]
pub struct FixtureProfile {
    /// Source format backing this profile.
    pub source: FixtureSource,
    /// Manufacturer name
    pub make: String,
    /// Model name
    pub model: String,
    /// Path of the file holding the definition, empty for built-ins.
    pub file_path: PathBuf,
    /// File name the open show lists the definition under, for definitions that belong to the
    /// show. The show can keep the contents under another name in its stored assets.
    pub package_file: Option<String>,
    /// Content fingerprint identifying this revision of the definition.
    pub revision: String,
}

impl FixtureProfile {
    /// Get available mode names
    pub fn mode_names(&self) -> Vec<String> {
        match &self.source {
            FixtureSource::Gdtf(metadata) => metadata.modes.clone(),
            FixtureSource::Ofl(ofl) => ofl.modes().iter().map(|m| m.name.clone()).collect(),
            FixtureSource::BuiltIn { modes, .. } => modes.clone(),
        }
    }

    /// Get the default mode name (first mode)
    pub fn default_mode(&self) -> Option<String> {
        self.mode_names().into_iter().next()
    }
}

/// Fixture library manager
///
/// Manages a collection of fixture definitions from GDTF and OFL files.
#[derive(Resource, Clone)]
pub struct FixtureLibraryManager {
    /// Profiles by revision key (make, model, revision); several revisions of
    /// one make/model coexist so patched fixtures keep their definition.
    fixtures: HashMap<(String, String, String), FixtureProfile>,
    /// Revision chosen by default for each (make, model): the one with the
    /// highest [`DefaultRank`], independent of scan order.
    latest: HashMap<(String, String), String>,
    /// Every file whose contents produced each revision key. Identical copies
    /// share one indexed profile, so deleting a revision removes all of them.
    copies: HashMap<(String, String, String), Vec<PathBuf>>,
    /// Conversions of file-backed profiles, reused for every fixture created
    /// from, previewing, or falling back to one revision and mode.
    conversions: ProfileConversions,
    /// Definition files in the library folders that failed to load, by file name.
    unloadable: Vec<UnloadableFixtureFile>,
    /// Library directory path
    library_path: PathBuf,
    /// Optional package library overlaid on installed profiles.
    showfile_directory: Option<PathBuf>,
}

impl FixtureLibraryManager {
    /// Create a new fixture library manager with the default library path
    pub fn new() -> Result<Self> {
        let library_path = Self::get_library_path()?;
        Self::with_path(library_path)
    }

    /// Create a new fixture library manager with a custom library path
    pub fn with_path(library_path: PathBuf) -> Result<Self> {
        let mut manager = Self {
            fixtures: HashMap::new(),
            latest: HashMap::new(),
            copies: HashMap::new(),
            conversions: ProfileConversions::default(),
            unloadable: Vec::new(),
            library_path,
            showfile_directory: None,
        };

        // Create library directory if it doesn't exist
        if !manager.library_path.exists() {
            std::fs::create_dir_all(&manager.library_path)?;
            tracing::info!(
                library_path = %manager.library_path.display(),
                "Created fixture library directory"
            );
        }

        // Scan for fixtures
        manager.scan()?;

        Ok(manager)
    }

    /// Reads installed and packaged profiles without creating or modifying either directory.
    pub fn read_from_directories(
        library_path: PathBuf,
        showfile_directory: Option<PathBuf>,
    ) -> Result<Self> {
        let mut manager = Self {
            fixtures: HashMap::new(),
            latest: HashMap::new(),
            copies: HashMap::new(),
            conversions: ProfileConversions::default(),
            unloadable: Vec::new(),
            library_path,
            showfile_directory,
        };
        manager.scan()?;
        Ok(manager)
    }

    /// Selects package-local definitions, rebuilding the index so a previous show's assets cannot leak.
    ///
    /// When no package library was selected yet, the index holds only built-in
    /// and installed profiles, so the package profiles are overlaid without
    /// rescanning the installed library. This keeps a fresh world's showfile
    /// load to one installed-library scan.
    pub fn set_showfile_directory(&mut self, directory: Option<PathBuf>) -> Result<()> {
        if self.showfile_directory.is_some() {
            self.showfile_directory = directory;
            return self.scan();
        }
        let Some(directory) = directory else {
            return Ok(());
        };
        let package = scan_package(&directory)?;
        self.showfile_directory = Some(directory);
        self.unloadable.extend(package.unloadable);
        sort_unloadable(&mut self.unloadable);
        for profile in package.profiles {
            self.insert_profile(profile);
        }
        tracing::info!(
            "Loaded {} fixtures from fixture library, built-ins, and showfile package",
            self.fixtures.len()
        );
        Ok(())
    }

    /// Returns the show package folder whose `fixtures` subfolder overlays the library, if
    /// one is selected.
    pub fn showfile_directory(&self) -> Option<&Path> {
        self.showfile_directory.as_deref()
    }

    /// Follows a staged package when its directory is renamed into place. Installed profiles
    /// and immutable files in the show's assets folder keep their original paths.
    pub fn relocate_showfile_directory(&mut self, directory: PathBuf) {
        let Some(previous) = self.showfile_directory.as_ref() else {
            return;
        };
        if previous == &directory {
            return;
        }
        for profile in self.fixtures.values_mut() {
            if let Ok(relative) = profile.file_path.strip_prefix(previous) {
                profile.file_path = directory.join(relative);
                if let FixtureSource::Gdtf(metadata) = &mut profile.source {
                    metadata.file_path = profile.file_path.clone();
                }
            }
        }
        for path in self.copies.values_mut().flatten() {
            if let Ok(relative) = path.strip_prefix(previous) {
                *path = directory.join(relative);
            }
        }
        // Converted geometry can include the archive path for its meshes.
        self.conversions = ProfileConversions::default();
        self.showfile_directory = Some(directory);
    }

    /// Get the platform-specific library path
    pub fn get_library_path() -> Result<PathBuf> {
        let data_dir = nightfall::nightfall_data_dir().ok_or_else(|| {
            FixtureLibraryError::InvalidDataDirectory(
                "Could not determine project directories".to_string(),
            )
        })?;

        Ok(data_dir.join("fixtures"))
    }

    /// Get the library directory path
    pub fn library_path(&self) -> &Path {
        &self.library_path
    }

    /// Scan the library directory for fixtures
    pub fn scan(&mut self) -> Result<()> {
        self.fixtures.clear();
        self.latest.clear();
        self.copies.clear();
        self.unloadable.clear();
        self.conversions = ProfileConversions::default();
        self.insert_builtin_profiles();

        let mut scan = crate::scanner::FixtureScanner::new(&self.library_path).scan()?;
        if let Some(directory) = &self.showfile_directory {
            let package = scan_package(directory)?;
            scan.profiles.extend(package.profiles);
            scan.unloadable.extend(package.unloadable);
        }

        for profile in scan.profiles {
            self.insert_profile(profile);
        }
        sort_unloadable(&mut scan.unloadable);
        self.unloadable = scan.unloadable;

        tracing::info!(
            "Loaded {} fixtures from fixture library and built-ins",
            self.fixtures.len()
        );

        Ok(())
    }

    /// List all available fixtures
    pub fn list_fixtures(&self) -> Vec<&FixtureProfile> {
        self.fixtures.values().collect()
    }

    /// Definition files the last scan found in the library folders but could not load.
    pub fn list_unloadable(&self) -> &[UnloadableFixtureFile] {
        &self.unloadable
    }

    /// Deletes a definition file the last scan could not load and stops listing it.
    ///
    /// Only files the scan reported can be deleted, so `file` never names a path outside the
    /// library folders.
    pub fn delete_unloadable(&mut self, file: &UnloadableFixtureFileId) -> Result<()> {
        let index = self
            .unloadable
            .iter()
            .position(|listed| {
                listed.file_name == file.file_name && listed.in_showfile == file.in_showfile
            })
            .ok_or_else(|| FixtureLibraryError::UnloadableNotFound(file.file_name.clone()))?;
        let package = self
            .showfile_directory
            .as_deref()
            .filter(|_| file.in_showfile);
        let path = if file.in_showfile {
            let package = package
                .ok_or_else(|| FixtureLibraryError::UnloadableNotFound(file.file_name.clone()))?;
            let name = format!("{PACKAGE_FIXTURES_DIR}/{}", file.file_name);
            nightfall_showfile_storage::draft::resolve(package, &name)
                .map_or_else(|_| package.join(&name), |(_, path)| path)
        } else {
            self.library_path.join(&file.file_name)
        };
        remove_definition_file(package, &path)?;
        tracing::info!(path = %path.display(), "Deleted unloadable fixture file");
        self.unloadable.remove(index);
        Ok(())
    }

    /// Indexes a profile under its revision and makes it the default for its
    /// make/model when it outranks the current default.
    ///
    /// Files with identical contents share a revision key; the highest-ranked
    /// copy is indexed and every copy's path is recorded for deletion, so the
    /// outcome does not depend on scan order.
    fn insert_profile(&mut self, profile: FixtureProfile) {
        let key = (
            profile.make.clone(),
            profile.model.clone(),
            profile.revision.clone(),
        );
        if !profile.file_path.as_os_str().is_empty() {
            self.copies
                .entry(key.clone())
                .or_default()
                .push(profile.file_path.clone());
        }
        let rank = self.default_rank(&profile);
        if self
            .fixtures
            .get(&key)
            .is_some_and(|indexed| self.default_rank(indexed) > rank)
        {
            return;
        }
        let identity = (key.0.clone(), key.1.clone());
        let outranks_default = self
            .latest
            .get(&identity)
            .and_then(|revision| {
                self.fixtures
                    .get(&(identity.0.clone(), identity.1.clone(), revision.clone()))
            })
            .is_none_or(|current| rank >= self.default_rank(current));
        if outranks_default {
            self.latest.insert(identity, key.2.clone());
        }
        self.fixtures.insert(key, profile);
    }

    /// Ranks a profile for default selection: package-local definitions beat
    /// installed ones, which beat built-ins; within a source the most recently
    /// modified file wins, and the path breaks remaining ties.
    fn default_rank(&self, profile: &FixtureProfile) -> DefaultRank {
        let source = if matches!(profile.source, FixtureSource::BuiltIn { .. }) {
            0
        } else if profile.package_file.is_some() {
            2
        } else {
            1
        };
        let modified = std::fs::metadata(&profile.file_path)
            .and_then(|metadata| metadata.modified())
            .ok();
        (source, modified, profile.file_path.clone())
    }

    /// Find the default (highest-ranked) revision of a fixture by manufacturer and model
    pub fn find_fixture(&self, make: &str, model: &str) -> Option<&FixtureProfile> {
        self.find_revision(make, model, None)
    }

    /// Find a specific revision of a fixture, or the default revision when `revision` is `None`.
    pub fn find_revision(
        &self,
        make: &str,
        model: &str,
        revision: Option<&str>,
    ) -> Option<&FixtureProfile> {
        let revision = match revision {
            Some(revision) => revision.to_string(),
            None => self
                .latest
                .get(&(make.to_string(), model.to_string()))?
                .clone(),
        };
        self.fixtures
            .get(&(make.to_string(), model.to_string(), revision))
    }

    /// Create a fixture instance from the default revision in the library.
    ///
    /// Returns a tuple of user-configurable `Fixture` data and optionally
    /// runtime-derived geometry (for GDTF and built-in sources).
    pub fn create_fixture(
        &self,
        make: &str,
        model: &str,
        mode: &str,
        id: u32,
    ) -> Result<(Fixture, Option<FixtureGeometry>)> {
        self.create_fixture_from_revision(make, model, None, mode, id)
    }

    /// Create a fixture instance from a specific library revision (or the default when `None`).
    ///
    /// The created fixture records the revision in `library_asset_etag`, so
    /// its geometry and parameters stay tied to that definition. File-backed
    /// profiles are converted once per revision and mode until the next scan;
    /// each instance copies that conversion with its own ID and UID.
    pub fn create_fixture_from_revision(
        &self,
        make: &str,
        model: &str,
        revision: Option<&str>,
        mode: &str,
        id: u32,
    ) -> Result<(Fixture, Option<FixtureGeometry>)> {
        let profile = self.find_revision(make, model, revision).ok_or_else(|| {
            FixtureLibraryError::NotFound {
                make: make.to_string(),
                model: model.to_string(),
            }
        })?;
        if matches!(profile.source, FixtureSource::BuiltIn { .. }) {
            let (mut fixture, geometry) = Self::convert_profile(profile, make, model, mode, id)?;
            fixture.library_asset_etag = Some(profile.revision.clone());
            return Ok((fixture, geometry));
        }

        let (mut fixture, geometry) = match &*self.conversions.get(profile, mode) {
            Some(converted) => {
                let mut fixture = converted.fixture.clone();
                fixture.identifiers.id = id;
                fixture.identifiers.uid = Uuid::new_v4();
                (fixture, converted.geometry.clone())
            }
            // Convert again to report why this mode cannot be created.
            None => Self::convert_profile(profile, make, model, mode, id)?,
        };
        fixture.library_asset_etag = Some(profile.revision.clone());
        Ok((
            fixture,
            geometry.map(|geometry| with_revision(geometry, profile)),
        ))
    }

    /// Converts one mode of a profile into a fixture and optional geometry, with every
    /// element's profile fixed up (see [`fix_up_element`]) whatever the profile's source.
    fn convert_profile(
        profile: &FixtureProfile,
        make: &str,
        model: &str,
        mode: &str,
        id: u32,
    ) -> Result<(Fixture, Option<FixtureGeometry>)> {
        let (mut fixture, geometry) = Self::convert_source(profile, make, model, mode, id)?;
        for element in &mut fixture.elements {
            fix_up_element(&mut element.parameters);
        }
        Ok((fixture, geometry))
    }

    /// Converts one mode of a profile from its source format, as the source describes it.
    fn convert_source(
        profile: &FixtureProfile,
        make: &str,
        model: &str,
        mode: &str,
        id: u32,
    ) -> Result<(Fixture, Option<FixtureGeometry>)> {
        match &profile.source {
            FixtureSource::Gdtf(metadata) => metadata.convert_mode(mode, id),
            FixtureSource::Ofl(ofl) => {
                crate::converters::ofl::convert_ofl_to_fixture(ofl, mode, id)
            }
            FixtureSource::BuiltIn { .. } => {
                if !profile.mode_names().iter().any(|name| name == mode) {
                    return Err(FixtureLibraryError::ModeNotFound {
                        make: make.to_string(),
                        model: model.to_string(),
                        mode: mode.to_string(),
                    });
                }

                nightfall_builtin_fixtures::find_builtin_fixture_profile(make, model)
                    .and_then(|builtin| {
                        Some((builtin.create_fixture(id, mode)?, builtin.geometry(mode)))
                    })
                    .ok_or_else(|| FixtureLibraryError::NotFound {
                        make: make.to_string(),
                        model: model.to_string(),
                    })
            }
        }
    }

    /// Get geometry for a patched fixture from the library.
    ///
    /// Uses the definition chosen by [`Self::profile_for_fixture`]. Returns
    /// `None` when no compatible definition exists or its source has no
    /// geometry.
    pub fn geometry_for_fixture(&self, fixture: &Fixture) -> Option<FixtureGeometry> {
        self.profile_geometry(self.profile_for_fixture(fixture)?, &fixture.mode)
    }

    /// Resolves the library definition that backs a patched fixture.
    ///
    /// Uses the revision the fixture was created from. When that revision is
    /// no longer available, the default revision is used only if converting it
    /// yields the same elements and parameter placement (the conversion is
    /// cached per revision and mode until the next scan); otherwise `None` is
    /// returned rather than pairing the fixture's controls with a different
    /// definition. Fixtures without a recorded revision use the default
    /// revision. Geometry lookup and showfile export share this so an export
    /// packages the definition the show renders with.
    pub fn profile_for_fixture(&self, fixture: &Fixture) -> Option<&FixtureProfile> {
        let (make, model) = (&fixture.make, &fixture.model);
        let recorded = fixture.library_asset_etag.as_deref();
        if let Some(profile) =
            recorded.and_then(|revision| self.find_revision(make, model, Some(revision)))
        {
            return Some(profile);
        }

        let profile = self.find_fixture(make, model)?;
        let Some(recorded) = recorded else {
            return Some(profile);
        };
        if matches!(profile.source, FixtureSource::BuiltIn { .. }) {
            return None;
        }
        if self
            .conversions
            .get(profile, &fixture.mode)
            .as_ref()
            .as_ref()
            .is_some_and(|candidate| same_element_structure(&candidate.fixture, fixture))
        {
            tracing::info!(
                make,
                model,
                recorded,
                available = profile.revision,
                "Using a structurally identical library revision for fixture"
            );
            Some(profile)
        } else {
            tracing::warn!(
                make,
                model,
                recorded,
                available = profile.revision,
                "Fixture's library revision is missing and the available revision differs; \
                 repatch the fixture to use it"
            );
            None
        }
    }

    /// Returns geometry for one mode of a profile, if its source provides geometry.
    fn profile_geometry(&self, profile: &FixtureProfile, mode: &str) -> Option<FixtureGeometry> {
        match &profile.source {
            FixtureSource::Gdtf(_) => self
                .conversions
                .get(profile, mode)
                .as_ref()
                .as_ref()
                .and_then(|converted| converted.geometry.clone())
                .map(|geometry| with_revision(geometry, profile)),
            FixtureSource::Ofl(_) => None, // OFL doesn't have geometry
            FixtureSource::BuiltIn { .. } => {
                nightfall_builtin_fixtures::find_builtin_fixture_profile(
                    &profile.make,
                    &profile.model,
                )?
                .geometry(mode)
            }
        }
    }

    /// Get the number of fixtures in the library
    pub fn fixture_count(&self) -> usize {
        self.fixtures.len()
    }

    /// Upload a fixture file to the library.
    ///
    /// Writes the file content to the library directory with the given filename.
    /// The file watcher will automatically detect the new file and trigger a rescan.
    pub fn upload_fixture(&self, filename: &str, content: &[u8]) -> Result<PathBuf> {
        // Validate filename extension
        let extension = Path::new(filename)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase());

        match extension.as_deref() {
            Some("gdtf") | Some("json") => {}
            _ => {
                return Err(FixtureLibraryError::InvalidDataDirectory(format!(
                    "Unsupported file format: {}. Only .gdtf and .json (OFL) files are supported.",
                    filename
                )));
            }
        }

        // Sanitize filename to prevent path traversal
        let safe_filename = Path::new(filename)
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| {
                FixtureLibraryError::InvalidDataDirectory(format!("Invalid filename: {}", filename))
            })?;
        // Windows cannot hold these characters in a name, and shows copy library files by name.
        let safe_filename = safe_filename.replace([':', '\\'], "_");

        let dest_path = self.library_path.join(safe_filename);

        // Write the file
        std::fs::write(&dest_path, content)?;

        tracing::info!(path = %dest_path.display(), "Uploaded fixture file");

        Ok(dest_path)
    }

    /// Delete a fixture from the library by make and model.
    ///
    /// Removes the fixture file from disk. The file watcher will automatically
    /// detect the removal and trigger a rescan.
    pub fn delete_fixture(&mut self, make: &str, model: &str) -> Result<()> {
        self.delete_fixture_revision(make, model, None)
    }

    /// Delete one revision of a fixture (the default revision when `revision` is `None`).
    ///
    /// Removes every installed file with that revision's contents from disk, so an
    /// identical copy cannot bring it back. The open show's own copy stays, because the
    /// show keeps working when the library changes, and the revision then stays listed as
    /// the show's. A revision that only the open show holds is removed from the show. The
    /// file watcher will automatically detect the removal and trigger a rescan.
    pub fn delete_fixture_revision(
        &mut self,
        make: &str,
        model: &str,
        revision: Option<&str>,
    ) -> Result<()> {
        let profile = self.find_revision(make, model, revision).ok_or_else(|| {
            FixtureLibraryError::NotFound {
                make: make.to_string(),
                model: model.to_string(),
            }
        })?;

        if matches!(&profile.source, FixtureSource::BuiltIn { .. }) {
            return Err(FixtureLibraryError::InvalidDataDirectory(format!(
                "Cannot delete built-in fixture: {} {}",
                make, model
            )));
        }

        let key = (
            make.to_string(),
            model.to_string(),
            profile.revision.clone(),
        );
        let indexed_path = profile.file_path.clone();
        let copies = self
            .copies
            .get(&key)
            .cloned()
            .unwrap_or_else(|| vec![indexed_path]);
        let (installed, held_by_show): (Vec<_>, Vec<_>) = copies
            .into_iter()
            .partition(|path| path.starts_with(&self.library_path));
        if !installed.is_empty() && !held_by_show.is_empty() {
            for file_path in installed {
                std::fs::remove_file(&file_path).or_else(|error| match error.kind() {
                    std::io::ErrorKind::NotFound => Ok(()),
                    _ => Err(error),
                })?;
                tracing::info!(
                    path = %file_path.display(),
                    make,
                    model,
                    "Deleted fixture file, the open show keeps its own copy"
                );
            }
            // The show's copy takes the revision's place in the index.
            return self.scan();
        }

        // Remove from our cache first
        let file_paths = if installed.is_empty() {
            held_by_show
        } else {
            installed
        };
        self.copies.remove(&key);
        self.fixtures.remove(&key);
        self.conversions = ProfileConversions::default();
        let identity = (key.0.clone(), key.1.clone());
        if self.latest.get(&identity) == Some(&key.2) {
            self.latest.remove(&identity);
            if let Some(promoted) = self
                .fixtures
                .values()
                .filter(|profile| profile.make == key.0 && profile.model == key.1)
                .max_by_key(|profile| self.default_rank(profile))
            {
                self.latest.insert(identity, promoted.revision.clone());
            }
        }

        // Delete every identical copy so none reappears on rescan
        for file_path in file_paths {
            if remove_definition_file(self.showfile_directory.as_deref(), &file_path)? {
                tracing::info!(
                    path = %file_path.display(),
                    make,
                    model,
                    "Deleted fixture file"
                );
            } else {
                tracing::warn!(
                    path = %file_path.display(),
                    make,
                    model,
                    "Fixture file was already removed"
                );
            }
        }

        Ok(())
    }

    /// Insert built-in fixture profiles, preserving any file-backed duplicates added later.
    fn insert_builtin_profiles(&mut self) {
        for profile in builtin_fixture_profiles() {
            self.insert_profile(profile);
        }
    }
}

/// Name of the folder of a show package that holds its fixture definitions.
const PACKAGE_FIXTURES_DIR: &str = "fixtures";

/// Loads the fixture definitions of the show package at `directory`, marking each definition
/// and each file that fails to load as part of the show.
///
/// A working draft lists definitions that its show's saves store without holding a copy, so
/// the files are taken from the draft's file list instead of from its `fixtures` folder alone.
fn scan_package(directory: &Path) -> Result<crate::scanner::LibraryScan> {
    let folder = directory.join(PACKAGE_FIXTURES_DIR);
    let files = nightfall_showfile_storage::draft::list(directory, PACKAGE_FIXTURES_DIR)?;
    let names: HashMap<PathBuf, String> = files
        .iter()
        .map(|(name, path)| (path.clone(), name.clone()))
        .collect();
    let mut scan = crate::scanner::FixtureScanner::new(&folder).scan_files(files);
    for profile in &mut scan.profiles {
        profile.package_file = names.get(&profile.file_path).cloned();
    }
    for file in &mut scan.unloadable {
        file.in_showfile = true;
    }
    Ok(scan)
}

/// Removes one fixture definition file from disk.
///
/// A file in the stored assets of the open show at `package` stays on disk, because earlier
/// saves still use it. The show's draft stops listing it instead, so the next save leaves it
/// out. Files that are already gone are not an error.
fn remove_definition_file(package: Option<&Path>, path: &Path) -> std::io::Result<bool> {
    if let Some(package) = package
        && !path.starts_with(package)
        && nightfall_showfile_storage::draft::unshare_asset(package, path)?
    {
        return Ok(true);
    }
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Orders unloadable files with installed library files before package files, each by file name.
fn sort_unloadable(files: &mut [UnloadableFixtureFile]) {
    files.sort_by(|a, b| (a.in_showfile, &a.file_name).cmp(&(b.in_showfile, &b.file_name)));
}

/// Compute a deterministic content fingerprint for a fixture source file.
pub fn fixture_source_version(source_path: &Path) -> Result<String> {
    let bytes = std::fs::read(source_path)?;
    Ok(nightfall_fixture_model::prelude::fixture_asset_etag(&bytes))
}

/// Return built-in profiles that should be available even when no fixture files are installed.
fn builtin_fixture_profiles() -> impl Iterator<Item = FixtureProfile> {
    nightfall_builtin_fixtures::builtin_fixture_profiles()
        .iter()
        .map(|profile| FixtureProfile {
            source: FixtureSource::BuiltIn {
                modes: profile.mode_names(),
                asset_etag: profile.asset_etag.to_string(),
            },
            make: profile.make.to_string(),
            model: profile.model.to_string(),
            file_path: PathBuf::new(),
            package_file: None,
            revision: profile.asset_etag.to_string(),
        })
}

impl Default for FixtureLibraryManager {
    fn default() -> Self {
        Self::new().expect("Failed to create fixture library manager")
    }
}

/// Make, model, revision and mode of one cached conversion.
type ConversionKey = (String, String, String, String);

/// One mode of a file-backed profile, converted once for its revision.
#[derive(Debug)]
struct ConvertedMode {
    /// Fixture template with placeholder identifiers.
    fixture: Fixture,
    /// Geometry from the source file, when the format provides one.
    geometry: Option<FixtureGeometry>,
}

/// Conversion of one (revision, mode), filled by whichever caller needs it first;
/// `None` records a mode that failed to convert.
type ConversionSlot = Arc<OnceLock<Arc<Option<ConvertedMode>>>>;

/// Conversions of file-backed profiles keyed by revision key and mode.
///
/// Converting a GDTF profile parses its archive and probes its meshes, so each
/// (revision, mode) is converted once: creating many instances, previewing,
/// fallback compatibility checks and geometry lookup all reuse the result.
/// Failed conversions are cached too, so geometry lookups do not retry them per
/// fixture. Clones of the manager share the cache; replacing it after the index
/// changes leaves clones of the previous index with their own consistent cache.
#[derive(Debug, Default, Clone)]
struct ProfileConversions(Arc<Mutex<HashMap<ConversionKey, ConversionSlot>>>);

impl ProfileConversions {
    /// Returns one mode of a file-backed profile, converting it on first use.
    ///
    /// The map lock is held only to find the mode's slot, so converting one
    /// archive never blocks lookups of other modes, including from clones.
    fn get(&self, profile: &FixtureProfile, mode: &str) -> Arc<Option<ConvertedMode>> {
        let key = (
            profile.make.clone(),
            profile.model.clone(),
            profile.revision.clone(),
            mode.to_string(),
        );
        let slot = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key)
            .or_default()
            .clone();
        slot.get_or_init(|| Arc::new(convert_mode(profile, mode)))
            .clone()
    }

    /// Returns how many (revision, mode) conversions have been requested.
    #[cfg(test)]
    fn len(&self) -> usize {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
}

/// Converts one mode of a file-backed profile, logging why a mode fails.
fn convert_mode(profile: &FixtureProfile, mode: &str) -> Option<ConvertedMode> {
    FixtureLibraryManager::convert_profile(profile, &profile.make, &profile.model, mode, 0)
        .inspect_err(|error| {
            tracing::debug!(
                make = profile.make,
                model = profile.model,
                mode,
                %error,
                "Library fixture mode failed to convert"
            );
        })
        .ok()
        .map(|(fixture, geometry)| ConvertedMode { fixture, geometry })
}

/// Returns whether two fixtures expose the same elements and parameter placement.
///
/// Programming refers to elements by index and parameters by attribute, and
/// output depends on resolution and slots, so any difference in these means
/// one definition cannot stand in for the other.
fn same_element_structure(left: &Fixture, right: &Fixture) -> bool {
    left.elements.len() == right.elements.len()
        && left
            .elements
            .iter()
            .zip(&right.elements)
            .all(|(left, right)| {
                left.label == right.label
                    && left.parameters.len() == right.parameters.len()
                    && left
                        .parameters
                        .iter()
                        .zip(&right.parameters)
                        .all(|(left, right)| {
                            left.attribute == right.attribute
                                && left.resolution == right.resolution
                                && left.dmx_slots == right.dmx_slots
                        })
            })
}

/// Tags geometry with the profile revision it was built from, versioning its resource URLs.
fn with_revision(mut geometry: FixtureGeometry, profile: &FixtureProfile) -> FixtureGeometry {
    geometry.gdtf_revision = Some(profile.revision.clone());
    geometry
}

#[cfg(test)]
mod revision_tests {
    use nightfall_gdtf_import::testing::{
        ChannelSpec, GdtfBuilder, GeometrySpec, ModeSpec, translation,
    };

    use super::*;

    /// Builds a one-channel archive whose root geometry name and offset vary per revision.
    fn revision(root: &str, z: f64, attribute: &str) -> GdtfBuilder {
        GdtfBuilder::new("Rev Test", "Fixture")
            .geometry(GeometrySpec::generic(root).at(translation(0.0, 0.0, z)))
            .mode(ModeSpec::new("Mode", root).channel(ChannelSpec::new(root, attribute, &[1])))
    }

    /// Writes archives to a fresh library directory and scans it.
    fn library(revisions: &[(&str, GdtfBuilder)]) -> (tempfile::TempDir, FixtureLibraryManager) {
        let dir = tempfile::tempdir().unwrap();
        for (file, builder) in revisions {
            builder.write_to(&dir.path().join(file));
        }
        let manager = FixtureLibraryManager::with_path(dir.path().to_path_buf()).unwrap();
        (dir, manager)
    }

    /// Verifies two revisions of one make/model are both listed and individually addressable.
    #[test]
    fn revisions_of_one_model_coexist() {
        let (_dir, manager) = library(&[
            ("a.gdtf", revision("Body", 0.0, "Dimmer")),
            ("b.gdtf", revision("Body", 0.5, "Dimmer")),
        ]);
        let revisions: Vec<&FixtureProfile> = manager
            .list_fixtures()
            .into_iter()
            .filter(|profile| profile.make == "Rev Test")
            .collect();
        assert_eq!(revisions.len(), 2);
        for profile in revisions {
            let found = manager
                .find_revision("Rev Test", "Fixture", Some(&profile.revision))
                .unwrap();
            assert_eq!(found.file_path, profile.file_path);
        }
        assert!(manager.find_fixture("Rev Test", "Fixture").is_some());
    }

    /// Verifies a fixture keeps its own revision's geometry even when another revision is the default.
    #[test]
    fn geometry_follows_the_fixtures_revision() {
        let (_dir, manager) = library(&[
            ("a.gdtf", revision("Body", 0.0, "Dimmer")),
            ("b.gdtf", revision("Body", 0.5, "Dimmer")),
        ]);
        for profile in manager.list_fixtures() {
            if profile.make != "Rev Test" {
                continue;
            }
            let (fixture, geometry) = manager
                .create_fixture_from_revision(
                    "Rev Test",
                    "Fixture",
                    Some(&profile.revision),
                    "Mode",
                    1,
                )
                .unwrap();
            assert_eq!(
                fixture.library_asset_etag.as_deref(),
                Some(profile.revision.as_str())
            );
            assert_eq!(manager.geometry_for_fixture(&fixture), geometry);
        }
    }

    /// Verifies built-in fixtures are patched with their type's geometry, tagged with the
    /// built-in revision so the show keeps it, and that patched built-ins find it again.
    #[test]
    fn builtin_fixtures_come_with_their_geometry() {
        let (_dir, manager) = library(&[]);
        let (fixture, geometry) = manager
            .create_fixture("Generic", "100-segment LED Bar", "RGB", 1)
            .unwrap();
        let geometry = geometry.expect("built-in should have geometry");
        assert_eq!(geometry.gdtf_revision, fixture.library_asset_etag);
        assert_eq!(manager.geometry_for_fixture(&fixture), Some(geometry));
    }

    /// Verifies patching fixes up the profile: a CTO channel left at GDTF's 0-1 default range
    /// is patched in Kelvin, for the fresh conversion and the cached one alike.
    #[test]
    fn patched_fixtures_are_fixed_up() {
        let (_dir, manager) = library(&[("a.gdtf", revision("Body", 0.0, "CTO"))]);
        for id in [1, 2] {
            let (fixture, _) = manager
                .create_fixture("Rev Test", "Fixture", "Mode", id)
                .unwrap();
            let function = &fixture.elements[0].parameters[0].functions[0];
            assert_eq!(
                (function.physical_from, function.physical_to),
                (6500.0, 3200.0)
            );
        }
    }

    /// Verifies a missing revision falls back only to a structurally identical definition.
    #[test]
    fn missing_revision_falls_back_only_when_structure_matches() {
        let (_dir, manager) = library(&[("b.gdtf", revision("Body", 0.5, "Dimmer"))]);
        let (mut fixture, _) = manager
            .create_fixture("Rev Test", "Fixture", "Mode", 1)
            .unwrap();
        fixture.library_asset_etag = Some("deleted-revision".to_string());
        assert!(manager.geometry_for_fixture(&fixture).is_some());

        let (_dir, changed) = library(&[("c.gdtf", revision("Body", 0.5, "Zoom"))]);
        assert_eq!(changed.geometry_for_fixture(&fixture), None);
    }

    /// Verifies the most recently modified revision is the default regardless
    /// of which file the directory scan yields last.
    #[test]
    fn default_revision_is_the_most_recently_modified() {
        let dir = tempfile::tempdir().unwrap();
        let older = dir.path().join("z-older.gdtf");
        let newer = dir.path().join("a-newer.gdtf");
        revision("Body", 0.0, "Dimmer").write_to(&older);
        revision("Body", 0.5, "Dimmer").write_to(&newer);
        let now = std::time::SystemTime::now();
        for (path, age) in [(&older, 120), (&newer, 60)] {
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(now - std::time::Duration::from_secs(age))
                .unwrap();
        }
        let manager = FixtureLibraryManager::with_path(dir.path().to_path_buf()).unwrap();
        let default = manager.find_fixture("Rev Test", "Fixture").unwrap();
        assert_eq!(default.file_path, newer);
    }

    /// Verifies a fixture whose recorded revision is gone resolves to the
    /// structurally identical default, so export can package it.
    #[test]
    fn missing_revision_resolves_to_compatible_profile() {
        let (_dir, manager) = library(&[("b.gdtf", revision("Body", 0.5, "Dimmer"))]);
        let (mut fixture, _) = manager
            .create_fixture("Rev Test", "Fixture", "Mode", 1)
            .unwrap();
        fixture.library_asset_etag = Some("deleted-revision".to_string());
        let profile = manager.profile_for_fixture(&fixture).unwrap();
        assert!(profile.file_path.ends_with("b.gdtf"));
    }

    /// Verifies deleting the default revision promotes a remaining one.
    #[test]
    fn deleting_default_revision_promotes_another() {
        let (_dir, mut manager) = library(&[
            ("a.gdtf", revision("Body", 0.0, "Dimmer")),
            ("b.gdtf", revision("Body", 0.5, "Dimmer")),
        ]);
        let default = manager
            .find_fixture("Rev Test", "Fixture")
            .unwrap()
            .revision
            .clone();
        manager
            .delete_fixture_revision("Rev Test", "Fixture", Some(&default))
            .unwrap();
        let remaining = manager.find_fixture("Rev Test", "Fixture").unwrap();
        assert_ne!(remaining.revision, default);
    }

    /// Sets a file's modification time to `age_secs` seconds ago.
    fn age(path: &Path, age_secs: u64) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs))
            .unwrap();
    }

    /// Verifies identical copies index the most recently modified file
    /// whichever copy the scan yields first.
    #[test]
    fn identical_copies_index_the_highest_ranked_file() {
        for newer_name in ["a-copy.gdtf", "z-copy.gdtf"] {
            let dir = tempfile::tempdir().unwrap();
            let older = dir.path().join(if newer_name == "a-copy.gdtf" {
                "z-copy.gdtf"
            } else {
                "a-copy.gdtf"
            });
            let newer = dir.path().join(newer_name);
            revision("Body", 0.0, "Dimmer").write_to(&older);
            revision("Body", 0.0, "Dimmer").write_to(&newer);
            age(&older, 120);
            age(&newer, 60);
            let manager = FixtureLibraryManager::with_path(dir.path().to_path_buf()).unwrap();
            let default = manager.find_fixture("Rev Test", "Fixture").unwrap();
            assert_eq!(default.file_path, newer);
        }
    }

    /// An uploaded file never keeps a colon or a backslash in its name, because Windows cannot
    /// hold such a file and shows copy library files by name.
    #[test]
    fn uploaded_file_names_lose_colons_and_backslashes() {
        let (dir, manager) = library(&[]);
        let stored = manager.upload_fixture("spot: v2\\b.gdtf", b"data").unwrap();
        assert_eq!(stored, dir.path().join("spot_ v2_b.gdtf"));
    }

    /// Verifies deleting a revision removes every identical copy, so a
    /// rescan does not bring it back.
    #[test]
    fn deleting_a_revision_removes_identical_copies() {
        let (dir, mut manager) = library(&[
            ("a.gdtf", revision("Body", 0.0, "Dimmer")),
            ("b.gdtf", revision("Body", 0.0, "Dimmer")),
        ]);
        manager.delete_fixture("Rev Test", "Fixture").unwrap();
        assert!(!dir.path().join("a.gdtf").exists());
        assert!(!dir.path().join("b.gdtf").exists());
        manager.scan().unwrap();
        assert!(manager.find_fixture("Rev Test", "Fixture").is_none());
    }

    /// Verifies deleting a revision that the open show also holds removes only the installed
    /// file, keeps the show's copy indexed as the show's, and that a second delete removes it.
    #[test]
    fn deleting_a_revision_keeps_the_open_shows_copy() {
        let (dir, mut manager) = library(&[("a.gdtf", revision("Body", 0.0, "Dimmer"))]);
        let show = tempfile::tempdir().unwrap();
        let held = show.path().join("fixtures/held.gdtf");
        std::fs::create_dir(held.parent().unwrap()).unwrap();
        std::fs::copy(dir.path().join("a.gdtf"), &held).unwrap();
        manager
            .set_showfile_directory(Some(show.path().to_path_buf()))
            .unwrap();

        manager.delete_fixture("Rev Test", "Fixture").unwrap();
        assert!(!dir.path().join("a.gdtf").exists());
        assert!(held.exists());
        let profile = manager.find_fixture("Rev Test", "Fixture").unwrap();
        assert_eq!(profile.package_file.as_deref(), Some("held.gdtf"));

        manager.delete_fixture("Rev Test", "Fixture").unwrap();
        assert!(!held.exists());
        assert!(manager.find_fixture("Rev Test", "Fixture").is_none());
    }

    /// Verifies a working draft's fixture definitions are found in its show's stored assets and
    /// listed under the name the show knows them by, and that deleting one keeps the stored
    /// file for the show's earlier saves.
    #[test]
    fn package_definitions_load_from_stored_assets() {
        use nightfall_showfile_storage::{Asset, draft::write_shared_assets};
        let (_dir, mut manager) = library(&[]);
        let show = tempfile::tempdir().unwrap();
        let draft = show.path().join("draft");
        let assets = show.path().join("assets");
        std::fs::create_dir_all(&draft).unwrap();
        std::fs::create_dir_all(&assets).unwrap();
        let stored = assets.join("spot-0a1b2c3d.gdtf");
        revision("Body", 0.0, "Dimmer").write_to(&stored);
        let shared = Asset {
            file: "spot-0a1b2c3d.gdtf".into(),
            sha256: "0".repeat(64),
            library_copy: false,
        };
        write_shared_assets(&draft, &[("fixtures/spot.gdtf".into(), shared)].into()).unwrap();

        manager.set_showfile_directory(Some(draft.clone())).unwrap();
        let profile = manager.find_fixture("Rev Test", "Fixture").unwrap();
        assert_eq!(profile.file_path, stored);
        assert_eq!(profile.package_file.as_deref(), Some("spot.gdtf"));

        manager.delete_fixture("Rev Test", "Fixture").unwrap();
        assert!(stored.is_file());
        manager.scan().unwrap();
        assert!(manager.find_fixture("Rev Test", "Fixture").is_none());
    }

    /// Verifies the manager lists installed and packaged files that fail to load apart, even
    /// when both folders hold the same file name, and forgets a file once a rescan no longer
    /// finds it.
    #[test]
    fn unloadable_files_follow_the_latest_scan() {
        let (dir, mut manager) = library(&[("a.gdtf", revision("Body", 0.0, "Dimmer"))]);
        std::fs::write(dir.path().join("broken.gdtf"), b"not a zip").unwrap();
        let package = tempfile::tempdir().unwrap();
        std::fs::create_dir(package.path().join("fixtures")).unwrap();
        std::fs::write(package.path().join("fixtures/broken.gdtf"), b"").unwrap();

        manager.scan().unwrap();
        let names = |manager: &FixtureLibraryManager| {
            manager
                .list_unloadable()
                .iter()
                .map(|file| (file.file_name.clone(), file.in_showfile))
                .collect::<Vec<_>>()
        };
        let installed = ("broken.gdtf".to_string(), false);
        let packaged = ("broken.gdtf".to_string(), true);
        assert_eq!(names(&manager), [installed.clone()]);
        manager
            .set_showfile_directory(Some(package.path().to_path_buf()))
            .unwrap();
        assert_eq!(names(&manager), [installed, packaged.clone()]);

        std::fs::remove_file(dir.path().join("broken.gdtf")).unwrap();
        manager.scan().unwrap();
        assert_eq!(names(&manager), [packaged]);
        assert!(manager.find_fixture("Rev Test", "Fixture").is_some());
    }

    /// Verifies deleting an unloadable file removes only that folder's copy, and that a file
    /// the scan never reported is refused rather than deleted.
    #[test]
    fn deleting_an_unloadable_file_removes_only_that_copy() {
        let (dir, mut manager) = library(&[]);
        let package = tempfile::tempdir().unwrap();
        std::fs::create_dir(package.path().join("fixtures")).unwrap();
        for folder in [dir.path().to_path_buf(), package.path().join("fixtures")] {
            std::fs::write(folder.join("broken.gdtf"), b"not a zip").unwrap();
        }
        std::fs::write(dir.path().join("notes.txt"), "keep me").unwrap();
        manager.scan().unwrap();
        manager
            .set_showfile_directory(Some(package.path().to_path_buf()))
            .unwrap();

        let installed = UnloadableFixtureFileId {
            file_name: "broken.gdtf".to_string(),
            in_showfile: false,
        };
        manager.delete_unloadable(&installed).unwrap();
        assert!(!dir.path().join("broken.gdtf").exists());
        assert!(package.path().join("fixtures/broken.gdtf").exists());
        assert_eq!(manager.list_unloadable().len(), 1);
        assert!(manager.list_unloadable()[0].in_showfile);

        let unlisted = UnloadableFixtureFileId {
            file_name: "notes.txt".to_string(),
            in_showfile: false,
        };
        assert!(manager.delete_unloadable(&unlisted).is_err());
        assert!(dir.path().join("notes.txt").exists());
    }

    /// Verifies fixtures falling back from a missing revision share one
    /// conversion of the default revision per mode.
    #[test]
    fn fallback_conversion_is_reused_across_fixtures() {
        let (_dir, manager) = library(&[("b.gdtf", revision("Body", 0.5, "Dimmer"))]);
        for id in 1..=3 {
            let (mut fixture, _) = manager
                .create_fixture("Rev Test", "Fixture", "Mode", id)
                .unwrap();
            fixture.library_asset_etag = Some("deleted-revision".to_string());
            assert!(manager.profile_for_fixture(&fixture).is_some());
            assert!(manager.geometry_for_fixture(&fixture).is_some());
        }
        assert_eq!(manager.conversions.len(), 1);
    }

    /// Verifies repeated instances reuse one conversion, even once the source is
    /// unreadable, while each still receives its own identifiers and the geometry
    /// provider's clone shares the cache.
    #[test]
    fn repeated_instances_reuse_one_conversion() {
        let (dir, manager) = library(&[("a.gdtf", revision("Body", 0.0, "Dimmer"))]);
        let (first, first_geometry) = manager
            .create_fixture("Rev Test", "Fixture", "Mode", 1)
            .unwrap();
        std::fs::remove_file(dir.path().join("a.gdtf")).unwrap();

        let (second, second_geometry) = manager
            .create_fixture("Rev Test", "Fixture", "Mode", 2)
            .expect("the cached conversion should not reread the archive");
        assert_eq!(
            (first.identifiers.id, second.identifiers.id),
            (1, 2),
            "each instance keeps its requested ID"
        );
        assert_ne!(first.identifiers.uid, second.identifiers.uid);
        assert_eq!(first.library_asset_etag, second.library_asset_etag);
        assert!(first_geometry.is_some());
        assert_eq!(first_geometry, second_geometry);
        assert_eq!(
            manager.clone().geometry_for_fixture(&second),
            second_geometry
        );
        assert_eq!(manager.conversions.len(), 1);
    }

    /// Verifies a rescan discards cached conversions without disturbing clones
    /// of the previous index.
    #[test]
    fn rescan_replaces_cached_conversions() {
        let (dir, mut manager) = library(&[("a.gdtf", revision("Body", 0.0, "Dimmer"))]);
        let (fixture, _) = manager
            .create_fixture("Rev Test", "Fixture", "Mode", 1)
            .unwrap();
        let previous_index = manager.clone();
        std::fs::remove_file(dir.path().join("a.gdtf")).unwrap();

        manager.scan().unwrap();

        assert!(manager.find_fixture("Rev Test", "Fixture").is_none());
        assert!(manager.conversions.len() == 0);
        assert!(previous_index.geometry_for_fixture(&fixture).is_some());
    }

    /// Writes one single-channel package archive for a model under a show directory.
    fn package(model: &str) -> tempfile::TempDir {
        let show = tempfile::tempdir().unwrap();
        std::fs::create_dir(show.path().join("fixtures")).unwrap();
        GdtfBuilder::new("Rev Test", model)
            .geometry(GeometrySpec::generic("Body"))
            .mode(ModeSpec::new("Mode", "Body").channel(ChannelSpec::new("Body", "Dimmer", &[1])))
            .write_to(&show.path().join("fixtures").join(format!("{model}.gdtf")));
        show
    }

    /// A package rename moves both the indexed file and all copies remembered for deletion.
    #[test]
    fn staged_package_rename_preserves_fixture_paths() {
        let (_dir, mut manager) = library(&[]);
        let staged = package("Spot");
        let show = tempfile::tempdir().unwrap();
        let draft = show.path().join("draft");
        manager
            .set_showfile_directory(Some(staged.path().to_owned()))
            .unwrap();
        std::fs::rename(staged.path(), &draft).unwrap();
        manager.relocate_showfile_directory(draft.clone());
        let profile = manager.find_fixture("Rev Test", "Spot").unwrap();
        assert_eq!(profile.file_path, draft.join("fixtures/Spot.gdtf"));
        let (_, geometry) = manager
            .create_fixture("Rev Test", "Spot", "Mode", 1)
            .unwrap();
        assert!(geometry.is_some());
        manager.delete_fixture("Rev Test", "Spot").unwrap();
        assert!(!draft.join("fixtures/Spot.gdtf").exists());
    }

    /// Returns the sorted make/model/revision keys the manager indexes.
    fn indexed_keys(manager: &FixtureLibraryManager) -> Vec<(String, String, String)> {
        let mut keys: Vec<_> = manager.fixtures.keys().cloned().collect();
        keys.sort();
        keys
    }

    /// Verifies overlaying a first package matches a full rescan, and switching
    /// packages still drops the previous show's profiles.
    #[test]
    fn package_overlay_matches_rescan_and_switching_drops_previous_package() {
        let (dir, mut manager) = library(&[("a.gdtf", revision("Body", 0.0, "Dimmer"))]);
        let first = package("First");
        let second = package("Second");

        manager
            .set_showfile_directory(Some(first.path().to_path_buf()))
            .unwrap();
        let rescanned = FixtureLibraryManager::read_from_directories(
            dir.path().to_path_buf(),
            Some(first.path().to_path_buf()),
        )
        .unwrap();
        assert_eq!(indexed_keys(&manager), indexed_keys(&rescanned));
        assert!(manager.find_fixture("Rev Test", "First").is_some());

        manager
            .set_showfile_directory(Some(second.path().to_path_buf()))
            .unwrap();
        assert!(manager.find_fixture("Rev Test", "First").is_none());
        assert!(manager.find_fixture("Rev Test", "Second").is_some());
        assert!(manager.find_fixture("Rev Test", "Fixture").is_some());
    }
}
