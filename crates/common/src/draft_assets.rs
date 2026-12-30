// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Draft writers always use local paths. Readers may use the show's stored assets.
//!
//! A draft lives in the `draft` folder of its show. The `assets` entry of its manifest lists the
//! assets it shares with the show's saves. Those assets stay in the show's `assets` folder instead
//! of being copied.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

/// Manifest of a plain show folder such as a draft. It describes the show data beside it, and
/// its [`ASSETS_KEY`] entry lists the stored files a draft uses without holding a copy.
pub const FILE: &str = "manifest.json";
/// Entry of the manifest that maps the names a draft uses to stored files.
pub const ASSETS_KEY: &str = "assets";

/// A manifest as the JSON object it is stored as.
pub type ManifestFields = serde_json::Map<String, serde_json::Value>;

/// Held while a manifest is read, changed and written back. The show data and the file list
/// are written by different code, and neither may drop what the other wrote.
static MANIFEST_WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Read the manifest of the show folder `root`. A folder without one has no fields.
pub fn read_manifest(root: &Path) -> io::Result<ManifestFields> {
    let path = root.join(FILE);
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ManifestFields::new()),
        Err(e) => return Err(e),
        Ok(m) if !m.is_file() => return Err(io::Error::other("Invalid manifest")),
        _ => {}
    }
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

/// Change the manifest of the show folder `root` and replace the file in one step, so a reader
/// never sees part of it. `edit` gets the current fields, or none when the manifest is missing
/// or unreadable. A manifest that ends up without fields is removed.
pub fn update_manifest(root: &Path, edit: impl FnOnce(&mut ManifestFields)) -> io::Result<()> {
    let _guard = MANIFEST_WRITES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut fields = read_manifest(root).unwrap_or_default();
    edit(&mut fields);
    let path = root.join(FILE);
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
/// Name of a show's working draft folder.
pub const DRAFT_DIR: &str = "draft";
/// Name of a show's folder of stored assets.
pub const ASSETS_DIR: &str = "assets";

/// A stored asset that a draft uses without holding a copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    /// Name of the file inside the show's assets folder.
    pub file: String,
    /// SHA-256 digest of the file's contents.
    pub sha256: String,
}

/// Logical asset paths and the stored files they refer to.
pub type Bindings = BTreeMap<String, Binding>;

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

/// Return whether a stored file name stays inside the assets folder: a plain file name, or one
/// folder and a file name.
fn stored_file(file: &str) -> bool {
    /// Return whether one part of the name is a plain file or folder name.
    fn plain(part: &str) -> bool {
        !part.is_empty()
            && !part.starts_with('.')
            && !part.contains(['/', '\\', ':', '\0'])
            && Path::new(part).file_name().and_then(|name| name.to_str()) == Some(part)
    }
    let mut parts = file.split('/');
    let valid = parts.by_ref().take(2).all(plain);
    valid && parts.next().is_none()
}

/// Reject broken metadata instead of silently dropping assets on save.
pub fn bindings(root: &Path) -> io::Result<Bindings> {
    let Some(assets) = read_manifest(root)?.remove(ASSETS_KEY) else {
        return Ok(Bindings::new());
    };
    let map: Bindings = serde_json::from_value(assets)?;
    for (name, binding) in &map {
        if !is_asset_name(name)
            || !stored_file(&binding.file)
            || binding.sha256.len() != 64
            || !binding
                .sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(io::Error::other("Invalid asset reference"));
        }
    }
    Ok(map)
}

/// Return the folder a file of the draft is served from and the file itself.
///
/// The backing location is derived from the mounted draft, never from a path in metadata. A file
/// in the draft wins over a binding, so a new upload replaces the saved asset right away.
pub fn resolve(root: &Path, name: &str) -> io::Result<(PathBuf, PathBuf)> {
    let local = root.join(name);
    if is_asset_name(name)
        && !local.try_exists()?
        && let Some(binding) = bindings(root)?.get(name)
    {
        let show = root
            .parent()
            .filter(|_| root.ends_with(DRAFT_DIR))
            .ok_or_else(|| io::Error::other("Invalid draft location"))?;
        let assets = show.join(ASSETS_DIR);
        let object = assets.join(&binding.file);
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

/// Replace the list of stored files a draft uses, keeping the rest of its manifest.
pub fn write_bindings(root: &Path, bindings: &Bindings) -> io::Result<()> {
    let assets = serde_json::to_value(bindings)?;
    update_manifest(root, |fields| {
        if bindings.is_empty() {
            fields.remove(ASSETS_KEY);
        } else {
            fields.insert(ASSETS_KEY.to_owned(), assets);
        }
    })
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
    for name in bindings(root)?.keys() {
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
pub fn unbind_object(root: &Path, object: &Path) -> io::Result<bool> {
    let mut bindings = bindings(root)?;
    let before = bindings.len();
    let stored = root.parent().map(|show| show.join(ASSETS_DIR));
    bindings.retain(|_, binding| {
        stored
            .as_ref()
            .map(|dir| dir.join(&binding.file))
            .as_deref()
            != Some(object)
    });
    if bindings.len() == before {
        return Ok(false);
    }
    write_bindings(root, &bindings)?;
    Ok(true)
}
