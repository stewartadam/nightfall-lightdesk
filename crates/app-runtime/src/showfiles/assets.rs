// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The assets of a show folder.
//!
//! An asset is a file the show uses: timeline audio, a board image, a 3D object, a fixture file or
//! an FX module. [`ShowAssets`] adds, reads and removes them by the names the show uses. Timelines,
//! boards and scene objects each say which assets they use. This module puts those answers together
//! for a whole show: it finds the assets that are missing, forgets the ones nothing uses any more,
//! and copies assets from another show during an import.

use std::{
    collections::{BTreeSet, HashSet},
    io,
    path::Path,
};

use nightfall::prelude::*;
#[cfg(feature = "object-library")]
use nightfall_object_library::showfile;
use nightfall_scene_objects::prelude::*;
use nightfall_show_assets::prelude::*;
use nightfall_showfile::{ShowfileImportOptions, ShowfileImportPolicy};
use nightfall_showfile_storage::Assets;
use nightfall_timeline::prelude::*;
use uuid::Uuid;

use super::{
    ShowfileSnapshot,
    import::validate_showfile_import_options,
    library_files::{CopyUse, UnusedProfiles},
    paths::*,
};

/// Return the show-relative names of the assets that a show's timelines, boards and scene objects
/// use.
pub(super) fn used_assets(snapshot: &ShowfileSnapshot) -> BTreeSet<String> {
    let audio = snapshot.timelines.iter().filter_map(Timeline::audio_asset);
    audio
        .map(str::to_owned)
        .chain(snapshot.boards.iter().flat_map(Board::image_assets))
        .chain(snapshot.scene_objects.iter().filter_map(scene_object_asset))
        .collect()
}

/// Return whether nothing in a show that uses the assets in `used` needs the asset called `name`.
///
/// Only assets of timelines, boards and scene objects can be unused here. [`CopyUse`] decides about
/// copies of library files. Anything else in the folder belongs to the user.
pub(super) fn is_unused(used: &BTreeSet<String>, name: &str) -> bool {
    let has_known_users =
        is_timeline_audio_asset(name) || is_board_image_asset(name) || is_scene_object_asset(name);
    has_known_users && !used.contains(name)
}

/// Return the name of the 3D object bundle in the show that a scene object uses. Without the object
/// library no scene object has one.
fn scene_object_asset(scene_object: &SceneObject) -> Option<String> {
    #[cfg(feature = "object-library")]
    return showfile::scene_object_asset(scene_object);

    #[cfg(not(feature = "object-library"))]
    {
        let _ = scene_object;
        None
    }
}

/// Return whether an asset is a 3D object bundle that only scene objects use. Without the object
/// library nothing can tell, so a bundle is treated as the user's own file.
fn is_scene_object_asset(name: &str) -> bool {
    #[cfg(feature = "object-library")]
    return showfile::is_scene_object_asset(name);

    #[cfg(not(feature = "object-library"))]
    {
        let _ = name;
        false
    }
}

/// Copy the assets that the imported timelines, boards and scene objects use into the current show.
///
/// Only those assets are read, so an import of cues neither copies the show's audio nor fails
/// because a track is missing. An import that needs a missing track or 3D object fails. A missing
/// board image is logged, and the button is imported without it.
pub(super) fn prepare_imported_showfile_assets(
    incoming: &ShowfileSnapshot,
    current: &ShowfileSnapshot,
    options: &ShowfileImportOptions,
    import_path: &Path,
    current_assets: &ShowAssets,
) -> Result<(), String> {
    validate_showfile_import_options(options)?;

    let source_show_data_dir = showfile_snapshot_dir_from_path(import_path)?;
    let audio = imported_rows(&current.timelines, &incoming.timelines, options.timelines)
        .filter_map(Timeline::audio_asset)
        .map(str::to_owned);
    let models = imported_rows(
        &current.scene_objects,
        &incoming.scene_objects,
        options.scene_objects,
    )
    .filter_map(scene_object_asset);
    let mut names: BTreeSet<String> = audio.chain(models).collect();
    // Images are named by content, so one that the current show has is the same image.
    let images: BTreeSet<String> = imported_rows(&current.boards, &incoming.boards, options.boards)
        .flat_map(Board::image_assets)
        .filter(|name| !current_assets.contains(name))
        .collect();
    if names.is_empty() && images.is_empty() {
        return Ok(());
    }

    let staging = tempfile::tempdir().map_err(|error| error.to_string())?;
    let source = source_assets(source_show_data_dir, staging.path(), |name| {
        names.contains(name) || images.contains(name)
    })?;
    for name in images {
        if source.contains(&name) {
            names.insert(name);
        } else {
            tracing::warn!("The imported show lacks {name}. Its buttons show no image.");
        }
    }
    copy_assets(&names, &source, current_assets)
}

