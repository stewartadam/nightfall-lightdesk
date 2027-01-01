// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! A mount owns its pending writes and publishes both lookups as one immutable value.
//! The owner supplies the names that the current show actually uses. A retained revision
//! or an unrelated file in the store cannot grant access by digest.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read, Seek},
    sync::Arc,
};

use nightfall_showfile_storage::{AssetStore, Staged, file_digest, reader_digest, storable_name};

use super::{SHOW_DATA_FILES, ShowAssets, invalid_name};

/// Never expose a snapshot, manifest or pending upload as a show asset.
fn asset_name(name: &str) -> bool {
    storable_name(name)
        && !SHOW_DATA_FILES
            .iter()
            .any(|file| file.eq_ignore_ascii_case(name))
        && !name
            .rsplit('/')
            .next()
            .is_some_and(|file| file.starts_with(".tmp"))
}

/// One logical name's contents and retention policy. Loose overrides belong to the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetBinding {
    pub digest: String,
    pub library_copy: bool,
}

/// A single generation of the mounted show's approved names and all aliases of each digest.
#[derive(Default, Debug)]
pub struct AssetIndex {
    names: BTreeMap<String, AssetBinding>,
    aliases: BTreeMap<String, BTreeSet<String>>,
}

impl AssetIndex {
    /// Resolve an approved name, including any loose file that overrides the draft manifest.
    pub fn binding(&self, name: &str) -> Option<&AssetBinding> {
        self.names.get(name)
    }

    /// Return names in deterministic order, preserving each name's own cleanup policy.
    pub fn aliases(&self, digest: &str) -> impl Iterator<Item = &str> {
        self.aliases
            .get(digest)
            .into_iter()
            .flatten()
            .map(String::as_str)
    }

    /// Hold the writer lock while resolving references so the two maps see one manifest.
    fn read(assets: &ShowAssets, names: &BTreeSet<String>) -> io::Result<Self> {
        let _guard = assets.store.as_ref().map(AssetStore::lock).transpose()?;
        let stored = assets.stored()?;
        let mut index = Self::default();
        for name in names {
            if !asset_name(name) {
                return Err(invalid_name(name));
            }
            let binding = if let Some(path) = assets.loose(name)? {
                AssetBinding {
                    digest: file_digest(&path)?,
                    library_copy: false,
                }
            } else if let (Some(store), Some(asset)) = (&assets.store, stored.get(name)) {
                match store.path(asset) {
                    Ok(_) => AssetBinding {
                        digest: asset.sha256.clone(),
                        library_copy: asset.library_copy,
                    },
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error),
                }
            } else {
                continue;
            };
            index
                .aliases
                .entry(binding.digest.clone())
                .or_default()
                .insert(name.clone());
            index.names.insert(name.clone(), binding);
        }
        Ok(index)
    }
}

/// Dropping an unattached upload removes its temporary file. The mount token prevents
/// reuse after a show switch, including when another show opens the same draft path.
pub struct PendingAsset {
    mount: Arc<()>,
    staged: Staged,
}

impl PendingAsset {
    /// Return the public content ID without exposing the staging path.
    pub fn digest(&self) -> &str {
        self.staged.digest()
    }
}

/// File operations for one mount. Run them on a blocking worker and publish the resulting
/// snapshot to readers. Construct a fresh mount after restoring or switching shows.
pub struct MountedAssets {
    assets: ShowAssets,
    token: Arc<()>,
    approved: BTreeSet<String>,
    index: Arc<AssetIndex>,
}

impl MountedAssets {
    /// Build the initial lookups from the references authorized by the mounted show.
    pub fn new(assets: ShowAssets, names: &BTreeSet<String>) -> io::Result<Self> {
        let index = Arc::new(AssetIndex::read(&assets, names)?);
        Ok(Self {
            assets,
            token: Arc::new(()),
            approved: names.clone(),
            index,
        })
    }

    /// Keep a consistent pair of lookups while a subsequent write publishes a new generation.
    pub fn index(&self) -> Arc<AssetIndex> {
        self.index.clone()
    }

    /// Replace both lookups after a commit, loose file change or reference change.
    pub fn refresh(&mut self, names: &BTreeSet<String>) -> io::Result<()> {
        self.approved.clone_from(names);
        self.rebuild()
    }

    /// Revoke access on read failure so a removed reference cannot stay authorized.
    fn rebuild(&mut self) -> io::Result<()> {
        self.index = Arc::default();
        self.index = Arc::new(AssetIndex::read(&self.assets, &self.approved)?);
        Ok(())
    }

    /// Hash and sync validated bytes on the show's filesystem without changing its manifest.
    pub fn stage(&self, input: impl Read) -> io::Result<PendingAsset> {
        std::fs::create_dir_all(&self.assets.folder)?;
        let staged = Staged::write(&self.assets.folder, input)?;
        Ok(PendingAsset {
            mount: self.token.clone(),
            staged,
        })
    }

    /// Commit an upload under a domain-selected name. The caller authorizes the name only
    /// after the corresponding edit succeeds, by refreshing the show's reference set.
    pub fn attach(&mut self, name: &str, pending: PendingAsset) -> io::Result<()> {
        if !Arc::ptr_eq(&pending.mount, &self.token) || !asset_name(name) {
            return Err(invalid_name(name));
        }
        self.assets
            .change(|writer| writer.place(name, pending.staged, false))?;
        self.rebuild()
    }

    /// Verify the open handle rather than checking one file and opening a replacement.
    /// A bad alias must not hide a second, healthy copy of the same contents.
    pub fn open(&self, digest: &str) -> io::Result<File> {
        for name in self.index.aliases(digest) {
            let Ok(mut file) = self.assets.path(name).and_then(File::open) else {
                continue;
            };
            if reader_digest(&mut file).is_ok_and(|actual| actual == digest) {
                file.rewind()?;
                return Ok(file);
            }
        }
        Err(io::Error::new(io::ErrorKind::NotFound, "asset unavailable"))
    }
}
