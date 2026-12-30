// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The assets of a show folder.
//!
//! An asset is a file the show uses: timeline audio, a board image, a 3D object, a fixture file or
//! an FX module. This module finds the assets a snapshot references, removes the ones it no
//! longer references, copies assets from another show during an import, and copies them out for
//! an export.
//!
//! Assets in a show's `assets` folder never change. The draft's manifest has an `assets` entry
//! that lists the assets the draft shares with the show's saves, so opening a show copies only
//! the packages that need real files. A file uploaded to the draft takes precedence over the
//! entry of the same name.

#[cfg(feature = "object-library")]
use std::collections::HashMap;
use std::{
    collections::HashSet,
    fs, io,
    path::{Component, Path, PathBuf},
};

use nightfall::{
    draft_assets::{self, Binding, Bindings},
    prelude::*,
};
#[cfg(feature = "object-library")]
use nightfall_object_library::showfile;
use nightfall_scene_objects::prelude::*;
use nightfall_showfile::{ShowfileImportOptions, ShowfileImportPolicy};
use nightfall_showfile_storage::{Asset, Assets, ShowStorage, missing_assets};
use nightfall_timeline::prelude::*;
use uuid::Uuid;

use super::{ShowfileSnapshot, import::validate_showfile_import_options, paths::*};

