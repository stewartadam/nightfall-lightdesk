// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The files of one show folder, by logical name.

use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use nightfall::prelude::*;
use nightfall_showfile_storage::{
    ASSETS_KEY, Asset, AssetStore, Assets, DRAFT_DIR, LockedStore, MANIFEST, PreparedDraft, Staged,
    check_names, read_folder_manifest, storable_name, update_folder_manifest,
};

/// Files of a show folder that hold the show's data and are not among its assets.
const SHOW_DATA_FILES: [&str; 5] = [
    "showfile.json",
    "showfile.json.gz",
    MANIFEST,
    "showfile-manifest.json",
    "metadata.json",
];

/// Collect the names of the files that a show folder holds under their own names, sorted.
///
/// Show data, the manifest and unfinished temporary files are left out. Symbolic links are
/// skipped with a warning, as they are in exports.
pub fn loose_files(folder: &Path) -> io::Result<Vec<String>> {
    /// Add the files of `directory`, a folder somewhere below `folder`.
    fn collect(folder: &Path, directory: &Path, names: &mut Vec<String>) -> io::Result<()> {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                collect(folder, &path, names)?;
                continue;
            }
            if !kind.is_file() {
                tracing::warn!("Left {} out of the show's files", path.display());
                continue;
            }
            let name = path
                .strip_prefix(folder)
                .ok()
                .and_then(Path::to_str)
                .ok_or_else(|| {
                    io::Error::other(format!("Invalid show file name {}", path.display()))
                })?
                .replace(std::path::MAIN_SEPARATOR, "/");
            if !SHOW_DATA_FILES.contains(&name.as_str())
                && !entry.file_name().to_string_lossy().starts_with(".tmp")
            {
                names.push(name);
            }
        }
        Ok(())
    }
    let mut names = vec![];
    collect(folder, folder, &mut names)?;
    names.sort();
    Ok(names)
}

/// Return whether a name stays inside the folder it is looked up in.
fn stays_inside(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('\\')
        && Path::new(name)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// Build the error for a name that no show file can have.
fn invalid_name(name: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("invalid show file name: {name}"),
    )
}

/// An upload bound to the show that was open when the request arrived.
pub struct AssetUpload(ShowMountToken);

impl AssetUpload {
    /// Capture the current show before awaiting the request body or decoding the file.
    pub fn begin() -> Self {
        Self(ShowMountToken::current())
    }

    /// Reject the upload if the show closed or changed. Otherwise keep the show
    /// mounted while the callback writes its assets, including the manifest entry.
    pub fn with_assets<T>(self, write: impl FnOnce(&ShowAssets) -> io::Result<T>) -> io::Result<T> {
        self.0.with_draft_dir(|path| write(&ShowAssets::at(path)))
    }
}

/// The files of one show, by the names the show uses.
///
/// This is only an address: it reads the folder each time, so clones never go stale. A file that
/// someone put into a draft folder by hand is found too, and wins over a stored file with the
/// same name until [`AssetWriter::store_loose_files`] stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShowAssets {
    /// Working draft or plain show folder.
    folder: PathBuf,
    /// Where a draft's files are stored. A plain show folder holds its files itself.
    store: Option<AssetStore>,
}

impl ShowAssets {
    /// Return the files of the show at `folder`, which is a show's working draft or a plain show
    /// folder.
    pub fn at(folder: &Path) -> Self {
        let show = folder.parent().filter(|_| folder.ends_with(DRAFT_DIR));
        Self {
            folder: folder.to_owned(),
            store: show.map(AssetStore::new),
        }
    }

    /// Return the files of a draft that is prepared at `folder` before it becomes the working
    /// draft of the show folder `show`. Both must be on the same disk.
    pub fn preparing(folder: &Path, show: &Path) -> Self {
        Self {
            folder: folder.to_owned(),
            store: Some(AssetStore::new(show)),
        }
    }

