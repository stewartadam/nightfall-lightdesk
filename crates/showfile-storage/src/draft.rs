// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Prepare a working draft on the destination volume and install it once the show can open.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use tempfile::TempDir;

use crate::{AssetStore, DRAFT_DIR, ShowStorageWriter, disk::directory};

/// A private working draft. Dropping it before commit leaves the existing draft in place.
/// A replacement shares the show's immutable asset store. A new show stages its own store.
pub struct PreparedDraft {
    show: PathBuf,
    staging: TempDir,
    create: bool,
}

impl PreparedDraft {
    /// Allocate a temporary directory for a checkout or import. The caller fills the draft.
    pub fn for_checkout(show: &Path) -> io::Result<Self> {
        Self::allocate(show, !show.try_exists()?)
    }

    /// Prepare an empty show with a revision history. Commit must claim a new name.
    pub fn new_show(show: &Path) -> io::Result<Self> {
        let draft = Self::allocate(show, true)?;
        ShowStorageWriter::open(draft.asset_store_root())?;
        Ok(draft)
    }

    /// Keep renames on the same filesystem and unfinished drafts out of the show list.
    fn allocate(show: &Path, create: bool) -> io::Result<Self> {
        let parent = if create {
            show.parent()
                .ok_or_else(|| io::Error::other("Missing show root"))?
        } else {
            show
        };
        fs::create_dir_all(parent).map_err(|error| {
            io::Error::other(format!(
                "Cannot create the show folder {}: {error}",
                parent.display()
            ))
        })?;
        let staging = tempfile::Builder::new()
            .prefix(".checkout-")
            .tempdir_in(parent)?;
        Ok(Self {
            show: show.to_owned(),
            staging,
            create,
        })
    }

    /// The show folder that will own the working draft.
    pub fn show_dir(&self) -> &Path {
        &self.show
    }

    /// Whether installation must reserve the entire show folder.
    pub fn creates_show(&self) -> bool {
        self.create
    }

    /// Directory where the caller writes the draft snapshot and manifest.
    pub fn staging_dir(&self) -> PathBuf {
        self.staging.path().join(DRAFT_DIR)
    }

    /// Show folder holding the assets referenced by the prepared manifest.
    pub fn asset_store_root(&self) -> &Path {
        if self.create {
            self.staging.path()
        } else {
            &self.show
        }
    }

    /// Install the staged files on disk. If the final rename fails, try to restore the old draft.
    pub fn commit(self) -> io::Result<()> {
        directory(&self.staging_dir())?;
        if self.create {
            return self.install_new_show();
        }
        self.replace_draft()
    }

    /// Preserve the old draft until the staged directory has taken its place.
    fn replace_draft(self) -> io::Result<()> {
        let _writer = AssetStore::new(&self.show).lock()?;
        let target = self.show.join(DRAFT_DIR);
        let previous = self.staging.path().join("previous");
        let existing = target.try_exists()?;
        if existing {
            fs::rename(&target, &previous)?;
        }
        if let Err(error) = fs::rename(self.staging_dir(), &target) {
            if existing && let Err(rollback) = fs::rename(&previous, &target) {
                // The temporary folder now holds the only copy of the outgoing draft.
                let _ = self.staging.keep();
                return Err(io::Error::other(format!(
                    "Install failed: {error}. Rollback failed: {rollback}. Previous draft retained at {}",
                    previous.display()
                )));
            }
            return Err(error);
        }
        Ok(())
    }

    /// Reserve the name exclusively. Only remove a folder we created ourselves.
    fn install_new_show(&self) -> io::Result<()> {
        fs::create_dir(&self.show)?;
        let install = || -> io::Result<()> {
            for entry in fs::read_dir(self.staging.path())? {
                let entry = entry?;
                fs::rename(entry.path(), self.show.join(entry.file_name()))?;
            }
            Ok(())
        };
        if let Err(error) = install() {
            fs::remove_dir_all(&self.show).map_err(|cleanup| io::Error::other(format!(
                "Install failed: {error}. Could not remove the incomplete show at {}: {cleanup}",
                self.show.display()
            )))?;
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A missing prepared folder fails the rename after the previous draft has moved.
    #[test]
    fn failed_draft_install_restores_the_previous_directory() {
        let root = tempfile::tempdir().unwrap();
        let draft = root.path().join(DRAFT_DIR);
        fs::create_dir(&draft).unwrap();
        fs::write(draft.join("original"), b"preserved").unwrap();
        let prepared = PreparedDraft::for_checkout(root.path()).unwrap();
        assert!(prepared.replace_draft().is_err());
        assert_eq!(fs::read(draft.join("original")).unwrap(), b"preserved");
    }

    /// A file at the staged path must never displace the existing draft directory.
    #[test]
    fn replacement_requires_a_draft_directory() {
        let root = tempfile::tempdir().unwrap();
        let draft = root.path().join(DRAFT_DIR);
        fs::create_dir(&draft).unwrap();
        fs::write(draft.join("original"), b"preserved").unwrap();
        let prepared = PreparedDraft::for_checkout(root.path()).unwrap();
        fs::write(prepared.staging_dir(), b"invalid").unwrap();
        assert!(prepared.commit().is_err());
        assert_eq!(fs::read(draft.join("original")).unwrap(), b"preserved");
    }

    /// Dropping a replacement discards its manifest and leaves the existing store in use.
    #[test]
    fn abandoned_checkout_removes_only_temporary_files() {
        let root = tempfile::tempdir().unwrap();
        let prepared = PreparedDraft::for_checkout(root.path()).unwrap();
        assert_eq!(prepared.asset_store_root(), root.path());
        let folder = prepared.staging_dir();
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("snapshot"), b"candidate").unwrap();
        drop(prepared);
        assert!(!folder.exists());
        assert!(!root.path().join(DRAFT_DIR).exists());
    }

    /// Another creator can take the name while a show is loading.
    #[test]
    fn new_show_never_overwrites_a_competing_folder() {
        let root = tempfile::tempdir().unwrap();
        let show = root.path().join("Tour");
        let prepared = PreparedDraft::new_show(&show).unwrap();
        assert!(!show.exists());
        fs::create_dir(prepared.staging_dir()).unwrap();
        fs::create_dir(&show).unwrap();
        fs::write(show.join("original"), b"preserved").unwrap();
        assert_eq!(
            prepared.commit().unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(show.join("original")).unwrap(), b"preserved");
    }
}