/// Copy imported showfile-scoped assets that will be referenced by the merged snapshot.
pub(super) fn prepare_imported_showfile_assets(
    incoming: &mut ShowfileSnapshot,
    current: &ShowfileSnapshot,
    options: &ShowfileImportOptions,
    import_path: &Path,
    current_show_data_dir: &Path,
) -> Result<(), String> {
    validate_showfile_import_options(options)?;

    let source_show_data_dir = showfile_snapshot_dir_from_path(import_path)?;
    let imported_media = [
        (SHOWFILE_TIMELINE_AUDIO_DIR, options.timelines),
        (BOARD_IMAGE_DIR, options.boards),
        ("scene-objects", options.scene_objects),
    ];
    if imported_media
        .iter()
        .all(|(_, policy)| *policy == ShowfileImportPolicy::Skip)
    {
        return Ok(());
    }
    // Media of a domain that is not imported is left where it is, so an import of cues does not
    // copy the show's audio or fail because a track is missing.
    let wanted = |name: &str| {
        imported_media.iter().any(|(directory, policy)| {
            *policy != ShowfileImportPolicy::Skip
                && name
                    .strip_prefix(directory)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    };
    let staging = tempfile::tempdir().map_err(|error| error.to_string())?;
    let source_show_data_dir = plain_asset_dir(source_show_data_dir, staging.path(), wanted)?;
    let source_show_data_dir = source_show_data_dir.as_path();

    copy_imported_timeline_audio_assets(
        &current.timelines,
        &mut incoming.timelines,
        options.timelines,
        source_show_data_dir,
        current_show_data_dir,
    )?;
    copy_imported_scene_object_assets(
        &current.scene_objects,
        &mut incoming.scene_objects,
        options.scene_objects,
        source_show_data_dir,
        current_show_data_dir,
    )?;
    super::board_images::copy_imported_board_images(
        &current.boards,
        &incoming.boards,
        options.boards,
        source_show_data_dir,
        current_show_data_dir,
    )?;

    Ok(())
}

/// Copy imported timeline audio files for timeline rows selected by the import policy.
fn copy_imported_timeline_audio_assets(
    current: &[Timeline],
    incoming: &mut [Timeline],
    policy: ShowfileImportPolicy,
    source_show_data_dir: &Path,
    current_show_data_dir: &Path,
) -> Result<(), String> {
    let imported_uids = imported_identified_uids(current, incoming, policy);
    for timeline in incoming {
        if !imported_uids.contains(&timeline.identifiers().uid) {
            continue;
        }

        let audio_path = timeline.audio_path.trim();
        if !audio_path.starts_with(&format!("{SHOWFILE_TIMELINE_AUDIO_DIR}/")) {
            continue;
        }

        let relative_path = Path::new(audio_path);
        if !is_safe_relative_showfile_path(relative_path) {
            return Err(format!(
                "invalid imported timeline audio path: {audio_path}"
            ));
        }

        copy_imported_showfile_asset_file(
            &source_show_data_dir.join(relative_path),
            &current_show_data_dir.join(relative_path),
            "timeline audio",
        )?;
    }

    Ok(())
}

/// Copy imported showfile-scoped scene object bundles for selected scene objects.
pub(super) fn copy_imported_scene_object_assets(
    current: &[SceneObject],
    incoming: &mut [SceneObject],
    policy: ShowfileImportPolicy,
    source_show_data_dir: &Path,
    current_show_data_dir: &Path,
) -> Result<(), String> {
    #[cfg(feature = "object-library")]
    {
        let imported_uids = imported_identified_uids(current, incoming, policy);
        let mut migrated_model_paths: HashMap<String, String> = HashMap::new();

        for scene_object in incoming {
            if !imported_uids.contains(&scene_object.identifiers().uid) {
                continue;
            }

            let Some(model_path) = showfile::scene_object_model_path_mut(scene_object) else {
                continue;
            };

            if let Some(migrated_model_path) = migrated_model_paths.get(model_path) {
                *model_path = migrated_model_path.clone();
                continue;
            }

            let original_model_path = model_path.clone();
            if let Some(bundle) = showfile::imported_model_bundle(
                &original_model_path,
                source_show_data_dir,
                current_show_data_dir,
            ) {
                copy_imported_showfile_asset_file(
                    &bundle.source,
                    &bundle.destination,
                    "scene object bundle",
                )?;
                migrated_model_paths.insert(original_model_path, bundle.model_path.clone());
                *model_path = bundle.model_path;
            }
        }
    }

    #[cfg(not(feature = "object-library"))]
    {
        let _ = (
            current,
            incoming,
            policy,
            source_show_data_dir,
            current_show_data_dir,
        );
    }

    Ok(())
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

/// Copy one showfile-scoped asset unless the source and destination are the same file.
pub(super) fn copy_imported_showfile_asset_file(
    source_path: &Path,
    destination_path: &Path,
    label: &str,
) -> Result<(), String> {
    if paths_refer_to_same_file(source_path, destination_path) {
        return Ok(());
    }

    if !source_path.exists() {
        return Err(format!(
            "imported {label} {} does not exist",
            source_path.display()
        ));
    }

    if let Some(parent) = destination_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            format!(
                "failed to create imported {label} directory {}: {}",
                parent.display(),
                error
            )
        })?;
    }

    std::fs::copy(source_path, destination_path).map_err(|error| {
        format!(
            "failed to copy imported {label} {} to {}: {}",
            source_path.display(),
            destination_path.display(),
            error
        )
    })?;

    Ok(())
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

/// Return true when a showfile-stored relative path cannot escape show-data.
fn is_safe_relative_showfile_path(path: &Path) -> bool {
    !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
}

/// Convert library-scoped scene object paths into showfile-scoped asset snapshots.
pub(super) fn normalize_scene_object_model_paths_for_showfile(
    scene_objects: &mut [SceneObject],
    show_data_dir: &Path,
) {
    #[cfg(feature = "object-library")]
    nightfall_object_library::showfile::snapshot_library_models(scene_objects, show_data_dir);

    #[cfg(not(feature = "object-library"))]
    {
        let _ = (scene_objects, show_data_dir);
    }
}

/// Remove showfile-scoped scene object bundles that no saved scene object references.
pub(super) fn remove_orphaned_showfile_object_snapshots(
    scene_objects: &[SceneObject],
    show_data_dir: &Path,
) -> Result<(), String> {
    #[cfg(feature = "object-library")]
    return nightfall_object_library::showfile::remove_orphaned_model_snapshots(
        scene_objects,
        show_data_dir,
    )
    .map_err(|error| error.to_string());

    #[cfg(not(feature = "object-library"))]
    {
        let _ = (scene_objects, show_data_dir);
        Ok(())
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

/// Remove unreferenced timeline audio files and report whether the directory is empty.
fn remove_orphaned_timeline_audio_entries(
    show_data_dir: &Path,
    directory: &Path,
    referenced_audio_paths: &HashSet<PathBuf>,
) -> Result<bool, String> {
    let read_dir = match std::fs::read_dir(directory) {
        Ok(read_dir) => read_dir,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => {
            return Err(format!(
                "failed to read timeline audio directory {}: {}",
                directory.display(),
                error
            ));
        }
    };

    let mut is_empty = true;
    for entry in read_dir {
        let entry = entry.map_err(|error| {
            format!(
                "failed to read entry in timeline audio directory {}: {}",
                directory.display(),
                error
            )
        })?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|error| {
            format!(
                "failed to read file type for timeline audio asset {}: {}",
                path.display(),
                error
            )
        })?;

        if file_type.is_dir() {
            if remove_orphaned_timeline_audio_entries(show_data_dir, &path, referenced_audio_paths)?
            {
                std::fs::remove_dir(&path).map_err(|error| {
                    format!(
                        "failed to remove empty timeline audio directory {}: {}",
                        path.display(),
                        error
                    )
                })?;
            } else {
                is_empty = false;
            }
            continue;
        }

        if !file_type.is_file() || !is_showfile_timeline_audio_file(&path) {
            is_empty = false;
            continue;
        }

        let relative_path = path.strip_prefix(show_data_dir).map_err(|error| {
            format!(
                "failed to resolve timeline audio asset {} relative to {}: {}",
                path.display(),
                show_data_dir.display(),
                error
            )
        })?;
        if referenced_audio_paths.contains(relative_path) {
            is_empty = false;
            continue;
        }

        std::fs::remove_file(&path).map_err(|error| {
            format!(
                "failed to remove orphaned timeline audio asset {}: {}",
                path.display(),
                error
            )
        })?;
    }

    Ok(is_empty)
}

/// Remove showfile-scoped timeline audio files that no saved timeline references.
pub(super) fn remove_orphaned_timeline_audio_assets(
    timelines: &[Timeline],
    show_data_dir: &Path,
) -> Result<(), String> {
    let audio_root = show_data_dir.join(SHOWFILE_TIMELINE_AUDIO_DIR);
    if !audio_root.exists() {
        return Ok(());
    }

    let timeline_audio_prefix = format!("{SHOWFILE_TIMELINE_AUDIO_DIR}/");
    let mut referenced_audio_paths: HashSet<PathBuf> = HashSet::new();
    for timeline in timelines {
        let audio_path = timeline.audio_path.trim();
        if !audio_path.starts_with(&timeline_audio_prefix) {
            continue;
        }

        let relative_path = Path::new(audio_path);
        if !is_safe_relative_showfile_path(relative_path) {
            return Err(format!("invalid saved timeline audio path: {audio_path}"));
        }
        referenced_audio_paths.insert(relative_path.to_path_buf());
    }

    remove_orphaned_timeline_audio_entries(show_data_dir, &audio_root, &referenced_audio_paths)?;
    Ok(())
}

/// Turn a draft's reference to a stored asset into the form a save's manifest uses.
pub(super) fn asset(binding: &Binding) -> Asset {
    Asset {
        file: binding.file.clone(),
        sha256: binding.sha256.clone(),
    }
}

/// Turn a save's stored asset into the form a draft refers to it by.
pub(super) fn binding(asset: &Asset) -> Binding {
    Binding {
        file: asset.file.clone(),
        sha256: asset.sha256.clone(),
    }
}

/// Collect the show-relative names of the files in a draft that belong in a revision.
///
/// Snapshots, sidecars and unfinished temporary files are left out. Symbolic links are skipped
/// with a warning, as they are in exports.
pub(super) fn files(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), String> {
    let read_error = |error: io::Error| format!("Cannot read {}: {error}", dir.display());
    for entry in fs::read_dir(dir).map_err(read_error)? {
        let entry = entry.map_err(read_error)?;
        let path = entry.path();
        let kind = entry.file_type().map_err(read_error)?;
        if kind.is_dir() {
            files(root, &path, out)?;
            continue;
        }
        if !kind.is_file() {
            tracing::warn!("Left {} out of the saved show", path.display());
            continue;
        }
        let name = path
            .strip_prefix(root)
            .ok()
            .and_then(Path::to_str)
            .ok_or_else(|| format!("Invalid show file name {}", path.display()))?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let private = matches!(
            name.as_str(),
            SHOWFILE_MANIFEST_FILENAME
                | EARLIER_SHOWFILE_MANIFEST_FILENAME
                | SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME
                | SHOWFILE_SNAPSHOT_FILENAME
                | LEGACY_SHOWFILE_DRAFT_METADATA_FILENAME
        );
        if private || entry.file_name().to_string_lossy().starts_with(".tmp") {
            continue;
        }
        out.push(name);
    }
    Ok(())
}

/// Return the show-relative names of the 3D object bundles that scene objects use.
pub(super) fn model_bundles(snapshot: &ShowfileSnapshot) -> Vec<String> {
    #[cfg(feature = "object-library")]
    {
        use nightfall_object_library::showfile::{imported_model_bundle, scene_object_model_path};
        let root = Path::new("");
        snapshot
            .scene_objects
            .iter()
            .filter_map(scene_object_model_path)
            .filter_map(|token| imported_model_bundle(token, root, root))
            .filter_map(|bundle| {
                let name = bundle.source.to_str()?;
                Some(name.replace(std::path::MAIN_SEPARATOR, "/"))
            })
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
/// Only audio, board images and 3D objects the engine stored can be unused. Anything else in the
/// folder belongs to the user.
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

/// Bind the draft to the assets of the revision just saved and drop its own copies.
///
/// Returns the show-relative names of the copies that were removed, which loaders that remember
/// file paths have to look up again.
pub(super) fn bind_saved(root: &Path, draft: &Path) -> io::Result<Vec<String>> {
    let storage = ShowStorage::open(root)?;
    let (_, manifest) = storage
        .newest()
        .ok_or_else(|| io::Error::other("Missing saved revision"))?;
    let mut bindings = draft_assets::bindings(draft)?;
    let saved: Bindings = manifest
        .assets
        .iter()
        .filter(|(name, _)| draft_assets::is_asset_name(name))
        .map(|(name, stored)| (name.clone(), binding(stored)))
        .collect();
    bindings.extend(saved.clone());
    draft_assets::write_bindings(draft, &bindings)?;
    let mut removed = vec![];
    for name in saved.into_keys() {
        match fs::remove_file(draft.join(&name)) {
            Ok(()) => removed.push(name),
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            Err(_) => {}
        }
    }
    Ok(removed)
}

/// Forget assets that a resumed draft no longer uses. Undo starts empty, so nothing can bring it
/// back.
pub(super) fn remove_unused_assets(
    snapshot: &ShowfileSnapshot,
    draft: &Path,
) -> Result<(), String> {
    let models = model_bundles(snapshot);
    let mut names = vec![];
    files(draft, draft, &mut names)?;
    for name in names
        .iter()
        .filter(|name| !referenced(snapshot, &models, name))
    {
        fs::remove_file(draft.join(name))
            .map_err(|error| format!("Cannot remove {name}: {error}"))?;
    }
    let mut bindings = draft_assets::bindings(draft).map_err(|error| error.to_string())?;
    let before = bindings.len();
    bindings.retain(|name, _| referenced(snapshot, &models, name));
    if bindings.len() != before {
        draft_assets::write_bindings(draft, &bindings).map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Turn a copy of a draft into a folder that needs nothing from the saved show.
///
/// `source` is the draft that was copied to `dest`. Assets that the saved show no longer has
/// are reported and left out of the copy.
pub(super) fn materialize(source: &Path, dest: &Path) -> Result<(), String> {
    let expand = || -> io::Result<()> {
        // A manifest that cannot be read names no stored files, and the copy must still happen.
        let bindings = draft_assets::bindings(source).unwrap_or_else(|error| {
            tracing::warn!(
                "Cannot read the manifest of {}: {error}. Copied the show without its stored files",
                source.display()
            );
            Default::default()
        });
        for name in bindings.keys() {
            let target = dest.join(name);
            if target.try_exists()? {
                continue;
            }
            match draft_assets::resolve(source, name) {
                Ok((_, object)) => {
                    fs::create_dir_all(target.parent().unwrap_or(dest))?;
                    fs::copy(object, target)?;
                }
                Err(error) => tracing::warn!("Copied the show without {name}: {error}"),
            }
        }
        // The copy holds its files itself, so its manifest lists none.
        draft_assets::write_bindings(dest, &Default::default())
    };
    expand().map_err(|error| format!("Cannot copy show assets: {error}"))
}

/// Expand the show at `source` into `staging` when its assets are not stored under their own names.
/// Returns the folder to read the show's files from.
///
/// Only the assets of a saved show that `wanted` accepts by name are copied and checked, so a
/// caller that needs part of a show neither waits for the rest nor fails on its damage.
pub(super) fn plain_asset_dir(
    source: &Path,
    staging: &Path,
    wanted: impl Fn(&str) -> bool,
) -> Result<PathBuf, String> {
    let expanded = staging.join("show");
    if let Some((storage, id)) = super::revisions::selected(source)? {
        let manifest = storage.manifest(&id).map_err(|error| error.to_string())?;
        storage
            .extract_matching(manifest, &expanded, wanted)
            .map_err(|error| error.to_string())?;
        return Ok(expanded);
    }
    if draft_assets::bindings(source)
        .map_err(|error| error.to_string())?
        .is_empty()
    {
        return Ok(source.to_owned());
    }
    super::folders::copy_directory_recursive(source, &expanded)?;
    materialize(source, &expanded)?;
    Ok(expanded)
}
