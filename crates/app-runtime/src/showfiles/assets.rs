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
    time::SystemTime,
};

use nightfall::prelude::*;
#[cfg(feature = "object-library")]
use nightfall_object_library::showfile;
use nightfall_scene_objects::prelude::*;
use nightfall_showfile::{ShowfileImportOptions, ShowfileImportPolicy};
use nightfall_showfile_storage::{
    Asset, Assets, ShowStorageWriter,
    draft::{LIBRARY_COPIES_FILE, resolve, shared_assets, write_shared_assets},
    file_digest,
};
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
                | LIBRARY_COPIES_FILE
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

/// A file of the draft that a save stored, as it was when the save read it.
pub(super) struct StoredAsset {
    /// Show-relative name of the file.
    pub(super) name: String,
    /// Where the show keeps the stored contents.
    pub(super) asset: Asset,
    /// Size and modification time of the draft's copy just before it was read.
    copy: (u64, SystemTime),
}

/// Return the size and modification time of a file, which tell whether it was replaced.
fn file_version(path: &Path) -> io::Result<(u64, SystemTime)> {
    let metadata = fs::metadata(path)?;
    Ok((metadata.len(), metadata.modified()?))
}

/// Store one file of the draft with the show, and return where the show keeps it together with
/// the file's version from before it was read.
///
/// The show can change while a save runs, so a file that was deleted since the draft was listed
/// gives `None`, and the save goes on without it.
pub(super) fn store_file(
    storage: &mut ShowStorageWriter,
    draft: &Path,
    name: &str,
) -> Result<Option<StoredAsset>, String> {
    let path = draft.join(name);
    let stored = file_version(&path).and_then(|copy| {
        Ok(StoredAsset {
            name: name.to_owned(),
            asset: storage.intern_file(name, &path)?,
            copy,
        })
    });
    match stored {
        Ok(stored) => Ok(Some(stored)),
        Err(_) if path.try_exists().is_ok_and(|exists| !exists) => {
            tracing::info!(
                "Left {name} out of the save, because it was deleted while the save ran"
            );
            Ok(None)
        }
        Err(error) => Err(format!("Cannot store {name}: {error}")),
    }
}

/// Make the draft share the assets that a save stored and drop the draft's own copies.
///
/// The show can change while a save runs. A copy that was deleted since the save read it stays
/// deleted, and one that was replaced stays in the draft until the next save stores it.
///
/// Returns the show-relative names of the copies that were removed, which loaders that remember
/// file paths have to look up again.
pub(super) fn share_saved_assets(
    draft: &Path,
    stored: Vec<StoredAsset>,
) -> io::Result<Vec<String>> {
    let unchanged: Vec<_> = stored
        .into_iter()
        .filter(|stored| {
            file_version(&draft.join(&stored.name)).is_ok_and(|version| version == stored.copy)
        })
        .collect();
    if unchanged.is_empty() {
        return Ok(vec![]);
    }
    let mut shared = shared_assets(draft)?;
    shared.extend(
        unchanged
            .iter()
            .map(|stored| (stored.name.clone(), stored.asset.clone())),
    );
    write_shared_assets(draft, &shared)?;
    let mut removed = vec![];
    for StoredAsset { name, .. } in unchanged {
        match fs::remove_file(draft.join(&name)) {
            Ok(()) => removed.push(name),
            Err(error) => tracing::warn!("Kept the draft's copy of {name}: {error}"),
        }
    }
    Ok(removed)
}

/// Return the names of the `shared` assets of `draft` that the show in `snapshot` does not use.
///
/// Only the fixture library knows which profiles are in use, so profiles count as used here.
pub(super) fn unused_shared_assets<'a>(
    snapshot: &ShowfileSnapshot,
    draft: &Path,
    shared: &'a Assets,
) -> HashSet<&'a String> {
    let models = model_bundles(snapshot);
    let unused_profiles = UnusedProfiles::new();
    let copies = CopyUse::new(draft, snapshot, &unused_profiles);
    shared
        .iter()
        .filter(|(name, asset)| {
            !referenced(snapshot, &models, name) || copies.is_unused_copy(name, &asset.sha256)
        })
        .map(|(name, _)| name)
        .collect()
}

