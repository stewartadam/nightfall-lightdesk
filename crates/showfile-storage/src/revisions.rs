// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! A show's `revisions` folder: opening a show's saves, publishing a save and removing old ones.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Write},
    ops::Deref,
    path::{Path, PathBuf},
};

use crate::{assets::*, disk::*, manifest::*};

/// Folder of revisions, each a folder named by save time and digest.
pub const REVISIONS: &str = "revisions";

/// Compressed snapshot inside a revision folder.
pub const SNAPSHOT: &str = "showfile.json.gz";

/// Empty file that carries the writer lock.
pub(crate) const LOCK: &str = ".writer";

/// Read access to a show's revisions as they were when it was opened.
pub struct ShowStorage {
    pub(crate) root: PathBuf,
    /// Readable revisions, oldest first.
    pub(crate) revisions: Vec<(String, Manifest)>,
    pub(crate) skipped: Vec<String>,
    pub(crate) damaged: Vec<String>,
    /// The revisions in `damaged` that a newer container format wrote.
    pub(crate) newer: BTreeMap<String, NewerSave>,
}

/// Exclusive write access to a show's revisions.
pub struct ShowStorageWriter {
    pub(crate) storage: ShowStorage,
    pub(crate) _lock: File,
}

impl Deref for ShowStorageWriter {
    type Target = ShowStorage;

    /// Lets a writer read the revisions it is changing.
    fn deref(&self) -> &ShowStorage {
        &self.storage
    }
}

/// Name a revision after its save time in UTC and the digest of its manifest, for example
/// `20261224T100947Z-24f06e24`.
pub(crate) fn revision_id(timestamp_ms: u64, manifest: &[u8]) -> io::Result<String> {
    let time = i64::try_from(timestamp_ms)
        .ok()
        .and_then(|time| jiff::Timestamp::from_millisecond(time).ok())
        .ok_or_else(|| invalid("invalid save time"))?;
    Ok(format!(
        "{}-{}",
        time.strftime("%Y%m%dT%H%M%SZ"),
        &digest(manifest)[..DIGEST_PREFIX_LEN]
    ))
}

/// Accept only names that [`revision_id`] can produce, so an ID can never name a path outside
/// its folder.
pub fn valid_revision_id(id: &str) -> bool {
    let Some((time, digest)) = id.split_once('-') else {
        return false;
    };
    let digits = |part: &str| part.bytes().all(|c| c.is_ascii_digit());
    time.is_ascii()
        && time.len() == 16
        && digits(&time[..8])
        && &time[8..9] == "T"
        && digits(&time[9..15])
        && time.ends_with('Z')
        && digest.len() == DIGEST_PREFIX_LEN
        && digest
            .bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

impl ShowStorage {
    /// Return whether a folder is laid out as a show that keeps its own saves.
    pub fn is_show(root: &Path) -> bool {
        root.join(REVISIONS).is_dir() && root.join(ASSETS).is_dir()
    }

    /// Open a show for reading. A save in another thread does not block this or fail because of it.
    ///
    /// Only manifests are read, so this stays fast for shows with large snapshots.
    pub fn open(root: &Path) -> io::Result<Self> {
        directory(root)?;
        let parent = root.join(REVISIONS);
        directory(&parent)?;
        let mut revisions = vec![];
        let mut skipped = vec![];
        let mut damaged = vec![];
        let mut newer = BTreeMap::new();
        for entry in fs::read_dir(&parent)? {
            let entry = entry?;
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !valid_revision_id(&id) || directory(&entry.path()).is_err() {
                continue;
            }
            let manifest = entry.path().join(MANIFEST);
            if matches!(manifest.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
            {
                skipped.push(id);
                continue;
            }
            match read_manifest(&entry.path(), &id) {
                Ok(manifest) => revisions.push((id, manifest)),
                Err(_) => {
                    if let Some(save) = newer_save(&entry.path(), &id) {
                        newer.insert(id.clone(), save);
                    }
                    damaged.push(id);
                }
            }
        }
        revisions.sort_by(|(left_id, left), (right_id, right)| {
            (left.sequence, left_id).cmp(&(right.sequence, right_id))
        });
        skipped.sort();
        damaged.sort();
        Ok(Self {
            root: root.to_owned(),
            revisions,
            skipped,
            damaged,
            newer,
        })
    }

    /// Revision folders that were left out because they have no manifest.
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }

    /// Revision folders that were left out because their manifest cannot be read, which
    /// includes saves from a newer container format. Nothing is deleted from the show while
    /// one exists.
    pub fn damaged(&self) -> &[String] {
        &self.damaged
    }

    /// What is known about one of the [`Self::damaged`] revisions when a newer container
    /// format wrote it, and `None` for a revision that is damaged or readable.
    pub fn newer(&self, id: &str) -> Option<&NewerSave> {
        self.newer.get(id)
    }

    /// Saved revision IDs, oldest first. The last one is the current saved show.
    pub fn saved(&self) -> impl DoubleEndedIterator<Item = &str> + ExactSizeIterator {
        self.revisions.iter().map(|(id, _)| id.as_str())
    }

    /// The current saved show, if the show has been saved.
    pub fn newest(&self) -> Option<(&str, &Manifest)> {
        self.revisions
            .last()
            .map(|(id, manifest)| (id.as_str(), manifest))
    }

    /// Return the manifest of a revision this show keeps.
    pub fn manifest(&self, id: &str) -> io::Result<&Manifest> {
        self.revisions
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, manifest)| manifest)
            .ok_or_else(|| invalid("unknown revision"))
    }

    /// Read a revision's compressed snapshot and check it against the digest in its manifest. Its
    /// assets are not read, so a missing or damaged track never keeps a show from opening.
    pub fn snapshot(&self, id: &str) -> io::Result<Vec<u8>> {
        let manifest = self.manifest(id)?;
        let folder = self.root.join(REVISIONS).join(id);
        directory(&folder)?;
        let path = folder.join(SNAPSHOT);
        regular(&path)?;
        let bytes = fs::read(path)?;
        if digest(&bytes) != manifest.snapshot_sha256 {
            return Err(invalid("snapshot checksum mismatch"));
        }
        Ok(bytes)
    }

    /// Recover a standalone show folder from a revision. The compressed snapshot is copied
    /// verbatim without invoking the current deserializer, so an older build can open it.
    pub fn recover(&self, id: &str, destination: &Path) -> io::Result<()> {
        let bytes = self.snapshot(id)?;
        self.extract(self.manifest(id)?, destination)?;
        let mut snapshot = File::create_new(destination.join(SNAPSHOT))?;
        snapshot.write_all(&bytes)?;
        snapshot.sync_all()
    }
}

