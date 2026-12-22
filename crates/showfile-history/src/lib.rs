// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

// SPDX-License-Identifier: MPL-2.0

//! Self-contained show history. One writer owns the show, including asset import
//! and collection. Only the small index is replaced during publication.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

#[cfg(feature = "engine")]
mod engine;
#[cfg(feature = "engine")]
pub use engine::EncodedSnapshot;

const VERSION: u32 = 1;
const INDEX: &str = "history.json";
const ASSETS: &str = "assets";
const REVISIONS: &str = "revisions";
const SNAPSHOTS: &str = "snapshots";

/// Portable show-relative filenames mapped to immutable SHA-256 object IDs.
pub type Assets = BTreeMap<String, String>;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub container_version: u32,
    pub showfile_version: u32,
    pub nightfall_version: String,
    pub timestamp_ms: u64,
    pub sequence: u64,
    pub snapshot_sha256: String,
    pub assets: Assets,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    container_version: u32,
    sequence: u64,
    saved: Vec<String>,
    draft: Option<String>,
}

impl Index {
    fn ids(&self) -> impl Iterator<Item = &String> {
        self.saved.iter().chain(&self.draft)
    }
}

pub struct History {
    root: PathBuf,
    index: Index,
    #[cfg(not(target_arch = "wasm32"))]
    _lock: File,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Hash a stream in bounded memory, optionally copying it into a new object.
pub fn fingerprint(mut input: impl Read, mut output: impl Write) -> io::Result<String> {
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

fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn directory(path: &Path) -> io::Result<()> {
    if !path.symlink_metadata()?.is_dir() {
        return Err(invalid("expected a real directory"));
    }
    Ok(())
}

fn regular(path: &Path) -> io::Result<()> {
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid("expected a regular file"));
    }
    Ok(())
}

/// Synchronize the completed temporary file before replacing its destination.
fn publish(mut file: NamedTempFile, path: &Path) -> io::Result<()> {
    file.flush()?;
    #[cfg(not(all(target_os = "wasi", target_env = "p3")))]
    file.as_file().sync_all()?;
    let temp = file.into_temp_path();
    // The P3 host waits for stream EOF at sync. Dropping the writer sends EOF,
    // then reopening waits for OPFS close without starting another write stream.
    #[cfg(all(target_os = "wasi", target_env = "p3"))]
    File::options().write(true).open(&temp)?.sync_all()?;
    temp.persist(path).map_err(|e| e.error)
}

fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temp = NamedTempFile::new_in(path.parent().unwrap())?;
    temp.write_all(bytes)?;
    publish(temp, path)
}

impl History {
    /// Reserve a new show. Never initialize over a damaged or existing show.
    pub fn create(root: &Path) -> io::Result<Self> {
        fs::create_dir(root)?;
        for name in [ASSETS, SNAPSHOTS, REVISIONS] {
            fs::create_dir(root.join(name))?;
        }
        let index = Index {
            container_version: VERSION,
            sequence: 0,
            saved: vec![],
            draft: None,
        };
        write_file(&root.join(INDEX), &serde_json::to_vec(&index)?)?;
        Self::open(root)
    }

    /// Browser hosts must guarantee an exclusive writer for the session.
    pub fn open(root: &Path) -> io::Result<Self> {
        directory(root)?;
        #[cfg(not(target_arch = "wasm32"))]
        let lock = {
            let path = root.join(".writer");
            if path.try_exists()? {
                regular(&path)?;
            }
            let file = File::options()
                .read(true)
                .append(true)
                .create(true)
                .open(path)?;
            file.try_lock()?;
            file
        };
        let path = root.join(INDEX);
        regular(&path)?;
        let index: Index = serde_json::from_reader(File::open(path)?)?;
        if index.container_version != VERSION || !index.ids().all(|id| valid_id(id)) {
            return Err(invalid("unsupported or invalid history index"));
        }
        Ok(Self {
            root: root.to_owned(),
            index,
            #[cfg(not(target_arch = "wasm32"))]
            _lock: lock,
        })
    }

    pub fn saved(&self) -> &[String] {
        &self.index.saved
    }
    pub fn draft(&self) -> Option<&str> {
        self.index.draft.as_deref()
    }

