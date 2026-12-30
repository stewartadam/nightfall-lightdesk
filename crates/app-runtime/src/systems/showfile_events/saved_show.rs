// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Moves a show between its working draft and its saves.
//!
//! The `nightfall-showfile-storage` crate reads and writes a show's folder on disk: the saves in
//! `revisions` and the files they use in `assets`. This module is the engine's use of that crate.
//! It saves the draft as a new revision, opens a revision into the draft, copies a draft out as a
//! folder that needs nothing from the show, and lists a show's saves.
//!
//! An asset is a file the show uses: timeline audio, a board image, a 3D object, a fixture file or
//! an FX module. Assets in the show's `assets` folder never change. The draft's manifest has an
//! `assets` entry that lists the assets the draft shares with the show's saves, so opening a show
//! copies only the packages that need real files. A file uploaded to the draft takes precedence
//! over the entry of the same name.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use nightfall::{
    draft_assets::{self, Binding, Bindings},
    prelude::{BOARD_IMAGE_DIR, is_board_image_id},
};
use nightfall_showfile_storage::{
    Asset, Assets, BasedOn, EncodedSnapshot, Manifest, REVISIONS, ShowStorage, ShowStorageWriter,
    missing_assets,
};

use super::{
    ShowfileSnapshot, assets::is_showfile_timeline_audio_file, manifest::snapshot_hash_label,
    paths::*,
};

/// Return whether a folder is laid out as a show that keeps its own saves.
pub(super) fn managed(path: &Path) -> bool {
    ShowStorage::is_show(path)
}

/// Turn a draft's reference to a stored asset into the form a save's manifest uses.
fn asset(binding: &Binding) -> Asset {
    Asset {
        file: binding.file.clone(),
        sha256: binding.sha256.clone(),
    }
}

/// Turn a save's stored asset into the form a draft refers to it by.
fn binding(asset: &Asset) -> Binding {
    Binding {
        file: asset.file.clone(),
        sha256: asset.sha256.clone(),
    }
}

