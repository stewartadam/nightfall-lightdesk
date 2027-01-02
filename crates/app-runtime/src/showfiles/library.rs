// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Library identity, discovery and publication. A show's root manifest travels with
//! its folder. Revision manifests describe immutable saves and never carry library metadata.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

use nightfall::prelude::*;
use serde::{Deserialize, Serialize};

use super::paths::{
    DEFAULT_SHOWFILE_NAME, SHOWFILE_FOLDER_EXTENSION, SHOWFILE_MANIFEST_FILENAME,
    showfile_name_stem,
};

const LIBRARY: &str = "library.json";
const VERSION: u32 = 1;

/// Derive the only folder name used for a show in a library.
fn folder(id: ShowfileId) -> String {
    format!("{id}.{SHOWFILE_FOLDER_EXTENSION}")
}

/// Mutable library metadata stored above the draft and saved revisions.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct ShowManifest {
    format_version: u32,
    pub id: ShowfileId,
    pub name: String,
}

/// The presence of this file distinguishes an upgraded library from a collection
/// of legacy folders, including shows whose display names happened to be UUIDs.
#[derive(Deserialize, Serialize)]
struct LibraryState {
    format_version: u32,
    default: Option<ShowfileId>,
}

/// Replace one complete JSON document and make the directory change durable.
fn write_json(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    let parent = path.parent().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    sync(parent);
    Ok(())
}

/// Flush directory changes on platforms which permit opening directories.
fn sync(path: &Path) {
    if let Ok(folder) = File::open(path) {
        let _ = folder.sync_all();
    }
}

/// Read metadata without following a symlink or treating an invalid file as absent.
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    match path.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(metadata) if metadata.is_file() && metadata.len() <= 65536 => {}
        _ => {
            return Err(format!(
                "Cannot read library metadata at {}",
                path.display()
            ));
        }
    }
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| format!("Cannot read {}: {error}", path.display()))
}

impl ShowManifest {
    /// Allocate a new identity for a new show or an independent copy.
    fn new(name: String) -> Self {
        Self {
            format_version: VERSION,
            id: ShowfileId::allocate(),
            name,
        }
    }

    /// Reject unsupported metadata before using its name or deriving a destination.
    pub fn read(folder: &Path) -> Result<Option<Self>, String> {
        let Some(show) = read_json::<Self>(&folder.join(SHOWFILE_MANIFEST_FILENAME))? else {
            return Ok(None);
        };
        if show.format_version != VERSION || showfile_name_stem(Some(&show.name))? != show.name {
            return Err(format!("Invalid show identity in {}", folder.display()));
        }
        Ok(Some(show))
    }

    /// Publish the identity before the folder move so a restart can resume it.
    fn write(&self, folder: &Path) -> Result<(), String> {
        write_json(&folder.join(SHOWFILE_MANIFEST_FILENAME), self)
            .map_err(|error| error.to_string())
    }
}

/// Track the source identity in the isolated failover root. A name-only update
/// must not replace the mirror or the draft made after a takeover.
pub(crate) fn record_mirror(id: ShowfileId, name: Option<&str>) -> Result<PathBuf, String> {
    let root = nightfall::failover_data_dir().ok_or("Missing failover directory.")?;
    let path = root.join(folder(id));
    let name = showfile_name_stem(name)?;
    if let Some(existing) = ShowManifest::read(&path)? {
        if existing.id != id {
            return Err("The mirror has a different identity.".into());
        }
        if existing.name == name {
            return Ok(path);
        }
    }
    ShowManifest {
        format_version: VERSION,
        id,
        name,
    }
    .write(&path)?;
    Ok(path)
}

/// A physical folder, including copies which cannot be addressed by ID alone.
pub(super) struct Entry {
    pub show: ShowManifest,
    pub path: PathBuf,
    pub conflict: bool,
    pub can_import: bool,
    pub label: String,
}

/// Distinguish shows with matching names without changing their stored names.
pub(super) fn distinct_label(name: &str, id: ShowfileId, group: &[ShowfileId]) -> String {
    if group.len() < 2 {
        return name.to_owned();
    }
    let digits = id.digits();
    let length = (8..=32)
        .find(|&len| {
            group
                .iter()
                .all(|other| *other == id || !other.digits().starts_with(&digits[..len]))
        })
        .unwrap_or(32);
    format!("{name} ({})", &digits[..length])
}

/// An index held under the library writer lock. Drop it before reading show contents.
pub(super) struct Library {
    root: PathBuf,
    _lock: File,
    pub entries: Vec<Entry>,
    names: HashSet<String>,
    state: LibraryState,
}

