// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The manifest of a save: its fields, the list of assets it names, and reading it from disk.

use std::{
    collections::BTreeMap,
    fs::{self},
    io::{self},
    path::Path,
};

use serde::{Deserialize, Serialize};

use crate::{assets::*, disk::*};

/// Container format written by this build, separate from the showfile schema version.
pub const VERSION: u32 = 2;

/// File inside a revision folder that describes the revision.
pub const MANIFEST: &str = "manifest.json";

/// One stored asset of a revision.
///
/// Fields that this build doesn't know are ignored, so a later build can add an optional one
/// without raising the container version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    /// Name of the file inside the show's assets folder.
    pub file: String,
    /// SHA-256 digest of the file's contents.
    pub sha256: String,
    /// Whether Nightfall copied the file from a shared library, so it can go once the show stops
    /// using it. Any other file in the show may be the only one there is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub library_copy: bool,
}

/// Portable show-relative filenames mapped to the stored assets they refer to.
pub type Assets = BTreeMap<String, Asset>;

/// One saved state of the show. Its ID combines the save time and a digest of its serialized bytes.
///
/// Fields that this build doesn't know are ignored. Manifests are never rewritten, so an older
/// build can't drop them from a save. A change that an older build would misread raises
/// [`Manifest::container_version`] instead.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    /// Version of this container format. A build can't read a save with another version.
    pub container_version: u32,
    /// Showfile schema version of the snapshot.
    pub showfile_version: u32,
    /// Nightfall version that saved the revision.
    pub nightfall_version: String,
    /// Save time in milliseconds since the Unix epoch.
    pub timestamp_ms: u64,
    /// Position in the show's save order, which stays unique within one second.
    pub sequence: u64,
    /// Label of the show state the snapshot holds, which a draft compares itself against.
    pub state_hash: String,
    /// Digest of the compressed snapshot.
    pub snapshot_sha256: String,
    /// Size of the compressed snapshot in bytes.
    pub snapshot_size: u64,
    /// Files that belong to this revision.
    pub assets: Assets,
    /// The save this one was made from. The first save of a show has none. Saves are listed in
    /// the order they were made, which is not always the order they were built on each other:
    /// a save made after opening an earlier save is based on that one, not on the newest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub based_on: Option<BasedOn>,
}

/// The save that a save or a draft was made from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BasedOn {
    /// ID of that save. It may have expired since.
    pub revision: String,
}

/// The state and file references a draft and a save can share.
pub struct RevisionContents<T> {
    pub snapshot: T,
    pub assets: Assets,
}

/// Metadata supplied when publishing a save. Storage assigns its sequence and identity.
pub struct SaveParams<'a> {
    /// Showfile schema version of the snapshot.
    pub showfile_version: u32,
    /// Nightfall version that is saving.
    pub nightfall_version: &'a str,
    /// Label of the show state the snapshot holds.
    pub state_hash: &'a str,
    /// The save this one is made from, if any.
    pub based_on: Option<BasedOn>,
    /// When the state was saved, in milliseconds since the Unix epoch, for a save that was made
    /// earlier and is only being stored now. `None` records the current time.
    pub saved_at_ms: Option<u64>,
}

/// What the manifest of a save from a newer container format says about the save.
///
/// Only the fields every container version has are read, and each may be missing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct NewerSave {
    /// Nightfall version that saved the revision.
    #[serde(default)]
    pub nightfall_version: Option<String>,
    /// Save time in milliseconds since the Unix epoch.
    #[serde(default)]
    pub timestamp_ms: Option<u64>,
}

/// The part of a manifest that tells which container version wrote it.
#[derive(Deserialize)]
pub(crate) struct ManifestVersion {
    container_version: u32,
    #[serde(flatten)]
    save: NewerSave,
}

/// Reject asset names that could lead outside the folder they are extracted into, and stored
/// names that could lead outside the assets folder.
pub(crate) fn check_names(assets: &Assets) -> io::Result<()> {
    if !assets.keys().all(|name| storable_name(name)) {
        return Err(invalid("unsafe asset name"));
    }
    if assets
        .values()
        .any(|asset| !valid_asset_file(&asset.file) || !valid_digest(&asset.sha256))
    {
        return Err(invalid("invalid stored asset"));
    }
    Ok(())
}