/// Open a show's saves for reading and report the folders that were left out.
pub(super) fn open(root: &Path) -> Result<ShowStorage, String> {
    let storage = ShowStorage::open(root)
        .map_err(|error| format!("Cannot read the saves of {}: {error}", root.display()))?;
    if !storage.skipped().is_empty() {
        tracing::warn!(
            "Skipped saves of {} without a manifest: {}",
            root.display(),
            storage.skipped().join(", ")
        );
    }
    if !storage.damaged().is_empty() {
        tracing::warn!(
            "Skipped saves of {} with an unreadable manifest: {}",
            root.display(),
            storage.damaged().join(", ")
        );
    }
    Ok(storage)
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
fn model_bundles(snapshot: &ShowfileSnapshot) -> Vec<String> {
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
fn referenced(snapshot: &ShowfileSnapshot, models: &[String], name: &str) -> bool {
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

/// What [`save`] did.
pub(super) struct Saved {
    /// ID of the new revision.
    pub(super) revision: String,
    /// Show-relative names of files the save left out, because a show cannot store their names.
    pub(super) left_out: Vec<String>,
}

/// Save the draft as the show's newest revision. `based_on` is the save the draft was made from,
/// read before the draft was rewritten for this save.
///
/// Assets that the show refers to but no longer has are reported and left out of the save, so a
/// missing file never keeps an operator from saving. Earlier saves beyond `retention` and assets
/// that no save uses any more are removed only after the new save has been read back from disk.
pub(super) fn save(
    root: &Path,
    draft: &Path,
    encoded: &EncodedSnapshot<'_>,
    hash: u64,
    based_on: Option<String>,
    retention: u32,
) -> Result<Saved, String> {
    let snapshot = encoded.snapshot();
    let mut storage = ShowStorageWriter::open(root)
        .map_err(|error| format!("Cannot open the show for saving: {error}"))?;

    let models = model_bundles(snapshot);
    let bindings = draft_assets::bindings(draft).map_err(|error| error.to_string())?;
    let mut assets: Assets = bindings
        .iter()
        .filter(|(name, _)| referenced(snapshot, &models, name))
        .map(|(name, binding)| (name.clone(), asset(binding)))
        .collect();
    let mut names = vec![];
    let mut left_out = vec![];
    files(draft, draft, &mut names)?;
    for name in names
        .into_iter()
        .filter(|name| referenced(snapshot, &models, name))
    {
        // Windows cannot hold such a file, so a show with one would not open there. Files that
        // Nightfall adds never have these characters, which leaves a file placed by hand.
        if name.contains([':', '\\', '\0']) {
            tracing::warn!(
                "Saved the show without {name}: a file name in a show cannot have a colon or a backslash"
            );
            left_out.push(name);
            continue;
        }
        let stored = storage
            .intern_file(&name, &draft.join(&name))
            .map_err(|error| format!("Cannot store {name}: {error}"))?;
        assets.insert(name, stored);
    }
    assets.retain(|_, asset| storage.asset_path(asset).is_ok());
    let missing = assets_without_a_stored_file(snapshot, &assets);
    if !missing.is_empty() {
        tracing::warn!(
            "Saved the show without missing assets: {}",
            missing.join(", ")
        );
    }

    let based_on = based_on.map(|revision| BasedOn { revision });
    let id = storage.publish_snapshot(
        encoded,
        &snapshot_hash_label(hash),
        assets,
        based_on,
        retention,
    )?;
    // Undo can bring back assets that only the draft still refers to.
    let pinned = bindings.into_values().map(|binding| binding.file).collect();
    if let Err(error) = storage.collect(pinned) {
        tracing::warn!("Kept unused show assets: {error}");
    }
    Ok(Saved {
        revision: id,
        left_out,
    })
}

/// Resolve a path to the revision it selects: the newest one for a show folder, or a specific
/// one for a path inside its revisions folder. Returns `None` for standalone show folders.
pub(super) fn selected(path: &Path) -> Result<Option<(ShowStorage, String)>, String> {
    let (root, id) = if managed(path) {
        (path, None)
    } else if let Some(root) = path
        .parent()
        .filter(|parent| parent.ends_with(REVISIONS))
        .and_then(Path::parent)
        .filter(|root| managed(root))
    {
        (root, path.file_name().and_then(|name| name.to_str()))
    } else {
        return Ok(None);
    };
    let storage = open(root)?;
    let id = id
        .or_else(|| storage.newest().map(|(id, _)| id))
        .map(str::to_owned)
        .ok_or("This show has not been saved yet")?;
    if storage.manifest(&id).is_err() {
        return Err("This save is no longer available".into());
    }
    Ok(Some((storage, id)))
}

/// Prepare a draft folder from a revision.
///
/// Assets stay in the saved show when `owns_draft` says that the revision belongs to the draft's
/// own show. Everything else is copied, because packages are found by scanning folders and another
/// show's assets can disappear.
/// Missing files are reported and left out, so the rest of the show still opens.
pub(super) fn checkout(
    storage: &ShowStorage,
    manifest: &Manifest,
    owns_draft: bool,
    draft: &Path,
) -> io::Result<()> {
    fs::create_dir(draft)?;
    let mut bindings = Bindings::new();
    for (name, stored) in &manifest.assets {
        let object = match storage.asset_path(stored) {
            Ok(object) => object,
            Err(error) => {
                tracing::warn!("Opened the show without {name}: {error}");
                continue;
            }
        };
        if owns_draft && draft_assets::is_asset_name(name) {
            bindings.insert(name.clone(), binding(stored));
        } else {
            let path = draft.join(name);
            fs::create_dir_all(path.parent().unwrap_or(draft))?;
            fs::copy(object, path)?;
        }
    }
    draft_assets::write_bindings(draft, &bindings)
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
    if let Some((storage, id)) = selected(source)? {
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
    super::backup::copy_directory_recursive(source, &expanded)?;
    materialize(source, &expanded)?;
    Ok(expanded)
}

/// Return the part of a save's folder name that gives its save time, such as `20261224T100947Z`.
pub(super) fn save_time(id: &str) -> &str {
    id.split('-').next().unwrap_or_default()
}

/// Return the folder name of the show's latest save when its description cannot be read.
///
/// Such a save is not among the show's saves and has no number to order it by, so its folder
/// name decides: it starts with the save time. A save from the same second as the newest
/// readable one counts as later, because an unneeded message costs less than a save that is
/// skipped without one.
pub(super) fn unreadable_latest(storage: &ShowStorage) -> Option<&str> {
    let newest = storage.newest().map_or("", |(id, _)| save_time(id));
    storage
        .damaged()
        .iter()
        .rfind(|damaged| save_time(damaged) >= newest)
        .map(String::as_str)
}

/// Return the name clients use for an earlier save of the show called `show_name`: the show's
/// name, the local save time and the save's number.
pub(super) fn revision_name(show_name: &str, manifest: &Manifest) -> String {
    let time = i64::try_from(manifest.timestamp_ms)
        .ok()
        .and_then(|time| jiff::Timestamp::from_millisecond(time).ok())
        .unwrap_or_default()
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .strftime("%Y%m%d-%H%M%S");
    format!(
        "{show_name}-{time}-{}.{SHOWFILE_FOLDER_EXTENSION}",
        manifest.sequence
    )
}

/// List the earlier revisions of a show, newest first, as display name, path and save time.
///
/// Names carry the save time and the save's sequence number, which keeps two saves within one
/// second apart. Only manifests are read, so a damaged save still appears here and is reported
/// when it is opened. When the show's latest save cannot be read at all, the newest save that
/// can is an earlier save too.
pub(super) fn revisions(root: &Path) -> Result<Vec<(String, PathBuf, u64)>, String> {
    if !managed(root) {
        return Ok(vec![]);
    }
    let name = showfile_name_from_dir(root)?;
    let storage = open(root)?;
    let mut revisions = vec![];
    let latest_is_listed = usize::from(unreadable_latest(&storage).is_none());
    for id in storage.saved().rev().skip(latest_is_listed) {
        let manifest = storage.manifest(id).map_err(|error| error.to_string())?;
        revisions.push((
            revision_name(&name, manifest),
            root.join(REVISIONS).join(id),
            manifest.timestamp_ms,
        ));
    }
    Ok(revisions)
}
