// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

#[cfg(feature = "object-library")]
use std::collections::HashMap;
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};

use nightfall::prelude::*;
#[cfg(feature = "object-library")]
use nightfall_object_library::showfile;
use nightfall_scene_objects::prelude::*;
use nightfall_showfile::{ShowfileImportOptions, ShowfileImportPolicy};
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
    let staging;
    let source_show_data_dir =
        if let Some((history, id)) = super::history::selected(source_show_data_dir)? {
            staging = tempfile::tempdir().map_err(|e| e.to_string())?;
            let assets = staging.path().join("assets");
            let manifest = history.manifest(&id).map_err(|e| e.to_string())?;
            history
                .extract(&manifest, &assets)
                .map_err(|e| e.to_string())?;
            assets
        } else {
            source_show_data_dir.to_owned()
        };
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

/// Remove timeline audio orphans from runtime storage and the saved show copy.
#[cfg(test)]
pub(super) fn remove_orphaned_timeline_audio_assets_in_save_dirs(
    timelines: &[Timeline],
    runtime_show_data_dir: &Path,
    saved_show_data_dir: &Path,
) -> Result<(), String> {
    remove_orphaned_timeline_audio_assets(timelines, runtime_show_data_dir)?;
    if !paths_refer_to_same_file(runtime_show_data_dir, saved_show_data_dir) {
        remove_orphaned_timeline_audio_assets(timelines, saved_show_data_dir)?;
    }

    Ok(())
}
