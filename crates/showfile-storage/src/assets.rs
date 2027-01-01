// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Asset names and digests, and the assets that a show's saves use.

use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

use sha2::{Digest, Sha256};

use crate::{disk::*, manifest::*, revisions::*, store::*};

/// Folder of assets, named by original name and digest.
pub const ASSETS: &str = "assets";

/// Length of the digest prefix that ends a revision ID.
pub(crate) const DIGEST_PREFIX_LEN: usize = 8;

/// Return the object ID of a byte slice.
pub(crate) fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Format a digest as the lowercase hexadecimal used for object names.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Hash a stream in bounded memory while copying it to `output`.
pub(crate) fn fingerprint(mut input: impl Read, mut output: impl Write) -> io::Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 32768];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        output.write_all(&buffer[..n])?;
    }
    Ok(hex(&hash.finalize()))
}

/// Return the SHA-256 digest of a file's contents, as stored in a manifest.
pub fn file_digest(path: &Path) -> io::Result<String> {
    fingerprint(File::open(path)?, io::sink())
}

/// Return the SHA-256 digest of everything `input` yields, as stored in a manifest. Callers
/// that report progress wrap the reader.
pub fn reader_digest(input: impl Read) -> io::Result<String> {
    fingerprint(input, io::sink())
}

/// Accept only complete lowercase SHA-256 digests.
pub(crate) fn valid_digest(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// Accept only one plain file or folder name, which can never lead outside its folder and is
/// never a file the writer keeps for itself.
pub(crate) fn valid_asset_component(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with('.')
        && !part.contains(['/', '\\', ':', '\0'])
        && Path::new(part).file_name().and_then(|name| name.to_str()) == Some(part)
}

/// Return whether the show can use a file under this name: a relative path that every platform can
/// write and that never leads outside the folder it is extracted into.
pub fn storable_name(name: &str) -> bool {
    !name.contains(['\\', ':', '\0'])
        && !name.split('/').any(|part| matches!(part, "" | "." | ".."))
}

/// Accept only names of files inside the assets folder or inside one folder below it, so a
/// manifest can never name a path outside it or a file the writer keeps for itself.
pub fn valid_asset_file(file: &str) -> bool {
    let mut parts = file.split('/');
    let valid = parts.by_ref().take(2).all(valid_asset_component);
    valid && parts.next().is_none()
}

/// Folders of the assets folder by kind of file, for the folders the show uses for one purpose.
///
/// A stored file is content that more than one feature can use, so its folder says what the file
/// is. The manifest keeps the name the show uses, which says what the file is for.
pub(crate) const ASSET_FOLDERS: [(&str, &str); 3] = [
    ("timeline-audio", "audio"),
    ("board-images", "images"),
    ("scene-objects", "objects"),
];

/// Name an asset after the digest of its contents, inside a folder for its kind, for example
/// `audio/<digest>.mp3` for a file the show calls `timeline-audio/<timeline>/Opening Track.mp3`.
/// Two files with the same contents share one stored file whatever the show calls them, and two
/// different files never share a name. A first folder that [`ASSET_FOLDERS`] doesn't list, such
/// as `fixtures`, is kept. A name without a folder is stored directly in the assets folder.
pub fn asset_file_name(name: &str, sha256: &str) -> String {
    let file = asset_base_name(name, sha256);
    match name.split_once('/') {
        Some((used_for, _)) if valid_asset_component(used_for) => {
            let folder = ASSET_FOLDERS
                .iter()
                .find(|(folder, _)| *folder == used_for)
                .map_or(used_for, |(_, kind)| kind);
            format!("{folder}/{file}")
        }
        _ => file,
    }
}

/// Name an asset without the folder it is stored in: its digest, followed by the extension
/// of the name the show uses, in lowercase, so that other programs still know the file's type.
pub(crate) fn asset_base_name(name: &str, sha256: &str) -> String {
    let original = Path::new(name.rsplit('/').next().unwrap_or(name));
    match original
        .extension()
        .and_then(|extension| extension.to_str())
    {
        Some(extension)
            if (1..=10).contains(&extension.len())
                && extension.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            format!("{sha256}.{}", extension.to_ascii_lowercase())
        }
        _ => sha256.to_owned(),
    }
}

impl ShowStorage {
    /// The show's stored assets.
    pub fn assets(&self) -> &AssetStore {
        &self.assets
    }

    /// Expand a revision's assets into a fresh directory under the names the show uses.
    pub fn extract(&self, manifest: &Manifest, destination: &Path) -> io::Result<()> {
        self.extract_matching(manifest, destination, |_| true)
    }

    /// Expand the assets of a revision that `wanted` accepts by name into a fresh directory.
    /// Assets it rejects are neither read nor checked, so their damage does not fail the call.
    pub fn extract_matching(
        &self,
        manifest: &Manifest,
        destination: &Path,
        wanted: impl Fn(&str) -> bool,
    ) -> io::Result<()> {
        check_names(&manifest.assets)?;
        fs::create_dir(destination)?;
        for (name, asset) in manifest.assets.iter().filter(|(name, _)| wanted(name)) {
            let path = destination.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            self.assets.extract(asset, &path)?;
        }
        Ok(())
    }
}

impl ShowStorageWriter {
    /// The show's stored assets, which this writer can add to.
    pub fn assets(&self) -> &LockedStore {
        &self.assets
    }

    /// Delete stored assets that no kept revision and no file name in `pinned` uses, along with
    /// leftovers of interrupted saves.
    ///
    /// Does nothing while a manifest in the show cannot be read, because nothing says what that
    /// revision uses. Revision folders without a manifest stay as they are.
    pub fn collect(&mut self, mut pinned: BTreeSet<String>) -> io::Result<()> {
        if !self.damaged.is_empty() {
            return Err(invalid("a save in this show cannot be read"));
        }
        for (_, manifest) in &self.revisions {
            pinned.extend(manifest.assets.values().map(|asset| asset.file.clone()));
        }
        self.assets.remove_unused(&pinned)?;
        let revisions = self.root.join(REVISIONS);
        for item in fs::read_dir(revisions)? {
            let item = item?;
            if item.file_name().to_string_lossy().starts_with(".tmp")
                && directory(&item.path()).is_ok()
            {
                fs::remove_dir_all(item.path())?;
            }
        }
        Ok(())
    }
}