/// Which kinds of asset [`remove_unreferenced_assets`] removes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Unreferenced {
    /// Timeline audio, board images, 3D objects and library copies of FX modules. Used when a
    /// draft is opened again.
    All,
    /// Timeline audio and 3D objects. Used when a draft is written into a new folder, which
    /// leaves the rest for the next time the draft is opened.
    AudioAndObjects,
}

/// Remove from a show folder the assets that `snapshot` no longer references.
///
/// Both the files in the folder and the entries for assets shared with the show's saves are
/// removed. A folder of one timeline's audio is removed once it is empty. Only audio, board
/// images and 3D objects that the engine stored and library copies of FX modules are candidates,
/// so anything else in the folder stays.
///
/// This runs before the fixture library reads the show, so unused copies of fixture profiles
/// stay too. Saves still leave them out.
pub(super) fn remove_unreferenced_assets(
    snapshot: &ShowfileSnapshot,
    folder: &Path,
    kinds: Unreferenced,
) -> Result<(), String> {
    let models = model_bundles(snapshot);
    let unused_profiles = UnusedProfiles::new();
    let copies = CopyUse::new(folder, snapshot, &unused_profiles);
    let board_images = format!("{BOARD_IMAGE_DIR}/");
    let unreferenced = |name: &str| {
        (kinds == Unreferenced::All || !name.starts_with(&board_images))
            && !referenced(snapshot, &models, name)
    };
    let unused_copy = |name: &str, sha256: &str| {
        kinds == Unreferenced::All && copies.is_unused_copy(name, sha256)
    };
    let mut names = vec![];
    files(folder, folder, &mut names)?;
    for name in &names {
        let path = folder.join(name);
        let unused = unreferenced(name)
            || copies.records(name)
                && file_digest(&path).is_ok_and(|sha256| unused_copy(name, &sha256));
        if !unused {
            continue;
        }
        fs::remove_file(&path).map_err(|error| format!("Cannot remove {name}: {error}"))?;
        // Only a folder below a kind folder is removed, and only when nothing is left in it.
        if name.matches('/').count() > 1
            && let Some(parent) = path.parent()
        {
            let _ = fs::remove_dir(parent);
        }
    }
    let mut shared = shared_assets(folder).map_err(|error| error.to_string())?;
    let before = shared.len();
    shared.retain(|name, asset| !unreferenced(name) && !unused_copy(name, &asset.sha256));
    if shared.len() != before {
        write_shared_assets(folder, &shared).map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Drop the list of library copies from an exported show, which holds only the show's own files.
/// Whoever opens the export gets every file in it as the show's own.
pub(super) fn forget_library_copies(exported: &Path) -> Result<(), String> {
    match fs::remove_file(exported.join(LIBRARY_COPIES_FILE)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(format!("Cannot export the show's files: {error}"))
        }
        _ => Ok(()),
    }
}

/// Turn a copy of a draft into a folder that needs nothing from the saved show.
///
/// `source` is the draft that was copied to `dest`. Assets that the saved show no longer has
/// are reported and left out of the copy.
pub(super) fn materialize(source: &Path, dest: &Path) -> Result<(), String> {
    let expand = || -> io::Result<()> {
        // A manifest that cannot be read names no stored files, and the copy must still happen.
        let shared = shared_assets(source).unwrap_or_else(|error| {
            tracing::warn!(
                "Cannot read the manifest of {}: {error}. Copied the show without its stored files",
                source.display()
            );
            Default::default()
        });
        for name in shared.keys() {
            let target = dest.join(name);
            if target.try_exists()? {
                continue;
            }
            match resolve(source, name) {
                Ok((_, object)) => {
                    fs::create_dir_all(target.parent().unwrap_or(dest))?;
                    fs::copy(object, target)?;
                }
                Err(error) => tracing::warn!("Copied the show without {name}: {error}"),
            }
        }
        // The copy holds its files itself, so its manifest lists none.
        write_shared_assets(dest, &Default::default())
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
    if shared_assets(source)
        .map_err(|error| error.to_string())?
        .is_empty()
    {
        return Ok(source.to_owned());
    }
    super::folders::copy_directory_recursive(source, &expanded)?;
    materialize(source, &expanded)?;
    Ok(expanded)
}
