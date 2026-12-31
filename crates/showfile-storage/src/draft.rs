// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The working draft of a show and the assets it shares with the show's saves.
//!
//! A draft is the `draft` folder inside its show folder. Files added to a draft are written into
//! the draft. Assets that a save already stores stay in the show's `assets` folder, and the
//! `assets` entry of the draft's manifest lists them by the names the show uses. Readers look for
//! a file in the draft first and then in that list.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use crate::{assets::*, manifest::*};

/// Name of a show's working draft folder.
pub const DRAFT_DIR: &str = "draft";

/// A staged checkout sits beside the draft so it can read the same immutable assets.
pub const STAGED_DRAFT_PREFIX: &str = ".draft.tmp-";

/// Private list of the files a draft holds as copies from the shared libraries. It is apart from
/// the manifest, because a copy has no stored file until a save succeeds, and because a draft that
/// is saved under a new name starts with a new manifest.
pub const LIBRARY_COPIES_FILE: &str = ".nightfall-library-copies.json";

/// Show-relative names of the files Nightfall copied from a shared library, with the SHA-256
/// digest of the copy. A file with other contents under the same name is the user's own.
pub type LibraryCopies = BTreeMap<String, String>;

/// Folders of a show whose files can stay in the show's assets folder while a draft uses them.
const ASSET_DIRS: [&str; 5] = [
    "timeline-audio",
    "board-images",
    "scene-objects",
    "fixtures",
    "fx-modules",
];

/// Only portable names in the folders of [`ASSET_DIRS`] are eligible for indirection.
pub fn is_asset_name(name: &str) -> bool {
    !name.contains([':', '\\', '\0'])
        && !name.split('/').any(|part| matches!(part, "" | "." | ".."))
        && name
            .split_once('/')
            .is_some_and(|(directory, _)| ASSET_DIRS.contains(&directory))
}

/// Return the assets that the draft at `root` shares with the show's saves, by the names the
/// show uses for them. A list with an invalid entry is an error, so that a save never drops
/// assets without saying so.
pub fn shared_assets(root: &Path) -> io::Result<Assets> {
    let Some(assets) = read_folder_manifest(root)?.remove(ASSETS_KEY) else {
        return Ok(Assets::new());
    };
    let map: Assets = serde_json::from_value(assets)?;
    for (name, asset) in &map {
        if !is_asset_name(name) || !valid_asset_file(&asset.file) || !valid_digest(&asset.sha256) {
            return Err(io::Error::other("Invalid asset reference"));
        }
    }
    Ok(map)
}

/// Return the folder a file of the draft is served from and the file itself.
///
/// The backing location is derived from the mounted draft, never from a path in metadata. A file
/// in the draft wins over a shared asset, so a new upload replaces the saved asset right away.
pub fn resolve(root: &Path, name: &str) -> io::Result<(PathBuf, PathBuf)> {
    let local = root.join(name);
    if is_asset_name(name)
        && !local.try_exists()?
        && let Some(asset) = shared_assets(root)?.get(name)
    {
        let show = root
            .parent()
            .filter(|_| {
                root.ends_with(DRAFT_DIR)
                    || root
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with(STAGED_DRAFT_PREFIX))
            })
            .ok_or_else(|| io::Error::other("Invalid draft location"))?;
        let assets = show.join(ASSETS);
        let object = assets.join(&asset.file);
        if !show.symlink_metadata()?.is_dir()
            || !assets.symlink_metadata()?.is_dir()
            || !object.symlink_metadata()?.is_file()
        {
            return Err(io::Error::other("Invalid backing object"));
        }
        return Ok((assets, object));
    }
    Ok((root.to_owned(), local))
}

/// Replace the list of assets that a draft shares with the show's saves, keeping the rest of
/// its manifest.
pub fn write_shared_assets(root: &Path, shared: &Assets) -> io::Result<()> {
    let assets = serde_json::to_value(shared)?;
    update_folder_manifest(root, |fields| {
        if shared.is_empty() {
            fields.remove(ASSETS_KEY);
        } else {
            fields.insert(ASSETS_KEY.to_owned(), assets);
        }
    })
}

/// Read which files of a draft are copies from the shared libraries. A draft without the list
/// has none.
pub fn library_copies(root: &Path) -> io::Result<LibraryCopies> {
    match fs::read(root.join(LIBRARY_COPIES_FILE)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(LibraryCopies::new()),
        Err(error) => Err(error),
    }
}

/// Replace a draft's list of library copies without ever leaving a partly written one.
pub fn write_library_copies(root: &Path, copies: &LibraryCopies) -> io::Result<()> {
    replace_json(root, LIBRARY_COPIES_FILE, copies)
}

/// List the files directly inside one folder of a draft, as file name and readable path.
///
/// Files the draft holds come first and hide stored assets of the same name. A stored asset that
/// is no longer in the assets folder is left out. The result is sorted by file name.
pub fn list(root: &Path, directory: &str) -> io::Result<Vec<(String, PathBuf)>> {
    let mut files = BTreeMap::new();
    match fs::read_dir(root.join(directory)) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                if entry.path().is_file() {
                    files.insert(
                        entry.file_name().to_string_lossy().into_owned(),
                        entry.path(),
                    );
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    for name in shared_assets(root)?.keys() {
        let Some(file) = name
            .strip_prefix(directory)
            .and_then(|rest| rest.strip_prefix('/'))
            .filter(|file| !file.contains('/') && !files.contains_key(*file))
        else {
            continue;
        };
        if let Ok((_, object)) = resolve(root, name) {
            files.insert(file.to_owned(), object);
        }
    }
    Ok(files.into_iter().collect())
}

/// Stop a draft from using the stored asset kept in `object`, a file of the show's assets folder.
///
/// Returns whether a reference was removed. The stored file itself stays, because earlier saves
/// still use it.
pub fn unshare_asset(root: &Path, object: &Path) -> io::Result<bool> {
    let mut shared = shared_assets(root)?;
    let before = shared.len();
    let stored = root.parent().map(|show| show.join(ASSETS));
    shared.retain(|_, asset| {
        stored.as_ref().map(|dir| dir.join(&asset.file)).as_deref() != Some(object)
    });
    if shared.len() == before {
        return Ok(false);
    }
    write_shared_assets(root, &shared)?;
    Ok(true)
}