    fn path(&self, kind: &str, id: &str) -> io::Result<PathBuf> {
        if !valid_id(id) {
            return Err(invalid("invalid object identifier"));
        }
        let parent = self.root.join(kind);
        directory(&parent)?;
        Ok(parent.join(id))
    }

    fn read(&self, kind: &str, id: &str) -> io::Result<Vec<u8>> {
        let path = self.path(kind, id)?;
        regular(&path)?;
        let bytes = fs::read(path)?;
        if digest(&bytes) != id {
            return Err(invalid("object checksum mismatch"));
        }
        Ok(bytes)
    }

    fn put(&self, kind: &str, bytes: &[u8]) -> io::Result<String> {
        let id = digest(bytes);
        let path = self.path(kind, &id)?;
        if path.try_exists()? {
            self.read(kind, &id)?;
        } else {
            write_file(&path, bytes)?;
        }
        Ok(id)
    }

    /// Called only for imports and replacements. Saving a cue reuses the returned ID.
    pub fn import(&mut self, mut input: impl Read) -> io::Result<String> {
        let parent = self.root.join(ASSETS);
        directory(&parent)?;
        let mut file = NamedTempFile::new_in(&parent)?;
        let id = fingerprint(&mut input, &mut file)?;
        let path = parent.join(&id);
        if path.try_exists()? {
            self.verify_asset(&id)?;
        } else {
            publish(file, &path)?;
        }
        Ok(id)
    }

    pub fn asset(&self, id: &str) -> io::Result<File> {
        let path = self.path(ASSETS, id)?;
        regular(&path)?;
        File::open(path)
    }

    /// Reuse a previously imported file without creating even a temporary copy.
    pub fn intern_file(&mut self, path: &Path) -> io::Result<String> {
        regular(path)?;
        let id = fingerprint(File::open(path)?, io::sink())?;
        let target = self.path(ASSETS, &id)?;
        if target.try_exists()? {
            self.verify_asset(&id)?;
            return Ok(id);
        }
        self.import(File::open(path)?)
    }

    /// Expand only a selected snapshot's media into a fresh staging directory.
    pub fn extract(&self, manifest: &Manifest, destination: &Path) -> io::Result<()> {
        self.check_assets(&manifest.assets)?;
        fs::create_dir(destination)?;
        for (name, id) in &manifest.assets {
            let path = destination.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            let out = File::create_new(path)?;
            if fingerprint(self.asset(id)?, out)? != *id {
                return Err(invalid("asset checksum mismatch"));
            }
        }
        Ok(())
    }

    fn verify_asset(&self, id: &str) -> io::Result<()> {
        if fingerprint(self.asset(id)?, io::sink())? != id {
            return Err(invalid("asset checksum mismatch"));
        }
        Ok(())
    }

    fn check_assets(&self, assets: &Assets) -> io::Result<()> {
        for (name, id) in assets {
            if name.contains(['\\', ':', '\0'])
                || name.split('/').any(|p| matches!(p, "" | "." | ".."))
            {
                return Err(invalid("unsafe asset name"));
            }
            regular(&self.path(ASSETS, id)?)?;
        }
        Ok(())
    }

    pub fn manifest(&self, id: &str) -> io::Result<Manifest> {
        if !self.index.ids().any(|key| key == id) {
            return Err(invalid("unknown revision"));
        }
        let manifest: Manifest = serde_json::from_slice(&self.read(REVISIONS, id)?)?;
        if manifest.container_version != VERSION {
            return Err(invalid("unsupported revision format"));
        }
        Ok(manifest)
    }

    /// Verify original bytes before a migration or raw export.
    pub fn load(&self, id: &str) -> io::Result<(Manifest, Vec<u8>)> {
        let manifest = self.manifest(id)?;
        self.check_assets(&manifest.assets)?;
        for asset in manifest.assets.values() {
            self.verify_asset(asset)?;
        }
        let snapshot = self.read(SNAPSHOTS, &manifest.snapshot_sha256)?;
        Ok((manifest, snapshot))
    }

    fn commit(&mut self, index: Index) -> io::Result<()> {
        write_file(&self.root.join(INDEX), &serde_json::to_vec(&index)?)?;
        self.index = index;
        Ok(())
    }