impl ShowStorageWriter {
    /// Hold an existing writer lock during a folder move. A draft that has never been saved
    /// has no lock file. Do not change the folder just to find out whether it is busy.
    pub fn lock_for_move(root: &Path) -> io::Result<Option<File>> {
        directory(root)?;
        match Self::lock(root, false) {
            Ok(lock) => Ok(Some(lock)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Take the show's exclusive lock without waiting for another writer.
    fn lock(root: &Path, create: bool) -> io::Result<File> {
        let path = root.join(LOCK);
        match regular(&path) {
            Err(error) if create && error.kind() == io::ErrorKind::NotFound => {}
            result => result?,
        }
        let lock = File::options()
            .read(true)
            .append(true)
            .create(create)
            .open(path)?;
        lock.try_lock()?;
        Ok(lock)
    }

    /// Take the show's writer lock, then read its current revisions. Creates the show folder and
    /// its parts when they are missing. Fails without waiting when another writer holds the lock.
    pub fn open(root: &Path) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        directory(root)?;
        for name in [ASSETS, REVISIONS] {
            let path = root.join(name);
            if !path.try_exists()? {
                fs::create_dir(&path)?;
            }
            directory(&path)?;
        }
        let lock = Self::lock(root, true)?;
        Ok(Self {
            storage: ShowStorage::open(root)?,
            _lock: lock,
        })
    }

    /// Add a save to the show and return its ID.
    ///
    /// The revision is written to a temporary folder and made durable, then read back and handed
    /// to `check`, which should parse it. Only a revision that passes appears under its final
    /// name. Earlier saves beyond `retention` expire after that, and only while every manifest in
    /// the show is readable. A `retention` of zero keeps all saves.
    pub fn publish(
        &mut self,
        revision: NewRevision<'_>,
        retention: u32,
        check: impl FnOnce(&[u8]) -> io::Result<()>,
    ) -> io::Result<String> {
        check_names(&revision.assets)?;
        for asset in revision.assets.values() {
            self.asset_path(asset)?;
        }
        let sequence = self
            .revisions
            .last()
            .map_or(0, |(_, manifest)| manifest.sequence)
            .checked_add(1)
            .ok_or_else(|| invalid("revision overflow"))?;
        let manifest = Manifest {
            container_version: VERSION,
            showfile_version: revision.showfile_version,
            nightfall_version: revision.nightfall_version.into(),
            timestamp_ms: revision.saved_at_ms.unwrap_or_else(|| {
                jiff::Timestamp::now()
                    .as_millisecond()
                    .try_into()
                    .unwrap_or_default()
            }),
            sequence,
            state_hash: revision.state_hash.into(),
            snapshot_sha256: digest(revision.snapshot),
            snapshot_size: revision.snapshot.len() as u64,
            assets: revision.assets,
            based_on: revision.based_on,
        };
        let bytes = serde_json::to_vec_pretty(&manifest)?;
        let id = revision_id(manifest.timestamp_ms, &bytes)?;

        let parent = self.root.join(REVISIONS);
        directory(&parent)?;
        let folder = tempfile::Builder::new()
            .prefix(".tmp")
            .tempdir_in(&parent)?;
        write_file(&folder.path().join(SNAPSHOT), revision.snapshot)?;
        write_file(&folder.path().join(MANIFEST), &bytes)?;
        sync_directory(folder.path());
        let written = fs::read(folder.path().join(SNAPSHOT))?;
        if digest(&written) != manifest.snapshot_sha256 {
            return Err(invalid("the save did not read back as written"));
        }
        read_manifest(folder.path(), &id)?;
        check(&written)?;
        fs::rename(folder.path(), parent.join(&id))?;
        // The folder has moved, so there is nothing left to clean up under its temporary name.
        let _ = folder.keep();
        sync_directory(&parent);
        self.storage.revisions.push((id.clone(), manifest));

        if retention != 0 && self.damaged.is_empty() {
            // The new save is in place, so a save that cannot be removed must not fail it. It
            // stays listed and the next save tries again.
            let excess = self.revisions.len().saturating_sub(retention as usize + 1);
            let expired: Vec<_> = self.saved().take(excess).map(str::to_owned).collect();
            for expired in expired {
                let folder = self.root.join(REVISIONS).join(&expired);
                if self.remove_revision(&expired).is_ok() || !folder.exists() {
                    self.storage.revisions.retain(|(id, _)| *id != expired);
                }
            }
        }
        Ok(id)
    }

    /// Delete one revision folder. The manifest goes last, so an interrupted removal leaves a
    /// folder that is still listed and removed by the next save.
    fn remove_revision(&self, id: &str) -> io::Result<()> {
        let folder = self.root.join(REVISIONS).join(id);
        directory(&folder)?;
        match fs::remove_file(folder.join(SNAPSHOT)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => fs::remove_dir_all(folder),
        }
    }
}
