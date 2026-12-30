// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! A show folder that keeps its own saves.
//!
//! Each save adds one folder to `revisions/`, named by its save time so that the folders sort in
//! save order. It holds the compressed snapshot and a manifest naming the assets the snapshot
//! uses. An asset is a file the show uses, such as timeline audio or a fixture file. Each asset is
//! stored once per content in `assets/`, named by its SHA-256 digest, so saving a cue edit leaves
//! the audio where it is. Revisions and assets never change.
//!
//! The revision folders are the list of saves. A save is published by renaming a finished
//! temporary folder, so a folder with a manifest is always complete. A revision without a
//! manifest is skipped as if the show did not have it, so a revision folder can be deleted by
//! hand. A revision whose manifest cannot be read is reported as damaged and nothing is deleted
//! while one exists.
//!
//! [`ShowStorage`] reads a show without locking it, because published objects never change.
//! [`ShowStorageWriter`] holds the show's writer lock for as long as it lives.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Write},
    ops::Deref,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

#[cfg(feature = "engine")]
mod engine;
#[cfg(feature = "engine")]
pub use engine::{EncodedSnapshot, missing_assets};

/// Container format written by this build, separate from the showfile schema version.
pub const VERSION: u32 = 2;
/// Folder of assets, named by original name and digest.
pub const ASSETS: &str = "assets";
/// Folder of revisions, each a folder named by save time and digest.
pub const REVISIONS: &str = "revisions";
/// Compressed snapshot inside a revision folder.
pub const SNAPSHOT: &str = "showfile.json.gz";
/// File inside a revision folder that describes the revision.
pub const MANIFEST: &str = "manifest.json";
/// Length of the digest prefix that ends a revision ID.
const DIGEST_PREFIX_LEN: usize = 8;
/// Empty file that carries the writer lock.
const LOCK: &str = ".writer";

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

/// What a new save consists of.
pub struct NewRevision<'a> {
    /// Compressed snapshot to store.
    pub snapshot: &'a [u8],
    /// Showfile schema version of the snapshot.
    pub showfile_version: u32,
    /// Nightfall version that is saving.
    pub nightfall_version: &'a str,
    /// Label of the show state the snapshot holds.
    pub state_hash: &'a str,
    /// Stored assets the snapshot uses.
    pub assets: Assets,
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
struct ManifestVersion {
    container_version: u32,
    #[serde(flatten)]
    save: NewerSave,
}

/// Read access to a show's revisions as they were when it was opened.
pub struct ShowStorage {
    root: PathBuf,
    /// Readable revisions, oldest first.
    revisions: Vec<(String, Manifest)>,
    skipped: Vec<String>,
    damaged: Vec<String>,
    /// The revisions in `damaged` that a newer container format wrote.
    newer: BTreeMap<String, NewerSave>,
}

/// Exclusive write access to a show's revisions.
pub struct ShowStorageWriter {
    storage: ShowStorage,
    _lock: File,
}

impl Deref for ShowStorageWriter {
    type Target = ShowStorage;

    /// Lets a writer read the revisions it is changing.
    fn deref(&self) -> &ShowStorage {
        &self.storage
    }
}

