// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The assets of a show folder.
//!
//! An asset is a file the show uses: timeline audio, a board image, a 3D object, a fixture file or
//! an FX module. [`ShowAssets`] adds, reads and removes them by the names the show uses. This module
//! finds the assets a snapshot references, forgets the ones it no longer references, and copies
//! assets from another show during an import.

use std::{collections::HashSet, io, path::Path};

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

/// Copy imported showfile-scoped assets that will be referenced by the merged snapshot.
pub(super) fn prepare_imported_showfile_assets(
    incoming: &ShowfileSnapshot,
    current: &ShowfileSnapshot,
    options: &ShowfileImportOptions,
    import_path: &Path,
    current_assets: &ShowAssets,
) -> Result<(), String> {
    validate_showfile_import_options(options)?;

    let source_show_data_dir = showfile_snapshot_dir_from_path(import_path)?;
    let imported_assets = [
        (SHOWFILE_TIMELINE_AUDIO_DIR, options.timelines),
        (BOARD_IMAGE_DIR, options.boards),
        ("scene-objects", options.scene_objects),
    ];
    if imported_assets
        .iter()
        .all(|(_, policy)| *policy == ShowfileImportPolicy::Skip)
    {
        return Ok(());
    }
    // Media of a domain that is not imported is left where it is, so an import of cues does not
    // copy the show's audio or fail because a track is missing.
    let wanted = |name: &str| {
        imported_assets.iter().any(|(directory, policy)| {
            *policy != ShowfileImportPolicy::Skip
                && name
                    .strip_prefix(directory)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    };
    let staging = tempfile::tempdir().map_err(|error| error.to_string())?;
    let source = source_assets(source_show_data_dir, staging.path(), wanted)?;

    copy_imported_timeline_audio_assets(
        &current.timelines,
        &incoming.timelines,
        options.timelines,
        &source,
        current_assets,
    )?;
    copy_imported_scene_object_assets(
        &current.scene_objects,
        &incoming.scene_objects,
        options.scene_objects,
        &source,
        current_assets,
    )?;
    super::board_images::copy_imported_board_images(
        &current.boards,
        &incoming.boards,
        options.boards,
        &source,
        current_assets,
    )
}

/// Copy imported timeline audio files for timeline rows selected by the import policy.
fn copy_imported_timeline_audio_assets(
    current: &[Timeline],
    incoming: &[Timeline],
    policy: ShowfileImportPolicy,
    source: &ShowAssets,
    current_assets: &ShowAssets,
) -> Result<(), String> {
    let imported_uids = imported_identified_uids(current, incoming, policy);
    let names = incoming
        .iter()
        .filter(|timeline| imported_uids.contains(&timeline.identifiers().uid))
        .map(|timeline| timeline.audio_path.trim())
        .filter(|name| name.starts_with(&format!("{SHOWFILE_TIMELINE_AUDIO_DIR}/")))
        .collect();
    copy_imported_assets(names, source, current_assets, "timeline audio")
}

/// Copy imported showfile-scoped scene object bundles for selected scene objects.
pub(super) fn copy_imported_scene_object_assets(
    current: &[SceneObject],
    incoming: &[SceneObject],
    policy: ShowfileImportPolicy,
    source: &ShowAssets,
    current_assets: &ShowAssets,
) -> Result<(), String> {
    #[cfg(feature = "object-library")]
    {
        let imported_uids = imported_identified_uids(current, incoming, policy);
        let names: HashSet<String> = incoming
            .iter()
            .filter(|object| imported_uids.contains(&object.identifiers().uid))
            .filter_map(showfile::scene_object_model_path)
            .filter_map(showfile::showfile_model_name)
            .collect();
        copy_imported_assets(
            names.iter().map(String::as_str).collect(),
            source,
            current_assets,
            "scene object bundle",
        )
    }

    #[cfg(not(feature = "object-library"))]
    {
        let _ = (current, incoming, policy, source, current_assets);
        Ok(())
    }
}

/// Select incoming identified rows that can contribute data under the import policy.
pub(super) fn imported_identified_uids<T>(
    current: &[T],
    incoming: &[T],
    policy: ShowfileImportPolicy,
) -> HashSet<Uuid>
where
    T: HasIdentifiers,
{
    match policy {
        ShowfileImportPolicy::Skip => HashSet::new(),
        ShowfileImportPolicy::Overwrite | ShowfileImportPolicy::Replace => {
            incoming.iter().map(|item| item.identifiers().uid).collect()
        }
        ShowfileImportPolicy::Merge => {
            let current_uids: HashSet<Uuid> =
                current.iter().map(|item| item.identifiers().uid).collect();
            incoming
                .iter()
                .filter_map(|item| {
                    let uid = item.identifiers().uid;
                    (!current_uids.contains(&uid)).then_some(uid)
                })
                .collect()
        }
    }
}

/// Copy files of an imported show into the current show under the same names. `label` says what
/// they are.
pub(super) fn copy_imported_assets(
    names: HashSet<&str>,
    source: &ShowAssets,
    current_assets: &ShowAssets,
    label: &str,
) -> Result<(), String> {
    if names.is_empty() || source == current_assets {
        return Ok(());
    }
    let failed = |name: &str, error| format!("failed to copy imported {label} {name}: {error}");
    let files = names
        .into_iter()
        .map(|name| {
            Ok((
                name,
                source.path(name).map_err(|error| failed(name, error))?,
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    current_assets
        .change(|writer| {
            files
                .iter()
                .try_for_each(|(name, path)| writer.add_file(name, path))
        })
        .map_err(|error| format!("failed to copy imported {label}: {error}"))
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

/// Return true when a path names a supported timeline audio asset file.
pub(super) fn is_showfile_timeline_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "mp3" | "wav" | "m4a" | "mp4"
            )
        })
}

/// Return the show-relative names of the 3D object bundles that scene objects use.
pub(super) fn model_bundles(snapshot: &ShowfileSnapshot) -> Vec<String> {
    #[cfg(feature = "object-library")]
    {
        use nightfall_object_library::showfile::{scene_object_model_path, showfile_model_name};
        snapshot
            .scene_objects
            .iter()
            .filter_map(scene_object_model_path)
            .filter_map(showfile_model_name)
            .collect()
    }
    #[cfg(not(feature = "object-library"))]
    {
        let _ = snapshot;
        Vec::new()
    }
}

/// Return whether a saved show needs a file.
///
/// Only audio, board images and 3D objects the engine stored can be unused here. [`CopyUse`]
/// decides about copies of library files. Anything else in the folder belongs to the user.
pub(super) fn referenced(snapshot: &ShowfileSnapshot, models: &[String], name: &str) -> bool {
    let within = |directory: &str| {
        name.strip_prefix(directory)
            .and_then(|rest| rest.strip_prefix('/'))
    };
    if within(SHOWFILE_TIMELINE_AUDIO_DIR).is_some()
        && is_showfile_timeline_audio_file(Path::new(name))
    {
        return snapshot
            .timelines
            .iter()
            .any(|timeline| timeline.audio_path.trim() == name);
    }
    if let Some(image) = within(BOARD_IMAGE_DIR)
        && is_board_image_id(image)
    {
        return snapshot
            .boards
            .iter()
            .flat_map(|board| &board.elements)
            .any(|element| element.image.as_deref() == Some(image));
    }
    #[cfg(feature = "object-library")]
    if within("scene-objects").is_some() && name.ends_with(".robj") {
        return models.iter().any(|model| model == name);
    }
    let _ = models;
    true
}

/// List the timeline audio and board images that a show refers to but `assets` lacks.
///
/// A show can lose assets before it reaches the show's storage, for example when it comes from
/// an export without assets. Callers report these instead of refusing to save.
pub(super) fn missing_assets(snapshot: &ShowfileSnapshot, assets: &Assets) -> Vec<String> {
    let audio = snapshot
        .timelines
        .iter()
        .map(|timeline| timeline.audio_path.trim())
        .filter(|path| path.starts_with("timeline-audio/"))
        .map(str::to_owned);
    let images = snapshot
        .boards
        .iter()
        .flat_map(|board| &board.elements)
        .filter_map(|element| element.image.as_ref())
        .map(|image| format!("board-images/{image}"));
    audio
        .chain(images)
        .filter(|name| !assets.contains_key(name))
        .collect()
}

/// Return the show-relative names of the audio and 3D object bundles that `snapshot` uses and
/// `assets` does not hold. A save leaves out an asset whose file is gone.
pub(super) fn assets_without_a_stored_file(
    snapshot: &ShowfileSnapshot,
    assets: &Assets,
) -> Vec<String> {
    let mut missing = missing_assets(snapshot, assets);
    let models = model_bundles(snapshot);
    missing.extend(models.into_iter().filter(|name| !assets.contains_key(name)));
    missing
}

/// Return which of the files `stored` in a draft the show in `snapshot` does not use.
///
/// Only the fixture library knows which profiles are in use, so profiles count as used here.
pub(super) fn unused_assets<'a>(
    snapshot: &ShowfileSnapshot,
    stored: &'a Assets,
) -> HashSet<&'a String> {
    let models = model_bundles(snapshot);
    let unused_profiles = UnusedProfiles::new();
    let copies = CopyUse::new(snapshot, &unused_profiles);
    stored
        .iter()
        .filter(|(name, asset)| {
            !referenced(snapshot, &models, name) || copies.is_unused_copy(name, asset)
        })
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