/// Return what an unreadable manifest says about its save when a newer container format wrote
/// it. The manifest must still match the checksum in the folder name, so a damaged file is not
/// mistaken for a newer one.
pub(crate) fn newer_save(folder: &Path, id: &str) -> Option<NewerSave> {
    let bytes = fs::read(folder.join(MANIFEST)).ok()?;
    if !id.ends_with(&digest(&bytes)[..DIGEST_PREFIX_LEN]) {
        return None;
    }
    let manifest: ManifestVersion = serde_json::from_slice(&bytes).ok()?;
    (manifest.container_version > VERSION).then_some(manifest.save)
}

/// Read and check the manifest of one revision folder.
pub(crate) fn read_manifest(folder: &Path, id: &str) -> io::Result<Manifest> {
    let path = folder.join(MANIFEST);
    regular(&path)?;
    let bytes = fs::read(path)?;
    if !id.ends_with(&digest(&bytes)[..DIGEST_PREFIX_LEN]) {
        return Err(invalid("manifest checksum mismatch"));
    }
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    if manifest.container_version != VERSION {
        return Err(invalid("unsupported revision format"));
    }
    check_names(&manifest.assets)?;
    Ok(manifest)
}

/// Entry of a draft's manifest that lists the assets it uses, by the names the show uses for them.
pub(crate) const ASSETS_KEY: &str = "assets";

/// A manifest as the JSON object it is stored as.
pub type ManifestFields = serde_json::Map<String, serde_json::Value>;

/// Held while a manifest is read, changed and written back. The show data and the file list
/// are written by different code, and neither may drop what the other wrote.
static MANIFEST_WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Read the manifest of a plain show folder at `root`, such as a draft or an export. A folder
/// without one has no fields.
pub fn read_folder_manifest(root: &Path) -> io::Result<ManifestFields> {
    let path = root.join(MANIFEST);
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ManifestFields::new()),
        Err(e) => return Err(e),
        Ok(m) if !m.is_file() => return Err(io::Error::other("Invalid manifest")),
        _ => {}
    }
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

/// Change the manifest of the plain show folder `root` and replace the file in one step, so a reader
/// never sees part of it. `edit` gets the current fields, or none when the manifest is missing
/// or unreadable. A manifest that ends up without fields is removed.
pub(crate) fn update_folder_manifest(
    root: &Path,
    edit: impl FnOnce(&mut ManifestFields),
) -> io::Result<()> {
    crate::folder::require_mutable_folder(root)?;
    let _guard = MANIFEST_WRITES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut fields = read_folder_manifest(root).unwrap_or_default();
    edit(&mut fields);
    let path = root.join(MANIFEST);
    if fields.is_empty() {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    let temporary = root.join(format!(".tmp-manifest-{}.json", std::process::id()));
    let written = fs::File::create(&temporary).and_then(|file| {
        serde_json::to_writer_pretty(&file, &fields)?;
        file.sync_all()
    });
    let result = written.and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Read just the asset list, including drafts that have uploads before their first autosave.
pub fn folder_assets(folder: &Path) -> io::Result<Assets> {
    let Some(list) = read_folder_manifest(folder)?.remove(ASSETS_KEY) else {
        return Ok(Assets::new());
    };
    let stored = serde_json::from_value(list)?;
    check_names(&stored)?;
    Ok(stored)
}

/// Replace the asset list under the manifest lock, preserving the latest snapshot metadata.
pub fn set_folder_assets(folder: &Path, assets: &Assets) -> io::Result<()> {
    check_names(assets)?;
    let list = serde_json::to_value(assets)?;
    update_folder_manifest(folder, |fields| {
        if assets.is_empty() {
            fields.remove(ASSETS_KEY);
        } else {
            fields.insert(ASSETS_KEY.to_owned(), list);
        }
    })
}
