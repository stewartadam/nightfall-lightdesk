// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Saves the working draft as a revision, opens a revision into the draft, and lists a show's
//! revisions.
//!
//! The `nightfall-showfile-storage` crate reads and writes a show's folder on disk: the saves in
//! `revisions` and the files they use in `assets`. This module is the engine's use of that crate
//! for whole saves. The assets of a draft are handled in `assets.rs`.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use nightfall_showfile::ShowfileRevisionSelection;
use nightfall_showfile_storage::{
    Assets, BasedOn, Manifest, NewRevision, REVISIONS, ShowStorage, ShowStorageWriter,
    draft::{
        LibraryCopies, is_asset_name, shared_assets, write_library_copies, write_shared_assets,
    },
};

use super::{
    ShowfileSnapshot,
    assets::{
        StoredAsset, assets_without_a_stored_file, files, model_bundles, referenced, store_file,
    },
    library_files::{CopyUse, UnusedProfiles},
    manifest::snapshot_hash_label,
    paths::*,
    snapshot::{EncodedSnapshot, parse_compressed_snapshot},
    validate_showfile_asset_versions,
};

/// Return whether a folder is laid out as a show that keeps its own saves.
pub(super) fn managed(path: &Path) -> bool {
    ShowStorage::is_show(path)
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

/// Parse and migrate a revision the same way as a standalone show. Its assets are not checked.
pub(super) fn decode(
    storage: &ShowStorage,
    id: &str,
) -> Result<(ShowfileSnapshot, Manifest), String> {
    let manifest = storage.manifest(id).map_err(|e| e.to_string())?.clone();
    let bytes = storage.snapshot(id).map_err(|e| e.to_string())?;
    Ok((parse_compressed_snapshot(&bytes, id)?, manifest))
}

/// Save an encoded snapshot together with the assets it uses, and return the revision's ID.
///
/// The save is parsed back from disk before it is published, and earlier saves beyond
/// `retention` expire only after that.
pub(super) fn publish_snapshot(
    storage: &mut ShowStorageWriter,
    encoded: &EncodedSnapshot<'_>,
    state_hash: &str,
    assets: Assets,
    based_on: Option<BasedOn>,
    retention: u32,
) -> Result<String, String> {
    let snapshot = encoded.snapshot();
    validate_showfile_asset_versions(snapshot)?;
    storage
        .publish(
            NewRevision {
                snapshot: encoded.bytes(),
                showfile_version: snapshot.metadata.showfile_version,
                nightfall_version: &snapshot.metadata.nightfall_version,
                state_hash,
                assets,
                saved_at_ms: None,
                based_on,
            },
            retention,
            |bytes| {
                parse_compressed_snapshot(bytes, "the new save")
                    .map(drop)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
            },
        )
        .map_err(|e| e.to_string())
}

/// What [`save`] did.
pub(super) struct Saved {
    /// ID of the new revision.
    pub(super) revision: String,
    /// Files of the draft that the show now stores.
    pub(super) stored_assets: Vec<StoredAsset>,
    /// Show-relative names of files the save left out, because a show cannot store their names.
    pub(super) left_out: Vec<String>,
}

/// Save the draft as the show's newest revision. `based_on` is the save the draft was made from,
/// read before the draft was rewritten for this save.
///
/// Assets that the show refers to but no longer has are reported and left out of the save, so a
/// missing file never keeps an operator from saving. Earlier saves beyond `retention` and assets
/// that no save uses any more are removed only after the new save has been read back from disk.
///
/// Library copies that the show no longer uses are left out of the save. The draft keeps them, so
/// that undo can bring back what used them.
pub(super) fn save(
    root: &Path,
    draft: &Path,
    encoded: &EncodedSnapshot<'_>,
    hash: u64,
    based_on: Option<String>,
    retention: u32,
    unused_profiles: &UnusedProfiles,
) -> Result<Saved, String> {
    let snapshot = encoded.snapshot();
    let mut storage = ShowStorageWriter::open(root)
        .map_err(|error| format!("Cannot open the show for saving: {error}"))?;

    let models = model_bundles(snapshot);
    let copies = CopyUse::new(draft, snapshot, unused_profiles);
    let shared = shared_assets(draft).map_err(|error| error.to_string())?;
    let mut assets: Assets = shared
        .iter()
        .filter(|(name, shared)| {
            referenced(snapshot, &models, name) && !copies.is_unused_copy(name, &shared.sha256)
        })
        .map(|(name, shared)| {
            let mut asset = shared.clone();
            asset.library_copy = copies.is_copy(name, &asset.sha256);
            (name.clone(), asset)
        })
        .collect();
    let mut names = vec![];
    let mut stored_assets = vec![];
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
        let Some(mut stored) = store_file(&mut storage, draft, &name)? else {
            continue;
        };
        if copies.is_unused_copy(&name, &stored.asset.sha256) {
            // The draft's own file hides a shared asset of the same name.
            assets.remove(&name);
            continue;
        }
        stored.asset.library_copy = copies.is_copy(&name, &stored.asset.sha256);
        assets.insert(name, stored.asset.clone());
        if is_asset_name(&stored.name) {
            stored_assets.push(stored);
        }
    }
    assets.retain(|_, asset| storage.asset_path(asset).is_ok());
    stored_assets.retain(|stored| assets.contains_key(&stored.name));
    let missing = assets_without_a_stored_file(snapshot, &assets);
    if !missing.is_empty() {
        tracing::warn!(
            "Saved the show without missing assets: {}",
            missing.join(", ")
        );
    }

    let based_on = based_on.map(|revision| BasedOn { revision });
    let id = publish_snapshot(
        &mut storage,
        encoded,
        &snapshot_hash_label(hash),
        assets,
        based_on,
        retention,
    )?;
    // Undo can bring back assets that only the draft still refers to.
    let pinned = shared.into_values().map(|asset| asset.file).collect();
    if let Err(error) = storage.collect(pinned) {
        tracing::warn!("Kept unused show assets: {error}");
    }
    Ok(Saved {
        revision: id,
        stored_assets,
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
    let mut shared = Assets::new();
    let mut copies = LibraryCopies::new();
    for (name, stored) in &manifest.assets {
        let object = match storage.asset_path(stored) {
            Ok(object) => object,
            Err(error) => {
                tracing::warn!("Opened the show without {name}: {error}");
                continue;
            }
        };
        if owns_draft && is_asset_name(name) {
            shared.insert(name.clone(), stored.clone());
        } else {
            let path = draft.join(name);
            fs::create_dir_all(path.parent().unwrap_or(draft))?;
            fs::copy(object, path)?;
        }
        if stored.library_copy {
            copies.insert(name.clone(), stored.sha256.clone());
        }
    }
    if !copies.is_empty() {
        write_library_copies(draft, &copies)?;
    }
    write_shared_assets(draft, &shared)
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

/// Resolve the folder of a selected earlier save without changing the show.
pub(super) fn resolve_showfile_revision_directory(
    selection: &ShowfileRevisionSelection,
) -> Result<PathBuf, String> {
    let showfile_name = showfile_name_stem(Some(&selection.showfile_name))?;
    let parsed_selection = ShowfileRevisionSelection::from_revision_name(&selection.revision_name)?;
    if parsed_selection.showfile_name != showfile_name {
        return Err(format!(
            "showfile revision {} does not belong to {showfile_name}",
            selection.revision_name
        ));
    }
    let show_data_dir = library_showfile_dir_path(Some(&showfile_name))?;
    let revision_stem = showfile_name_stem(Some(&selection.revision_name))?;
    let revision_name = format!("{revision_stem}.{SHOWFILE_FOLDER_EXTENSION}");
    super::revisions::revisions(&show_data_dir)?
        .into_iter()
        .find(|(name, _, _)| *name == revision_name)
        .map(|(_, path, _)| path)
        .ok_or_else(|| format!("showfile revision not found: {revision_name}"))
}

#[cfg(test)]
mod tests;
