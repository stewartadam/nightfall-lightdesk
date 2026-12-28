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
use std::path::{Path, PathBuf};

use nightfall_show_assets::prelude::*;
use nightfall_showfile::ShowfileSnapshot;
use nightfall_showfile_storage::Asset;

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
///
/// The library does not know yet which copies the saves since its last scan made. So the unused
/// profiles include the names that copies of installed profiles would have.
#[cfg(feature = "fixture-library")]
pub(super) fn fixture_profiles(
    snapshot: &ShowfileSnapshot,
    library: &nightfall_fixture_library::manager::FixtureLibraryManager,
) -> (LibraryFiles, UnusedProfiles) {
    use nightfall_fixture_library::DefinitionFile;

    let mut looked_up = HashSet::new();
    let mut files = LibraryFiles::new();
    let mut unused: UnusedProfiles = library
        .list_fixtures()
        .into_iter()
        .filter_map(profile_name)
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
        let Some(name) = profile_name(profile) else {
            continue;
        };
        unused.remove(&name);
        if let DefinitionFile::Library(path) = &profile.file {
            files.insert(name, path.clone());
        }
    }
    (files, unused)
}

/// Returns the name under which a show holds a fixture profile: the name it has there, or the
/// name a copy of an installed profile gets. Built-in profiles have none.
#[cfg(feature = "fixture-library")]
fn profile_name(profile: &nightfall_fixture_library::FixtureProfile) -> Option<String> {
    use nightfall_fixture_library::DefinitionFile;

    let DefinitionFile::Library(path) = &profile.file else {
        return profile.file.reference();
    };
    // A library file installed by hand can have characters that no show file name can.
    let stem = path.file_stem()?.to_str()?.replace([':', '\\'], "_");
    let revision: String = profile
        .revision
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect();
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| format!(".{extension}"))
        .unwrap_or_default();
    Some(format!(
        "{}/{stem}-{revision}{extension}",
        nightfall_fixture_library::definition_file::SHOW_FIXTURES_DIR
    ))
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

/// Adds each of `files` that the show doesn't hold yet to the files of the draft, marked as a copy.
///
/// A file the show has is left alone: the show's copy only changes when the user updates it. A
/// file that can't be copied is logged and skipped, so a module missing from the library doesn't
/// stop the save.
pub(super) fn copy_missing(files: &LibraryFiles, assets: &ShowAssets) {
    let missing: Vec<_> = files
        .iter()
        .filter(|(name, source)| !assets.contains(name) && source.is_file())
        .collect();
    if missing.is_empty() {
        return;
    }
    let copied = assets.change(|writer| {
        for (name, source) in missing {
            if writer.contains(name) {
                continue;
            }
            match writer.add_library_copy(name, source) {
                Ok(()) => tracing::debug!("Copied {} into the show as {name}", source.display()),
                Err(error) => tracing::warn!(
                    "Cannot copy {} into the show: {error}. The save refers to the library file.",
                    source.display()
                ),
            }
        }
        Ok(())
    });
    if let Err(error) = copied {
        tracing::warn!(
            "Cannot copy library files into the show: {error}. The save refers to the library \
             files."
        );
    }
}

/// Tells which library copies a show no longer uses.
pub(super) struct CopyUse<'a> {
    modules: HashSet<String>,
    unused_profiles: &'a UnusedProfiles,
}

impl<'a> CopyUse<'a> {
    /// Collects what `snapshot` uses.
    pub(super) fn new(snapshot: &ShowfileSnapshot, unused_profiles: &'a UnusedProfiles) -> Self {
        Self {
            modules: fx_modules(snapshot, Path::new("")).into_keys().collect(),
            unused_profiles,
        }
    }

    /// Returns whether the show's file called `name` is a library copy that the show no longer
    /// uses.
    pub(super) fn is_unused_copy(&self, name: &str, asset: &Asset) -> bool {
        let module = name
            .strip_prefix(FX_MODULES_DIR)
            .is_some_and(|rest| rest.starts_with('/'));
        asset.library_copy
            && if module {
                !self.modules.contains(name)
            } else {
                self.unused_profiles.contains(name)
            }
    }
}