/// Return the incoming rows that an import with this policy takes.
fn imported_rows<'a, T: HasIdentifiers>(
    current: &[T],
    incoming: &'a [T],
    policy: ShowfileImportPolicy,
) -> impl Iterator<Item = &'a T> {
    let kept: HashSet<Uuid> = match policy {
        ShowfileImportPolicy::Merge => current.iter().map(|row| row.identifiers().uid).collect(),
        _ => HashSet::new(),
    };
    incoming.iter().filter(move |row| {
        policy != ShowfileImportPolicy::Skip && !kept.contains(&row.identifiers().uid)
    })
}

/// Copy assets of one show into another under the same names.
fn copy_assets(
    names: &BTreeSet<String>,
    source: &ShowAssets,
    destination: &ShowAssets,
) -> Result<(), String> {
    if names.is_empty() || source == destination {
        return Ok(());
    }
    let files = names
        .iter()
        .map(|name| {
            let path = source
                .path(name)
                .map_err(|error| format!("failed to copy imported file {name}: {error}"))?;
            Ok((name, path))
        })
        .collect::<Result<Vec<_>, String>>()?;
    destination
        .change(|writer| {
            files
                .iter()
                .try_for_each(|(name, path)| writer.add_file(name, path))
        })
        .map_err(|error| format!("failed to copy imported files: {error}"))
}

/// Return true when two paths resolve to the same existing file.
pub(super) fn paths_refer_to_same_file(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }

    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// Convert library-scoped scene object paths into showfile-scoped asset snapshots.
pub(super) fn normalize_scene_object_model_paths_for_showfile(
    scene_objects: &mut [SceneObject],
    assets: &ShowAssets,
) {
    #[cfg(feature = "object-library")]
    showfile::snapshot_library_models(scene_objects, assets);

    #[cfg(not(feature = "object-library"))]
    {
        let _ = (scene_objects, assets);
    }
}

/// List the assets that a show's timelines, boards and scene objects use but `assets` lacks.
///
/// A show can lose assets before it reaches the show's storage, for example when it comes from
/// an export without assets, and a save leaves out an asset whose file is gone. Callers report
/// these instead of refusing to save.
pub(super) fn missing_assets(snapshot: &ShowfileSnapshot, assets: &Assets) -> Vec<String> {
    used_assets(snapshot)
        .into_iter()
        .filter(|name| !assets.contains_key(name))
        .collect()
}

/// Return which of the files `stored` in a draft the show in `snapshot` does not use.
///
/// Only the fixture library knows which profiles are in use, so profiles count as used here.
pub(super) fn unused_assets<'a>(
    snapshot: &ShowfileSnapshot,
    stored: &'a Assets,
) -> HashSet<&'a String> {
    let used = used_assets(snapshot);
    let unused_profiles = UnusedProfiles::new();
    let copies = CopyUse::new(snapshot, &unused_profiles);
    stored
        .iter()
        .filter(|(name, asset)| is_unused(&used, name) || copies.is_unused_copy(name, asset))
        .map(|(name, _)| name)
        .collect()
}

/// Forget files that a draft no longer uses. Only for a draft that nobody can undo changes of,
/// because undo could bring back what used them.
///
/// Unused fixture profiles stay in the draft, see [`unused_assets`]. They are still left out of
/// saves.
pub(super) fn remove_unreferenced_assets(
    snapshot: &ShowfileSnapshot,
    assets: &ShowAssets,
) -> io::Result<()> {
    assets.change(|writer| writer.store_loose_files())?;
    let stored = assets.stored()?;
    let unused = unused_assets(snapshot, &stored);
    if unused.is_empty() {
        return Ok(());
    }
    assets.change(|writer| {
        for name in unused {
            writer.remove(name);
        }
        Ok(())
    })
}

/// Return the files of the show at `source`, for reading.
///
/// The assets of a saved show that `wanted` accepts by name are copied into `staging` and checked.
/// A caller that needs part of a show neither waits for the rest nor fails on its damage.
pub(super) fn source_assets(
    source: &Path,
    staging: &Path,
    wanted: impl Fn(&str) -> bool,
) -> Result<ShowAssets, String> {
    let Some((storage, id)) = super::revisions::selected(source)? else {
        return Ok(ShowAssets::at(source));
    };
    let expanded = staging.join("show");
    let manifest = storage.manifest(&id).map_err(|error| error.to_string())?;
    storage
        .extract_matching(manifest, &expanded, wanted)
        .map_err(|error| error.to_string())?;
    Ok(ShowAssets::at(&expanded))
}
