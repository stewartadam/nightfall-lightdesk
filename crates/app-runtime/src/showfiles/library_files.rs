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

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use nightfall_showfile::ShowfileSnapshot;
use nightfall_showfile_storage::draft::resolve;

/// Folder of a show that holds its fixture profiles.
#[cfg(feature = "fixture-library")]
const FIXTURES_DIR: &str = "fixtures";
/// Folder of a show, and of the data directory, that holds FX modules.
const FX_MODULES_DIR: &str = "fx-modules";

/// Library files to copy into a show, keyed by the name the show lists each one under.
pub(super) type LibraryFiles = BTreeMap<String, PathBuf>;

/// Returns the library file of every fixture profile the show's fixtures use.
///
/// A profile the show already holds and a built-in profile have no library file, so they are
/// left out. The name carries the profile's revision, so two revisions of one file stay apart and
/// a later save finds the copy it made earlier.
#[cfg(feature = "fixture-library")]
pub(super) fn fixture_profiles(
    snapshot: &ShowfileSnapshot,
    library: &nightfall_fixture_library::manager::FixtureLibraryManager,
) -> LibraryFiles {
    let mut looked_up = std::collections::HashSet::new();
    let mut files = LibraryFiles::new();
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
        if profile.package_file.is_some() || profile.file_path.as_os_str().is_empty() {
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
    files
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

/// Copies into `draft` each of `files` that the show doesn't hold yet.
///
/// A file the draft has, or that an earlier save stored, is left alone: the show's copy only
/// changes when the user updates it. A file that can't be copied is logged and skipped, so a
/// module missing from the library doesn't stop the save.
pub(super) fn copy_missing(files: &LibraryFiles, draft: &Path) {
    for (name, source) in files {
        match copy_one(name, source, draft) {
            Ok(true) => tracing::debug!("Copied {} into the show as {name}", source.display()),
            Ok(false) => {}
            Err(error) => tracing::warn!(
                "Cannot copy {} into the show: {error}. The save refers to the library file.",
                source.display()
            ),
        }
    }
}

/// Copies one library file into the draft and returns whether it wrote a copy.
///
/// The copy is written beside its final place and renamed, so a reader never sees part of a file.
fn copy_one(name: &str, source: &Path, draft: &Path) -> io::Result<bool> {
    let (_, held) = resolve(draft, name)?;
    if held.try_exists()? || !source.is_file() {
        return Ok(false);
    }
    let target = draft.join(name);
    let folder = target
        .parent()
        .ok_or_else(|| io::Error::other("Invalid file name"))?;
    std::fs::create_dir_all(folder)?;
    let mut copy = tempfile::NamedTempFile::new_in(draft)?;
    io::copy(&mut std::fs::File::open(source)?, copy.as_file_mut())?;
    copy.as_file().sync_all()?;
    copy.persist(&target).map_err(|error| error.error)?;
    Ok(true)
}
