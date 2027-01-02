// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Build a draft in a temporary folder so a failed load leaves the open draft in place.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use tempfile::TempDir;

use crate::{AssetStore, DRAFT_DIR, RevisionContents, ShowStorageWriter, disk::directory};

/// A draft being written for `show`. For an existing show, only the draft folder
/// will be replaced. For a new show, the temporary folder holds both the draft
/// and the files it uses. Dropping it before `commit` leaves the old draft in place.
pub struct PreparedDraft {
    show: PathBuf,
    staging: TempDir,
    create: bool,
}

impl PreparedDraft {
    /// Stage a compressed snapshot and its references without touching the mounted draft.
    /// Reuse files in the same show and copy them into a different show's store.
    /// Report unavailable files so the caller can warn and still open the rest of the show.
    pub fn stage_contents(
        &self,
        source: &AssetStore,
        contents: RevisionContents<impl AsRef<[u8]>>,
        state_hash: u64,
        same_show: bool,
    ) -> Result<Vec<(String, io::Error)>, String> {
        use std::io::Write;

        let folder = self.staging_dir();
        fs::create_dir(&folder).map_err(|e| e.to_string())?;
        let mut missing = Vec::new();
        let store_files = || -> io::Result<()> {
            crate::manifest::check_names(&contents.assets)?;
            let store = AssetStore::new(self.asset_store_root()).lock()?;
            let mut assets = crate::Assets::new();
            for (name, asset) in contents.assets {
                let path = match source.path(&asset) {
                    Ok(path) => path,
                    Err(error) => {
                        missing.push((name, error));
                        continue;
                    }
                };
                let stored = if same_show {
                    store.path(&asset)?;
                    asset
                } else {
                    let mut copy = store.put_file(&name, &path)?;
                    copy.library_copy = asset.library_copy;
                    copy
                };
                assets.insert(name, stored);
            }
            crate::set_folder_assets(&folder, &assets)
        };
        store_files().map_err(|e| e.to_string())?;
        crate::write_folder_snapshot(&folder, state_hash, Some(state_hash), true, |file| {
            file.write_all(contents.snapshot.as_ref())
        })?;
        Ok(missing)
    }

    /// Make room for a draft of `show` when opening a save or copying another show.
    /// The caller writes the show data and chooses which files the draft uses.
    pub fn for_checkout(show: &Path) -> io::Result<Self> {
        Self::allocate(show, !show.try_exists()?)
    }

    /// Start an empty show with a folder for saves. Fail at `commit` if another show took the name.
    pub fn new_show(show: &Path) -> io::Result<Self> {
        let draft = Self::allocate(show, true)?;
        ShowStorageWriter::open(draft.asset_store_root())?;
        Ok(draft)
    }

    /// Create the temporary folder on the same disk as `show` so we can rename it into place.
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

    /// Return whether this draft needs a new show folder.
    pub fn creates_show(&self) -> bool {
        self.create
    }

    /// Return the temporary folder for the draft's show data and list of files.
    pub fn staging_dir(&self) -> PathBuf {
        self.staging.path().join(DRAFT_DIR)
    }

    /// Return the folder that holds the show's assets. Only a new show keeps them in temporary storage.
    pub fn asset_store_root(&self) -> &Path {
        if self.create {
            self.staging.path()
        } else {
            &self.show
        }
    }

    /// Move the finished draft into place. If the move fails, try to put the previous draft back.
    pub fn commit(self) -> io::Result<()> {
        directory(&self.staging_dir())?;
        if self.create {
            return self.install_new_show();
        }
        let _writer = AssetStore::new(&self.show).lock()?;
        self.replace_draft(None)
    }

    /// Save As can replace another show's draft. Keep its previous draft until the
    /// save moves from `temporary` to `destination`. The caller holds the lock on `show`.
    pub(crate) fn install_with_revision(
        self,
        show: &Path,
        temporary: &Path,
        destination: &Path,
    ) -> io::Result<()> {
        if self.create || self.show != show {
            return Err(io::Error::other(
                "The draft must belong to the show being saved",
            ));
        }
        directory(&self.staging_dir())?;
        self.replace_draft(Some((temporary, destination)))
    }

    /// Move the previous draft aside so we can restore it if either the draft or the save fails.
    fn replace_draft(self, revision: Option<(&Path, &Path)>) -> io::Result<()> {
        let target = self.show.join(DRAFT_DIR);
        let previous = self.staging.path().join("previous");
        let existing = target.try_exists()?;
        if existing {
            fs::rename(&target, &previous)?;
        }
        let draft = fs::rename(self.staging_dir(), &target);
        let (error, undo) = match (draft, revision) {
            (Ok(()), None) => return Ok(()),
            (Ok(()), Some((from, to))) => match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(error) => (error, fs::rename(&target, self.staging_dir())),
            },
            (Err(error), _) => (error, Ok(())),
        };
        let restore = undo.and_then(|()| {
            if existing {
                fs::rename(&previous, &target)?;
            }
            Ok(())
        });
        if let Err(rollback) = restore {
            let retained = self.staging.keep();
            return Err(io::Error::other(format!(
                "Save failed: {error}. Could not restore the draft: {rollback}. Kept the temporary folder at {}",
                retained.display()
            )));
        }
        Err(error)
    }

    /// Create the show folder only if the name is still free. Remove it if moving the files fails.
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
        assert!(prepared.replace_draft(None).is_err());
        assert_eq!(fs::read(draft.join("original")).unwrap(), b"preserved");
    }

    /// If the new save cannot move into place, reopen the draft that held the operator's edits.
    #[test]
    fn failed_revision_move_restores_the_previous_draft() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let draft = root.path().join(DRAFT_DIR);
        fs::create_dir(&draft)?;
        fs::write(draft.join("original"), b"edits")?;
        let prepared = PreparedDraft::for_checkout(root.path())?;
        fs::create_dir(prepared.staging_dir())?;
        let missing = root.path().join("missing");
        let destination = root.path().join("save");
        assert!(
            prepared
                .install_with_revision(root.path(), &missing, &destination)
                .is_err()
        );
        assert_eq!(fs::read(draft.join("original"))?, b"edits");
        assert!(!destination.exists());
        Ok(())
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

/// Remove a library draft and free its show name only if no save could be lost.
/// Keep the show folder if any save is damaged, missing a manifest or unreadable.
pub fn discard_draft(show_dir: &Path) -> Result<(), String> {
    let draft_dir = show_dir.join(DRAFT_DIR);
    if !draft_dir.exists() {
        return Ok(());
    }
    std::fs::remove_dir_all(&draft_dir).map_err(|error| {
        format!(
            "failed to remove showfile draft {}: {}",
            draft_dir.display(),
            error
        )
    })?;
    let unsaved = crate::ShowStorage::is_show(show_dir)
        && crate::ShowStorage::open(show_dir).is_ok_and(|storage| {
            storage.newest().is_none()
                && storage.skipped().is_empty()
                && storage.damaged().is_empty()
        });
    if unsaved {
        std::fs::remove_dir_all(show_dir).map_err(|error| {
            format!(
                "failed to remove unsaved show {}: {}",
                show_dir.display(),
                error
            )
        })?;
    }
    Ok(())
}
