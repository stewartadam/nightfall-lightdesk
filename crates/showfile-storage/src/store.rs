// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The `assets` folder of a show, which keeps one copy of each asset's contents.
//!
//! A stored file is named after the SHA-256 digest of its contents, and never changes. The working
//! draft and the show's saves refer to it through an [`Asset`].

use std::{
    collections::BTreeSet,
    fs::{self, File, TryLockError},
    io::{self, Read},
    ops::Deref,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use tempfile::{NamedTempFile, TempPath};

use crate::{assets::*, disk::*, manifest::*};

/// Empty file that carries the show's writer lock.
const LOCK: &str = ".writer";
/// How long a writer waits for another one. A save takes well under a second for a show whose
/// files are stored already, so this only runs out when a writer hangs.
const LOCK_WAIT: Duration = Duration::from_secs(10);
/// Time between two attempts to take the writer lock.
const LOCK_RETRY: Duration = Duration::from_millis(5);

/// New contents that are written and hashed, and only need their final name.
pub struct Staged {
    file: TempPath,
    sha256: String,
}

impl Staged {
    /// Identify a pending write before the show gives it a logical name.
    pub fn digest(&self) -> &str {
        &self.sha256
    }

    /// Write a stream to a temporary file in `folder`, which must be on the same disk as the
    /// file's final place, and make it durable.
    pub fn write(folder: &Path, input: impl Read) -> io::Result<Self> {
        let mut file = NamedTempFile::new_in(folder)?;
        let sha256 = fingerprint(input, &mut file)?;
        file.as_file().sync_all()?;
        Ok(Self {
            file: file.into_temp_path(),
            sha256,
        })
    }

    /// Move the file to `path`, replacing a file that is there, and create its folder.
    pub fn persist(self, path: &Path) -> io::Result<()> {
        let folder = path
            .parent()
            .ok_or_else(|| invalid("a file needs a folder"))?;
        fs::create_dir_all(folder)?;
        self.file.persist(path).map_err(|error| error.error)?;
        sync_directory(folder);
        Ok(())
    }
}

/// Read access to the stored files of one show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetStore {
    show: PathBuf,
}

impl AssetStore {
    /// Return the store of the show folder `show`, which may not have stored anything yet.
    pub fn new(show: &Path) -> Self {
        Self {
            show: show.to_owned(),
        }
    }

    /// Return the folder that holds the stored files.
    fn folder(&self) -> PathBuf {
        self.show.join(ASSETS)
    }

    /// Return where a stored file is, without checking its contents.
    pub fn path(&self, asset: &Asset) -> io::Result<PathBuf> {
        if !valid_asset_file(&asset.file) {
            return Err(invalid("invalid stored asset"));
        }
        let folder = self.folder();
        directory(&folder)?;
        let path = folder.join(&asset.file);
        // A link in place of the folder for one kind of file would lead out of the show.
        directory(path.parent().unwrap_or(&folder))?;
        regular(&path)?;
        Ok(path)
    }

    /// Read a whole stored file and check it against its digest.
    pub fn verify(&self, asset: &Asset) -> io::Result<()> {
        if file_digest(&self.path(asset)?)? != asset.sha256 {
            return Err(invalid("asset checksum mismatch"));
        }
        Ok(())
    }

    /// Copy a stored file to `destination`, which must not exist, and check it on the way.
    pub fn extract(&self, asset: &Asset, destination: &Path) -> io::Result<()> {
        let source = File::open(self.path(asset)?)?;
        if fingerprint(source, File::create_new(destination)?)? != asset.sha256 {
            return Err(invalid("asset checksum mismatch"));
        }
        Ok(())
    }

    /// Take the show's writer lock, waiting for a writer that already holds it. Creates the show
    /// folder and its assets folder when they are missing.
    ///
    /// A thread that holds the lock must not call this again, because it would wait for itself.
    pub fn lock(&self) -> io::Result<LockedStore> {
        self.lock_within(LOCK_WAIT)
    }

    /// Take the writer lock like [`Self::lock`], giving up after `wait`.
    fn lock_within(&self, wait: Duration) -> io::Result<LockedStore> {
        fs::create_dir_all(&self.show)?;
        directory(&self.show)?;
        let folder = self.folder();
        fs::create_dir_all(&folder)?;
        directory(&folder)?;
        let path = self.show.join(LOCK);
        if path.try_exists()? {
            regular(&path)?;
        }
        let lock = File::options()
            .read(true)
            .append(true)
            .create(true)
            .open(path)?;
        let started = Instant::now();
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if started.elapsed() < wait => {
                    std::thread::sleep(LOCK_RETRY);
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "another save of this show is still running",
                    ));
                }
                Err(TryLockError::Error(error)) => return Err(error),
            }
        }
        Ok(LockedStore {
            store: self.clone(),
            _lock: lock,
        })
    }
}

/// Exclusive write access to the stored files of one show, for as long as it lives.
#[derive(Debug)]
pub struct LockedStore {
    store: AssetStore,
    _lock: File,
}

impl Deref for LockedStore {
    type Target = AssetStore;

    /// Lets a writer read the files it is changing.
    fn deref(&self) -> &AssetStore {
        &self.store
    }
}

impl LockedStore {
    /// Store a stream as the file the show calls `name`.
    pub fn put(&self, name: &str, input: impl Read) -> io::Result<Asset> {
        self.place(name, Staged::write(&self.folder(), input)?)
    }

    /// Store a copy of a file as the file the show calls `name`, writing nothing when the show
    /// already holds its contents under that name.
    pub fn put_file(&self, name: &str, path: &Path) -> io::Result<Asset> {
        let asset = stored_as(name, file_digest(path)?);
        if self.verify(&asset).is_ok() {
            return Ok(asset);
        }
        self.put(name, File::open(path)?)
    }

    /// Give staged contents their place in the store. A damaged file with the same name is
    /// replaced.
    pub fn place(&self, name: &str, staged: Staged) -> io::Result<Asset> {
        let asset = stored_as(name, staged.sha256.clone());
        if self.verify(&asset).is_err() {
            let path = self.folder().join(&asset.file);
            if let Some(kind) = path.parent().filter(|kind| kind.symlink_metadata().is_ok()) {
                directory(kind)?;
            }
            staged.persist(&path)?;
        }
        Ok(asset)
    }

    /// Delete every stored file whose name is not in `used`, along with leftovers of interrupted
    /// writes and folders that end up empty.
    pub fn remove_unused(&self, used: &BTreeSet<String>) -> io::Result<()> {
        let remove = |path: &Path, file: &str| -> io::Result<()> {
            if !used.contains(file) && regular(path).is_ok() {
                fs::remove_file(path)?;
            }
            Ok(())
        };
        for item in fs::read_dir(self.folder())? {
            let item = item?;
            let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if directory(&item.path()).is_err() {
                remove(&item.path(), &name)?;
                continue;
            }
            for stored in fs::read_dir(item.path())? {
                let stored = stored?;
                if let Some(file) = stored.file_name().to_str() {
                    remove(&stored.path(), &format!("{name}/{file}"))?;
                }
            }
            // Fails while the folder still holds files, which is when it has to stay.
            let _ = fs::remove_dir(item.path());
        }
        Ok(())
    }
}

/// Describe contents with the digest `sha256` as the stored file the show calls `name`.
fn stored_as(name: &str, sha256: String) -> Asset {
    Asset {
        file: asset_file_name(name, &sha256),
        sha256,
        library_copy: false,
    }
}

#[cfg(test)]
mod tests;
