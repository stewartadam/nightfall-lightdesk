// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Copies of the library files a show uses, taken when the show is saved.
//!
//! A show keeps its own copy of every fixture profile and FX module it uses, so a change to the
//! shared library can't change the show. See ADR 9.
//!
//! The draft and each save record which files are such copies. A save leaves out a copy that the
//! show no longer uses. A file the show got any other way always stays, because the show can hold
//! the only one there is.

use std::collections::{BTreeMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use nightfall_showfile::ShowfileSnapshot;
use nightfall_showfile_storage::draft::{
    LibraryCopies, library_copies, resolve, write_library_copies,
};

/// Folder of a show that holds its fixture profiles.
#[cfg(feature = "fixture-library")]
const FIXTURES_DIR: &str = "fixtures";
/// Folder of a show, and of the data directory, that holds FX modules.
const FX_MODULES_DIR: &str = "fx-modules";

/// Library files to copy into a show, keyed by the name the show lists each one under.
pub(super) type LibraryFiles = BTreeMap<String, PathBuf>;

/// Show-relative names of the fixture profiles that a show holds and no fixture uses.
pub(super) type UnusedProfiles = HashSet<String>;

/// Returns the library file of every fixture profile the show's fixtures use, and the profiles
/// the show holds without using them.
///
/// A profile the show already holds and a built-in profile have no library file, so they are
/// left out. A held file that the library could not load is not reported as unused, because
/// nothing says which fixtures need it. The name carries the profile's revision, so two revisions
/// of one file stay apart and a later save finds the copy it made earlier.
#[cfg(feature = "fixture-library")]
pub(super) fn fixture_profiles(
    snapshot: &ShowfileSnapshot,
    library: &nightfall_fixture_library::manager::FixtureLibraryManager,
) -> (LibraryFiles, UnusedProfiles) {
    let held_name = |file: &String| format!("{FIXTURES_DIR}/{file}");
    let mut looked_up = HashSet::new();
    let mut files = LibraryFiles::new();
    let mut unused: UnusedProfiles = library
        .list_fixtures()
        .into_iter()
        .filter_map(|profile| profile.package_file.as_ref().map(held_name))
        .collect();
    for fixture in &snapshot.fixtures {
        let identity = (
            &fixture.make,
            &fixture.model,
            &fixture.mode,
            &fixture.library_asset_etag,
        );
        if !looked_up.insert(identity) {
            continue;
        }
        let Some(profile) = library.profile_for_fixture(fixture) else {
            continue;
        };
        if let Some(file) = &profile.package_file {
            unused.remove(&held_name(file));
            continue;
        }
        if profile.file_path.as_os_str().is_empty() {
            continue;
        }
        let Some(stem) = profile.file_path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let revision: String = profile
            .revision
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(8)
            .collect();
        let extension = profile
            .file_path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| format!(".{extension}"))
            .unwrap_or_default();
        files.insert(
            format!("{FIXTURES_DIR}/{stem}-{revision}{extension}"),
            profile.file_path.clone(),
        );
    }
    (files, unused)
}

/// Returns the library file of every FX module the show stores a definition for.
///
/// A module keeps its file name, because the show refers to it by that name.
pub(super) fn fx_modules(snapshot: &ShowfileSnapshot, data_dir: &Path) -> LibraryFiles {
    snapshot
        .fx_module
        .iter()
        .filter_map(|module| {
            let name = &module.module_name;
            if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
                return None;
            }
            let file_name = if name.ends_with(".wasm") {
                name.clone()
            } else {
                format!("{name}.wasm")
            };
            let source = data_dir.join(FX_MODULES_DIR).join(&file_name);
            Some((format!("{FX_MODULES_DIR}/{file_name}"), source))
        })
        .collect()
}

/// Copies into `draft` each of `files` that the show doesn't hold yet, and records the copies.
///
/// A file the draft has, or that an earlier save stored, is left alone: the show's copy only
/// changes when the user updates it. A file that can't be copied is logged and skipped, so a
/// module missing from the library doesn't stop the save.
pub(super) fn copy_missing(files: &LibraryFiles, draft: &Path) {
    let mut copied = LibraryCopies::new();
    for (name, source) in files {
        match copy_one(name, source, draft) {
            Ok(Some(sha256)) => {
                tracing::debug!("Copied {} into the show as {name}", source.display());
                copied.insert(name.clone(), sha256);
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(
                "Cannot copy {} into the show: {error}. The save refers to the library file.",
                source.display()
            ),
        }
    }
    if copied.is_empty() {
        return;
    }
    let recorded = library_copies(draft).and_then(|mut copies| {
        copies.extend(copied);
        write_library_copies(draft, &copies)
    });
    if let Err(error) = recorded {
        tracing::warn!(
            "Cannot record the library files copied into the show: {error}. They stay in the \
             show when it stops using them."
        );
    }
}

/// Copies one library file into the draft and returns the copy's digest, or `None` when there is
/// nothing to copy.
///
/// The copy is written beside its final place and renamed, so a reader never sees part of a file.
fn copy_one(name: &str, source: &Path, draft: &Path) -> io::Result<Option<String>> {
    let (_, held) = resolve(draft, name)?;
    if held.try_exists()? || !source.is_file() {
        return Ok(None);
    }
    let target = draft.join(name);
    let folder = target
        .parent()
        .ok_or_else(|| io::Error::other("Invalid file name"))?;
    std::fs::create_dir_all(folder)?;
    let mut copy = tempfile::NamedTempFile::new_in(draft)?;
    io::copy(&mut std::fs::File::open(source)?, copy.as_file_mut())?;
    copy.as_file().sync_all()?;
    let sha256 = nightfall_showfile_storage::file_digest(copy.path())?;
    copy.persist(&target).map_err(|error| error.error)?;
    Ok(Some(sha256))
}

/// Tells which of a draft's files are library copies, and which of those the show no longer uses.
pub(super) struct CopyUse<'a> {
    copies: LibraryCopies,
    modules: HashSet<String>,
    unused_profiles: &'a UnusedProfiles,
}

impl<'a> CopyUse<'a> {
    /// Reads the copies recorded in `draft` and compares them with what `snapshot` uses.
    ///
    /// Without a readable record every file counts as the user's, so nothing is dropped.
    pub(super) fn new(
        draft: &Path,
        snapshot: &ShowfileSnapshot,
        unused_profiles: &'a UnusedProfiles,
    ) -> Self {
        let copies = library_copies(draft).unwrap_or_else(|error| {
            tracing::warn!(
                "Cannot read which files of the show are library copies: {error}. Unused copies \
                 stay in the show."
            );
            LibraryCopies::new()
        });
        Self {
            copies,
            modules: fx_modules(snapshot, Path::new("")).into_keys().collect(),
            unused_profiles,
        }
    }

    /// Returns whether a copy is recorded under `name`, whatever the file there now contains.
    pub(super) fn records(&self, name: &str) -> bool {
        self.copies.contains_key(name)
    }

    /// Returns whether the file called `name` with these contents is a library copy.
    pub(super) fn is_copy(&self, name: &str, sha256: &str) -> bool {
        self.copies.get(name).is_some_and(|copy| copy == sha256)
    }

    /// Returns whether the file called `name` with these contents is a library copy that the show
    /// no longer uses.
    pub(super) fn is_unused_copy(&self, name: &str, sha256: &str) -> bool {
        let module = name
            .strip_prefix(FX_MODULES_DIR)
            .is_some_and(|rest| rest.starts_with('/'));
        self.is_copy(name, sha256)
            && if module {
                !self.modules.contains(name)
            } else {
                self.unused_profiles.contains(name)
            }
    }
}