    /// Copy the files from this draft or standalone show to the show that owns
    /// `draft`. The destination keeps its files even if the original show is deleted.
    /// The caller writes the show data separately so it can include unsaved edits.
    ///
    /// If the source folder doesn't exist, the draft starts with no files. If a
    /// file's name can't be stored, keep the file at its original relative path
    /// in the draft so the next save can tell the operator which file it left out.
    pub fn copy_to_show(&self, draft: &PreparedDraft) -> io::Result<Self> {
        let folder = draft.staging_dir();
        fs::create_dir(&folder)?;
        let destination = Self::preparing(&folder, draft.asset_store_root());
        if !self.folder.try_exists()? {
            return Ok(destination);
        }
        let left_out = destination.change(|writer| writer.add_all(self))?;
        if !left_out.is_empty() {
            let mut unstorable = loose_files(&self.folder)?;
            unstorable.retain(|name| !storable_name(name));
            for name in &unstorable {
                let target = folder.join(name);
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(self.folder.join(name), target)?;
            }
            for file in left_out {
                if !unstorable.iter().any(|name| file.starts_with(name)) {
                    tracing::warn!("Copied the show without {file}");
                }
            }
        }
        Ok(destination)
    }

    /// Return the files of the show that is open.
    pub fn open_show() -> io::Result<Self> {
        nightfall::active_show_data_dir()
            .map(|folder| Self::at(&folder))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "could not determine active show data directory",
                )
            })
    }

    /// Read the list of stored files from the draft's manifest. A broken list is an error, so that a save never
    /// drops files silently. A plain show folder has no list.
    pub fn stored(&self) -> io::Result<Assets> {
        if self.store.is_none() {
            return Ok(Assets::new());
        }
        let Some(list) = read_folder_manifest(&self.folder)?.remove(ASSETS_KEY) else {
            return Ok(Assets::new());
        };
        let stored = serde_json::from_value(list)?;
        check_names(&stored)?;
        Ok(stored)
    }

    /// Return the file in the folder itself that has this name, if there is one. A link that
    /// leads out of the folder is an error.
    fn loose(&self, name: &str) -> io::Result<Option<PathBuf>> {
        let path = self.folder.join(name);
        if !path.is_file() {
            return Ok(None);
        }
        if !path
            .canonicalize()?
            .starts_with(self.folder.canonicalize()?)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{name} leads out of the show folder"),
            ));
        }
        Ok(Some(path))
    }

    /// Return where to read the file called `name`.
    ///
    /// Look the file up again each time it is opened instead of keeping the path, because the
    /// name can get other contents. The error is of kind `NotFound` when the show has no such
    /// file, and `InvalidInput` when no show can have it.
    pub fn path(&self, name: &str) -> io::Result<PathBuf> {
        if !stays_inside(name) {
            return Err(invalid_name(name));
        }
        let missing = || {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("the show has no file {name}"),
            )
        };
        if let Some(path) = self.loose(name)? {
            return Ok(path);
        }
        match (&self.store, self.stored()?.get(name)) {
            (Some(store), Some(asset)) => store.path(asset),
            _ => Err(missing()),
        }
    }

    /// Return whether the show has a readable file called `name`.
    pub fn contains(&self, name: &str) -> bool {
        self.path(name).is_ok()
    }

    /// List the names of the show's files, sorted. Files whose contents are gone are left out.
    pub fn names(&self) -> io::Result<Vec<String>> {
        let mut names: BTreeSet<String> = match loose_files(&self.folder) {
            Ok(names) => names.into_iter().collect(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeSet::new(),
            Err(error) => return Err(error),
        };
        if let Some(store) = &self.store {
            names.extend(
                self.stored()?
                    .into_iter()
                    .filter(|(_, asset)| store.path(asset).is_ok())
                    .map(|(name, _)| name),
            );
        }
        Ok(names.into_iter().collect())
    }

    /// List the names, without the folder, of the files directly inside one folder of the show,
    /// sorted.
    pub fn list(&self, folder: &str) -> io::Result<Vec<String>> {
        let mut files = BTreeSet::new();
        match fs::read_dir(self.folder.join(folder)) {
            Ok(entries) => {
                for entry in entries {
                    if let Ok(file) = entry?.file_name().into_string() {
                        files.insert(file);
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        files.extend(
            self.stored()?
                .keys()
                .filter_map(|name| name.strip_prefix(folder)?.strip_prefix('/'))
                .map(str::to_owned),
        );
        files.retain(|file| !file.contains('/') && self.contains(&format!("{folder}/{file}")));
        Ok(files.into_iter().collect())
    }

    /// Add a file to the show, or replace the one that has this name.
    ///
    /// Waits for a save that is running. The contents are written before that, so a long upload
    /// never holds up a save.
    pub fn add(&self, name: &str, input: impl Read) -> io::Result<()> {
        if !storable_name(name) {
            return Err(invalid_name(name));
        }
        fs::create_dir_all(&self.folder)?;
        let staged = Staged::write(&self.folder, input)?;
        self.change(|writer| writer.place(name, staged, false))
    }

    /// Remove a file from the show and return whether the show had it. Earlier saves keep it.
    pub fn remove(&self, name: &str) -> io::Result<bool> {
        self.change(|writer| Ok(writer.remove(name)))
    }

    /// Make several changes at once, after waiting for a save that is running.
    ///
    /// Nothing changes for readers until `edit` returns, and nothing does when it fails. `edit`
    /// must not call [`Self::add`], [`Self::remove`] or [`Self::change`], which would wait for
    /// themselves.
    pub fn change<T>(
        &self,
        edit: impl FnOnce(&mut AssetWriter<'_>) -> io::Result<T>,
    ) -> io::Result<T> {
        fs::create_dir_all(&self.folder)?;
        let store = self.store.as_ref().map(AssetStore::lock).transpose()?;
        let before = self.stored()?;
        let mut writer = AssetWriter {
            assets: self,
            store,
            stored: before.clone(),
            staged: vec![],
            obsolete: vec![],
        };
        let result = edit(&mut writer)?;
        if writer.stored != before {
            let list = serde_json::to_value(&writer.stored)?;
            update_folder_manifest(&self.folder, |fields| {
                if writer.stored.is_empty() {
                    fields.remove(ASSETS_KEY);
                } else {
                    fields.insert(ASSETS_KEY.to_owned(), list);
                }
            })?;
        }
        for name in &writer.obsolete {
            self.remove_loose(name)?;
        }
        for (name, staged) in writer.staged {
            staged.persist(&self.folder.join(name))?;
        }
        Ok(result)
    }

    /// Delete a file from the folder itself, along with the folders that end up empty.
    fn remove_loose(&self, name: &str) -> io::Result<()> {
        let path = self.folder.join(name);
        match fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        for folder in path.ancestors().skip(1) {
            if folder == self.folder || fs::remove_dir(folder).is_err() {
                break;
            }
        }
        Ok(())
    }
}

/// Changes to a show's files that take effect together. See [`ShowAssets::change`].
pub struct AssetWriter<'a> {
    assets: &'a ShowAssets,
    /// The store of a draft. A plain show folder has none.
    store: Option<LockedStore>,
    /// The draft's list as it will be.
    stored: Assets,
    /// New files of a plain show folder.
    staged: Vec<(String, Staged)>,
    /// Files in the folder itself that a stored file replaces, or that were removed.
    obsolete: Vec<String>,
}

impl AssetWriter<'_> {
    /// Return whether the show has a readable file called `name`.
    pub fn contains(&self, name: &str) -> bool {
        if self.staged.iter().any(|(staged, _)| staged == name) {
            return true;
        }
        if !self.obsolete.iter().any(|obsolete| obsolete == name)
            && matches!(self.assets.loose(name), Ok(Some(_)))
        {
            return true;
        }
        match (&self.store, self.stored.get(name)) {
            (Some(store), Some(asset)) => store.path(asset).is_ok(),
            _ => false,
        }
    }

    /// Add a copy of the file at `source`, or replace the file that has this name.
    pub fn add_file(&mut self, name: &str, source: &Path) -> io::Result<()> {
        self.copy(name, source, false)
    }

    /// Add a copy of a file from a shared library, which later saves leave out once the show stops
    /// using it.
    pub fn add_library_copy(&mut self, name: &str, source: &Path) -> io::Result<()> {
        self.copy(name, source, true)
    }

    /// Add every file of another show under the same name.
    ///
    /// Files that are gone or whose name cannot be stored are left out, so the rest of the show
    /// still arrives. The same goes for the stored files of a draft whose manifest cannot be
    /// read. Returns a message about each problem.
    pub fn add_all(&mut self, other: &ShowAssets) -> io::Result<Vec<String>> {
        let mut left_out = vec![];
        let stored = other.stored().unwrap_or_else(|error| {
            left_out.push(format!(
                "its stored files: cannot read the manifest: {error}"
            ));
            Assets::new()
        });
        let mut names: BTreeSet<String> = loose_files(&other.folder)?.into_iter().collect();
        names.extend(stored.keys().cloned());
        for name in names {
            match other.path(&name) {
                Ok(source) if storable_name(&name) => {
                    let library_copy = stored.get(&name).is_some_and(|asset| asset.library_copy);
                    self.copy(&name, &source, library_copy)?;
                }
                Ok(_) => left_out.push(format!("{name}: this name cannot be stored")),
                Err(error) => left_out.push(format!("{name}: {error}")),
            }
        }
        Ok(left_out)
    }

    /// Make the show use a file that its store already holds, such as one from an earlier save.
    pub fn use_stored(&mut self, name: &str, asset: &Asset) -> io::Result<()> {
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| io::Error::other("a plain show folder has no stored files"))?;
        store.path(asset)?;
        self.stored.insert(name.to_owned(), asset.clone());
        self.obsolete.push(name.to_owned());
        Ok(())
    }

    /// Remove a file from the show and return whether the show had it. The contents stay in the
    /// store while a save uses them.
    pub fn remove(&mut self, name: &str) -> bool {
        let had = self.contains(name);
        self.staged.retain(|(staged, _)| staged != name);
        self.stored.remove(name);
        if stays_inside(name) {
            self.obsolete.push(name.to_owned());
        }
        had
    }

    /// Keep only the stored files that `keep` accepts.
    pub fn retain_stored(&mut self, mut keep: impl FnMut(&str, &Asset) -> bool) {
        self.stored.retain(|name, asset| keep(name, asset));
    }

    /// Move files that are in the draft folder itself, such as ones put there by hand, into the
    /// store. A file whose name cannot be stored stays where it is.
    ///
    /// Returns the names of the files that stay, so the caller can tell the user.
    pub fn store_loose_files(&mut self) -> io::Result<Vec<String>> {
        let mut left_out = vec![];
        if self.store.is_none() {
            return Ok(left_out);
        }
        for name in loose_files(&self.assets.folder)? {
            if storable_name(&name) {
                self.store_loose_file(&name)?;
            } else {
                tracing::warn!("Left {name} out of the saved show: its name cannot be stored");
                left_out.push(name);
            }
        }
        Ok(left_out)
    }

    /// Move one listed file of the draft folder into the store. A file that someone deleted since
    /// it was listed is skipped, while one that exists and cannot be read is an error.
    fn store_loose_file(&mut self, name: &str) -> io::Result<()> {
        let path = self.assets.folder.join(name);
        match self.copy(name, &path, false) {
            Err(_) if path.try_exists().is_ok_and(|exists| !exists) => {
                tracing::info!("Left {name} out of the saved show, because it was just deleted");
                Ok(())
            }
            result => result,
        }
    }

    /// Add a copy of the file at `source`, without writing contents the store already holds.
    fn copy(&mut self, name: &str, source: &Path, library_copy: bool) -> io::Result<()> {
        if !storable_name(name) {
            return Err(invalid_name(name));
        }
        if let Some(store) = &self.store {
            let asset = store.put_file(name, source)?;
            self.set_stored(name, asset, library_copy);
            return Ok(());
        }
        let staged = Staged::write(&self.assets.folder, File::open(source)?)?;
        self.place(name, staged, library_copy)
    }

    /// Give staged contents their name in the show.
    fn place(&mut self, name: &str, staged: Staged, library_copy: bool) -> io::Result<()> {
        if let Some(store) = &self.store {
            let asset = store.place(name, staged)?;
            self.set_stored(name, asset, library_copy);
        } else {
            self.staged.retain(|(staged, _)| staged != name);
            self.staged.push((name.to_owned(), staged));
        }
        Ok(())
    }

    /// Point a name at stored contents. Contents that are known to be a library copy stay one
    /// when they are added again.
    fn set_stored(&mut self, name: &str, mut asset: Asset, library_copy: bool) {
        asset.library_copy = library_copy
            || self
                .stored
                .get(name)
                .is_some_and(|old| old.library_copy && old.sha256 == asset.sha256);
        self.stored.insert(name.to_owned(), asset);
        self.obsolete.push(name.to_owned());
    }
}

#[cfg(test)]
mod tests;