/// Build the error for contents that do not match the container format.
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Return the object ID of a byte slice.
fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Format a digest as the lowercase hexadecimal used for object names.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Hash a stream in bounded memory while copying it to `output`.
fn fingerprint(mut input: impl Read, mut output: impl Write) -> io::Result<String> {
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
fn valid_digest(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// Accept only one plain file or folder name, which can never lead outside its folder and is
/// never a file the writer keeps for itself.
fn valid_asset_component(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with('.')
        && !part.contains(['/', '\\', ':', '\0'])
        && Path::new(part).file_name().and_then(|name| name.to_str()) == Some(part)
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
const ASSET_FOLDERS: [(&str, &str); 3] = [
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
fn asset_base_name(name: &str, sha256: &str) -> String {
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

/// Name a revision after its save time in UTC and the digest of its manifest, for example
/// `20261224T100947Z-24f06e24`.
fn revision_id(timestamp_ms: u64, manifest: &[u8]) -> io::Result<String> {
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

/// Require a directory that is not a symbolic link.
fn directory(path: &Path) -> io::Result<()> {
    if !path.symlink_metadata()?.is_dir() {
        return Err(invalid("expected a real directory"));
    }
    Ok(())
}

/// Require a file that is not a symbolic link.
fn regular(path: &Path) -> io::Result<()> {
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid("expected a regular file"));
    }
    Ok(())
}

/// Reject asset names that could lead outside the folder they are extracted into, and stored
/// names that could lead outside the assets folder.
fn check_names(assets: &Assets) -> io::Result<()> {
    if assets.keys().any(|name| {
        name.contains(['\\', ':', '\0'])
            || name.split('/').any(|part| matches!(part, "" | "." | ".."))
    }) {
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

/// Make the entries of a directory durable. Platforms that cannot open a directory skip this.
fn sync_directory(path: &Path) {
    if let Ok(directory) = File::open(path) {
        let _ = directory.sync_all();
    }
}

/// Make a finished temporary file durable, then move it to its final name.
fn publish_file(mut file: NamedTempFile, path: &Path) -> io::Result<()> {
    file.flush()?;
    file.as_file().sync_all()?;
    file.into_temp_path().persist(path).map_err(|e| e.error)
}

/// Delete the stored file at `path`, which manifests call `file`, unless `pinned` names it.
fn remove_unused_asset(path: &Path, file: &str, pinned: &BTreeSet<String>) -> io::Result<()> {
    if !pinned.contains(file) && regular(path).is_ok() {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Write a file so that readers see either nothing or the complete contents.
fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temp = NamedTempFile::new_in(path.parent().unwrap())?;
    temp.write_all(bytes)?;
    publish_file(temp, path)
}

/// Return what an unreadable manifest says about its save when a newer container format wrote
/// it. The manifest must still match the checksum in the folder name, so a damaged file is not
/// mistaken for a newer one.
fn newer_save(folder: &Path, id: &str) -> Option<NewerSave> {
    let bytes = fs::read(folder.join(MANIFEST)).ok()?;
    if !id.ends_with(&digest(&bytes)[..DIGEST_PREFIX_LEN]) {
        return None;
    }
    let manifest: ManifestVersion = serde_json::from_slice(&bytes).ok()?;
    (manifest.container_version > VERSION).then_some(manifest.save)
}

/// Read and check the manifest of one revision folder.
fn read_manifest(folder: &Path, id: &str) -> io::Result<Manifest> {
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

    /// Resolve a stored asset that is present, without checking its contents.
    pub fn asset_path(&self, asset: &Asset) -> io::Result<PathBuf> {
        if !valid_asset_file(&asset.file) {
            return Err(invalid("invalid stored asset"));
        }
        let parent = self.root.join(ASSETS);
        directory(&parent)?;
        let path = parent.join(&asset.file);
        let folder = path.parent().unwrap_or(&parent);
        if folder != parent {
            directory(folder)?;
        }
        regular(&path)?;
        Ok(path)
    }

    /// Read a whole stored asset and check it against its digest.
    pub fn verify_asset(&self, asset: &Asset) -> io::Result<()> {
        if file_digest(&self.asset_path(asset)?)? != asset.sha256 {
            return Err(invalid("asset checksum mismatch"));
        }
        Ok(())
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
            let source = File::open(self.asset_path(asset)?)?;
            let path = destination.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            if fingerprint(source, File::create_new(path)?)? != asset.sha256 {
                return Err(invalid("asset checksum mismatch"));
            }
        }
        Ok(())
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
        let path = root.join(LOCK);
        if path.try_exists()? {
            regular(&path)?;
        }
        let lock = File::options()
            .read(true)
            .append(true)
            .create(true)
            .open(path)?;
        lock.try_lock()?;
        Ok(Self {
            storage: ShowStorage::open(root)?,
            _lock: lock,
        })
    }

    /// Store a stream as the asset the show calls `name`, and return where it is kept.
    pub fn import(&mut self, name: &str, input: impl Read) -> io::Result<Asset> {
        let parent = self.root.join(ASSETS);
        directory(&parent)?;
        let mut file = NamedTempFile::new_in(&parent)?;
        let sha256 = fingerprint(input, &mut file)?;
        let asset = Asset {
            file: asset_file_name(name, &sha256),
            sha256,
        };
        if self.verify_asset(&asset).is_err() {
            let path = parent.join(&asset.file);
            let folder = path.parent().unwrap_or(&parent);
            if folder != parent {
                // A link in place of the folder would lead the file out of the show.
                match fs::create_dir(folder) {
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        directory(folder)?;
                    }
                    result => result?,
                }
            }
            publish_file(file, &path)?;
            sync_directory(folder);
            sync_directory(&parent);
        }
        Ok(asset)
    }

    /// Store a file as the asset the show calls `name`, writing nothing when the show
    /// already holds its contents under that name.
    pub fn intern_file(&mut self, name: &str, path: &Path) -> io::Result<Asset> {
        regular(path)?;
        let sha256 = file_digest(path)?;
        let asset = Asset {
            file: asset_file_name(name, &sha256),
            sha256,
        };
        if self.verify_asset(&asset).is_ok() {
            return Ok(asset);
        }
        self.import(name, File::open(path)?)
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
        let parent = self.root.join(ASSETS);
        directory(&parent)?;
        for item in fs::read_dir(parent)? {
            let item = item?;
            let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if directory(&item.path()).is_err() {
                remove_unused_asset(&item.path(), &name, &pinned)?;
                continue;
            }
            for stored in fs::read_dir(item.path())? {
                let stored = stored?;
                if let Some(file) = stored.file_name().to_str() {
                    remove_unused_asset(&stored.path(), &format!("{name}/{file}"), &pinned)?;
                }
            }
            // Fails while the folder still holds files, which is when it has to stay.
            let _ = fs::remove_dir(item.path());
        }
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
