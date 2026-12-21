// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Draft writers always use local paths. Readers may use immutable show assets.
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

/// Private metadata excluded from exports and revisions.
pub const FILE: &str = ".nightfall-media.json";
/// Logical media paths and their immutable object hashes.
pub type Bindings = BTreeMap<String, String>;

/// Only portable media names are eligible for indirection.
pub fn media(name: &str) -> bool {
    !name.contains([':', '\\', '\0'])
        && !name.split('/').any(|part| matches!(part, "" | "." | ".."))
        && (name.starts_with("timeline-audio/")
            || name.starts_with("board-images/")
            || name.starts_with("scene-objects/"))
}

/// Reject broken metadata instead of silently dropping assets on save.
pub fn bindings(root: &Path) -> io::Result<Bindings> {
    let path = root.join(FILE);
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Bindings::new()),
        Err(e) => return Err(e),
        Ok(m) if !m.is_file() => return Err(io::Error::other("Invalid draft bindings")),
        _ => {}
    }
    let map: Bindings = serde_json::from_slice(&fs::read(path)?)?;
    for (name, id) in &map {
        if !media(name)
            || id.len() != 64
            || !id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(io::Error::other("Invalid media reference"));
        }
    }
    Ok(map)
}

/// Derive the backing location from the mounted draft, never from a path in metadata.
pub fn resolve(root: &Path, name: &str) -> io::Result<(PathBuf, PathBuf)> {
    let local = root.join(name);
    if media(name)
        && !local.try_exists()?
        && let Some(id) = bindings(root)?.get(name)
    {
        let parent = root
            .parent()
            .filter(|p| p.ends_with("drafts"))
            .and_then(Path::parent)
            .ok_or_else(|| io::Error::other("Invalid draft location"))?;
        let show = parent.join(
            root.file_name()
                .ok_or_else(|| io::Error::other("Missing draft name"))?,
        );
        let assets = show.join("assets");
        let object = assets.join(id);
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