    /// Stage a complete working state without changing the saved revision.
    pub fn stage(
        &mut self,
        snapshot: &[u8],
        schema: u32,
        app: &str,
        assets: Assets,
    ) -> io::Result<String> {
        self.check_assets(&assets)?;
        let mut next = self.index.clone();
        next.sequence = next
            .sequence
            .checked_add(1)
            .ok_or_else(|| invalid("revision overflow"))?;
        let manifest = Manifest {
            container_version: VERSION,
            showfile_version: schema,
            nightfall_version: app.into(),
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            sequence: next.sequence,
            snapshot_sha256: self.put(SNAPSHOTS, snapshot)?,
            assets,
        };
        let id = self.put(REVISIONS, &serde_json::to_vec(&manifest)?)?;
        next.draft = Some(id.clone());
        self.commit(next)?;
        Ok(id)
    }

    /// Retention counts previous saves. Zero preserves unlimited history.
    pub fn save(&mut self, retention: u32) -> io::Result<()> {
        // A damaged or unsupported retained manifest must not disappear just
        // because this save would otherwise age it out of the index.
        for id in self.saved() {
            self.manifest(id)?;
        }
        let mut next = self.index.clone();
        let id = next
            .draft
            .take()
            .ok_or_else(|| invalid("no working draft"))?;
        let manifest = self.manifest(&id)?;
        self.check_assets(&manifest.assets)?;
        self.read(SNAPSHOTS, &manifest.snapshot_sha256)?;
        next.saved.push(id);
        if retention != 0 {
            let excess = next
                .saved
                .len()
                .saturating_sub(retention as usize)
                .saturating_sub(1);
            next.saved.drain(..excess);
        }
        self.commit(next)
    }

    /// Recover a standalone show for an older Nightfall build. The compressed
    /// snapshot is copied verbatim without invoking the current deserializer.
    pub fn recover(&self, id: &str, destination: &Path) -> io::Result<()> {
        let (manifest, bytes) = self.load(id)?;
        self.extract(&manifest, destination)?;
        let mut snapshot = File::create_new(destination.join("showfile.json.gz"))?;
        snapshot.write_all(&bytes)?;
        snapshot.sync_all()
    }

    /// Export one revision into an independent container, including unsupported schemas.
    pub fn export(&self, id: &str, destination: &Path) -> io::Result<()> {
        let (manifest, bytes) = self.load(id)?;
        let mut target = Self::create(destination)?;
        for asset in manifest.assets.values().collect::<BTreeSet<_>>() {
            if target.import(self.asset(asset)?)? != *asset {
                return Err(invalid("asset changed during export"));
            }
        }
        target.put(SNAPSHOTS, &bytes)?;
        target.put(REVISIONS, &self.read(REVISIONS, id)?)?;
        write_file(&destination.join("showfile.json.gz"), &bytes)?;
        target.commit(Index {
            container_version: VERSION,
            sequence: manifest.sequence,
            saved: vec![id.into()],
            draft: None,
        })
    }

    /// Supply all live undo and pending import IDs. Scan every root before deleting anything.
    pub fn collect(&mut self, mut pinned: BTreeSet<String>) -> io::Result<()> {
        let mut snapshots = BTreeSet::new();
        let revisions: BTreeSet<_> = self.index.ids().cloned().collect();
        for id in &revisions {
            let manifest = self.manifest(id)?;
            self.check_assets(&manifest.assets)?;
            regular(&self.path(SNAPSHOTS, &manifest.snapshot_sha256)?)?;
            snapshots.insert(manifest.snapshot_sha256);
            pinned.extend(manifest.assets.into_values());
        }
        let mut garbage = vec![];
        for (kind, keep) in [
            (REVISIONS, revisions),
            (SNAPSHOTS, snapshots),
            (ASSETS, pinned),
        ] {
            let parent = self.root.join(kind);
            directory(&parent)?;
            for item in fs::read_dir(parent)? {
                let item = item?;
                let name = item.file_name();
                let Some(id) = name.to_str() else { continue };
                if valid_id(id) && !keep.contains(id) && item.file_type()?.is_file() {
                    garbage.push(item.path());
                }
            }
        }
        for path in garbage {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}