impl Library {
    /// Serialize scans and changes across the engine, HTTP workers and other hosts.
    pub fn open(root: &Path) -> Result<Self, String> {
        fs::create_dir_all(root).map_err(|error| error.to_string())?;
        if !root.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            return Err(format!("Invalid library directory {}", root.display()));
        }
        let lock = File::options()
            .create(true)
            .read(true)
            .append(true)
            .open(root.join(".library-lock"))
            .map_err(|error| error.to_string())?;
        lock.lock().map_err(|error| error.to_string())?;
        let state = read_json::<LibraryState>(&root.join(LIBRARY))?;
        let migrate = state.is_none();
        let mut library = Self {
            root: root.to_owned(),
            _lock: lock,
            entries: Vec::new(),
            names: HashSet::new(),
            state: state.unwrap_or(LibraryState {
                format_version: VERSION,
                default: None,
            }),
        };
        if library.state.format_version != VERSION {
            return Err("Unsupported show library version".into());
        }
        library.scan(migrate)?;
        if migrate {
            if let Ok(Some(entry)) = library.lookup(Some(DEFAULT_SHOWFILE_NAME))
                && entry.show.name == DEFAULT_SHOWFILE_NAME
            {
                library.state.default = Some(entry.show.id);
            }
            library.persist()?;
        }
        Ok(library)
    }

    /// Record the completed migration and the default identity separately from the shows.
    fn persist(&self) -> Result<(), String> {
        write_json(&self.root.join(LIBRARY), &self.state).map_err(|error| error.to_string())
    }

    /// Count every identity before repairing any path. Two copies are ambiguous even
    /// when one already occupies the canonical path.
    fn scan(&mut self, migrate: bool) -> Result<(), String> {
        let mut ids = HashMap::new();
        let mut groups = HashMap::<String, Vec<ShowfileId>>::new();
        for item in fs::read_dir(&self.root).map_err(|error| error.to_string())? {
            let item = item.map_err(|error| error.to_string())?;
            let path = item.path();
            if path
                .extension()
                .is_none_or(|ext| ext != SHOWFILE_FOLDER_EXTENSION)
            {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if !item.file_type().map_err(|e| e.to_string())?.is_dir() {
                self.names.insert(stem.to_lowercase());
                continue;
            }
            // A pre-conversion trash entry can hold an exported snapshot whose
            // sidecar describes its contents, not a library identity.
            if !path.join("draft").is_dir()
                && !path.join("revisions").is_dir()
                && super::paths::showfile_snapshot_path_in_dir(&path).is_file()
            {
                self.names.insert(stem.to_lowercase());
                continue;
            }
            let show = match ShowManifest::read(&path)? {
                Some(show) => show,
                None if migrate
                    && (path.join("draft").is_dir() || path.join("revisions").is_dir()) =>
                {
                    let show = ShowManifest::new(showfile_name_stem(Some(stem))?);
                    show.write(&path)?;
                    show
                }
                None => {
                    self.names.insert(stem.to_lowercase());
                    continue;
                }
            };
            *ids.entry(show.id).or_insert(0) += 1;
            let key = show.name.to_lowercase();
            groups.entry(key.clone()).or_default().push(show.id);
            self.names.insert(key);
            self.entries.push(Entry {
                show,
                path,
                conflict: false,
                can_import: false,
                label: String::new(),
            });
        }
        for entry in &mut self.entries {
            let show = &entry.show;
            let target = self.root.join(folder(show.id));
            let duplicate = ids[&show.id] > 1;
            if !duplicate && entry.path != target && vacant(&target)? {
                move_folder(&entry.path, &target)?;
                entry.path = target.clone();
            }
            entry.can_import = duplicate && entry.path != target;
            entry.conflict = duplicate || entry.path != target;
            let group = &groups[&show.name.to_lowercase()];
            entry.label = if entry.conflict {
                format!(
                    "{} ({})",
                    show.name,
                    entry.path.file_name().unwrap().to_string_lossy()
                )
            } else {
                distinct_label(&show.name, show.id, group)
            };
        }
        Ok(())
    }

    /// Resolve a client selection without ever redirecting a stale ID to another show.
    pub fn by_id(&self, id: ShowfileId) -> Result<&Entry, String> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.show.id == id)
            .ok_or_else(|| format!("Show {id} is no longer available."))?;
        if entry.conflict {
            return Err(format!(
                "Repair the conflicting folders for {} before opening it.",
                entry.show.name
            ));
        }
        Ok(entry)
    }

    /// Change only the manifest of the selected folder. After a crash the scan can
    /// finish the move from that manifest, including after importing a duplicate.
    pub fn repair(self, request: &nightfall_showfile::ShowfileRepair) -> Result<(), String> {
        let entry = self
            .entries
            .iter()
            .find(|entry| {
                entry.show.id == request.id
                    && entry.path.file_name().and_then(|s| s.to_str())
                        == Some(request.folder.as_str())
            })
            .ok_or("The selected folder changed. Refresh the show list.")?;
        if nightfall::active_show_data_dir().is_some_and(|path| path.starts_with(&entry.path)) {
            return Err("Open another show before repairing this folder.".into());
        }
        if request.name.trim().is_empty() {
            return Err("Enter a new show name.".into());
        }
        let name = showfile_name_stem(Some(&request.name))?;
        self.check_name(&name)?;
        let mut manifest = entry.show.clone();
        if request.independent_copy {
            if !self
                .entries
                .iter()
                .any(|other| other.show.id == request.id && other.path != entry.path)
            {
                return Err("This folder has no duplicate. Refresh the show list.".into());
            }
            if entry.path == self.root.join(folder(request.id)) {
                return Err(
                    "Select the duplicate folder to import it as an independent copy.".into(),
                );
            }
            manifest.id = ShowfileId::allocate();
        } else {
            self.by_id(request.id)?;
        }
        manifest.name = name;
        let destination = self.root.join(folder(manifest.id));
        if destination != entry.path && !vacant(&destination)? {
            return Err("The destination folder already exists.".into());
        }
        manifest.write(&entry.path)?;
        if destination != entry.path {
            move_folder(&entry.path, &destination)?;
        }
        Ok(())
    }

    /// Reserve names even for shows whose snapshots are unreadable.
    pub fn check_name(&self, name: &str) -> Result<(), String> {
        if self.names.contains(&name.to_lowercase()) {
            return Err(format!(
                "A show named \"{name}\" already exists. Choose a different name."
            ));
        }
        Ok(())
    }

    /// Select a free display name from this scan without another disk traversal per deletion.
    pub fn free_name(&self, name: &str) -> Result<String, String> {
        let stem = showfile_name_stem(Some(name))?;
        if self.check_name(&stem).is_ok() {
            return Ok(stem);
        }
        (2..10_000)
            .map(|number| format!("{stem} ({number})"))
            .find(|candidate| self.check_name(candidate).is_ok())
            .ok_or_else(|| format!("Cannot find a free name for \"{stem}\""))
    }

    /// Resolve a name only while it identifies one usable folder.
    pub fn lookup(&self, name: Option<&str>) -> Result<Option<&Entry>, String> {
        let key = showfile_name_stem(name)?.to_lowercase();
        let mut matches = self.entries.iter().filter(|entry| {
            if name.is_none() {
                self.state.default == Some(entry.show.id)
            } else {
                entry.show.name.to_lowercase() == key
            }
        });
        let entry = matches.next();
        if matches.next().is_some() || entry.is_some_and(|e| e.conflict) {
            return Err(format!(
                "Repair the conflicting folders for {key} before opening the show."
            ));
        }
        Ok(entry)
    }

    /// Install a staged show or restore a deleted one without replacing an existing identity.
    pub fn publish(
        mut self,
        source: &Path,
        name: &str,
        original: Option<ShowfileId>,
    ) -> Result<PathBuf, String> {
        if showfile_name_stem(Some(name))? != name {
            return Err("Invalid show name.".into());
        }
        self.check_name(name)?;
        let mut show = ShowManifest::new(name.to_owned());
        if let Some(id) = original {
            show.id = id;
        }
        let target = self.root.join(folder(show.id));
        if self.entries.iter().any(|entry| entry.show.id == show.id) || !vacant(&target)? {
            return Err("This show identity already exists in the library.".into());
        }
        show.write(source)?;
        if name == DEFAULT_SHOWFILE_NAME && self.lookup(None)?.is_none() {
            self.state.default = Some(show.id);
            self.persist()?;
        }
        move_folder(source, &target)?;
        Ok(target)
    }
}

/// Count dangling links and empty directories as occupied destinations.
fn vacant(path: &Path) -> Result<bool, String> {
    match path.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error.to_string()),
        Ok(_) => Ok(false),
    }
}

/// Move a complete folder under the library lock and flush both directory entries.
fn move_folder(source: &Path, target: &Path) -> Result<(), String> {
    fs::rename(source, target).map_err(|error| {
        format!(
            "Cannot move {} to {}: {error}",
            source.display(),
            target.display()
        )
    })?;
    sync(target.parent().unwrap());
    sync(source.parent().unwrap());
    Ok(())
}

#[cfg(test)]
mod tests;
