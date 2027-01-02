// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Converts shows that an earlier Nightfall version stored into show folders.
//!
//! Earlier versions kept a show in up to three places at the top of the data directory: the
//! saved show in `<name>.nightfall-show`, its working draft in `drafts/`, and one full copy per
//! earlier save in `backups/`. Their trash entries mirror that layout.
//!
//! A conversion copies. The earlier saves become the show's first saves, the saved show becomes
//! its newest save, and the draft becomes its working draft, all without reading or changing the
//! show data. The originals then move to Recently deleted, where they stay until they expire.
//!
//! A converted show is built in a staging folder beside the shows and gets its final name last,
//! so a show folder is always complete. A conversion that was interrupted is picked up where it
//! stopped.

use std::{
    collections::BTreeMap,
    io::{BufReader, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::UNIX_EPOCH,
};

use nightfall_show_assets::prelude::*;
use nightfall_showfile::ShowfileMetadata;
use nightfall_showfile_storage::{
    Assets, RevisionContents, SaveParams, ShowStorage, ShowStorageWriter, storable_name,
};
use serde::{Deserialize, Serialize};

use super::{
    folders::copy_directory_recursive,
    manifest::read_current_showfile_manifest_from_dir,
    paths::{
        SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME, SHOWFILE_FOLDER_EXTENSION,
        SHOWFILE_SNAPSHOT_FILENAME, SHOWFILE_TRASH_DIR, draft_dir_in_show,
        free_showfile_name_in_root, showfile_folder_name, showfile_name_stem,
        showfile_snapshot_path_in_dir,
    },
    trash,
};

/// Folder that held working drafts in the earlier layout.
pub(super) const OLD_DRAFTS_DIR: &str = "drafts";
/// Folder that held one copy of a show per earlier save in the earlier layout.
pub(super) const OLD_BACKUPS_DIR: &str = "backups";
/// Start of the name of a folder in which a converted show is built.
const STAGING_PREFIX: &str = ".converting-";
/// File that marks a staged show as completely built.
const STAGED_MARKER: &str = ".converted";
/// Label of the show state of a converted save whose own label is unknown.
const UNKNOWN_STATE_HASH: &str = "converted";

/// Held by whatever builds, publishes or tidies up converted shows, so two of them never work
/// on the same staging folder.
static CONVERTING: Mutex<()> = Mutex::new(());

/// One show in the earlier layout. Its folders are relative to the root that holds them, which
/// is the data directory or a trash entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OldShow {
    /// Name of the show.
    pub(super) name: String,
    /// The saved show.
    saved: Option<PathBuf>,
    /// The working draft.
    draft: Option<PathBuf>,
    /// Earlier saves, oldest first.
    backups: Vec<PathBuf>,
}

impl OldShow {
    /// Return every folder of the show, relative to its root.
    pub(super) fn folders(&self) -> Vec<PathBuf> {
        self.saved
            .iter()
            .chain(&self.draft)
            .chain(&self.backups)
            .cloned()
            .collect()
    }
}

/// What the app has to ask before it converts the shows of an earlier version.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(super) struct PendingConversion {
    /// Number of shows that will be converted.
    shows: usize,
}

/// What a conversion of the data directory did, as clients are told.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(super) struct ConversionOutcome {
    /// Number of shows that were converted.
    converted: usize,
    /// Why each show or folder that could not be converted failed, for the operator.
    failed: Vec<String>,
}

/// What a conversion of the data directory did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct ConversionReport {
    /// Converted shows, as the name they had and the name they have now.
    pub(super) converted: Vec<(String, String)>,
    /// What could not be converted, as what it is and why.
    pub(super) failed: Vec<(String, String)>,
}

impl ConversionReport {
    /// Return what clients are told about this conversion.
    pub(super) fn outcome(&self) -> ConversionOutcome {
        ConversionOutcome {
            converted: self.converted.len(),
            failed: self
                .failed
                .iter()
                .map(|(what, error)| format!("Could not convert {what}: {error}"))
                .collect(),
        }
    }

    /// Describe the shows that were renamed and what failed, for the log. Returns `None` when
    /// every show was converted under its own name.
    pub(super) fn problems(&self) -> Option<String> {
        let renamed = self
            .converted
            .iter()
            .filter(|(from, to)| from != to)
            .map(|(from, to)| {
                format!("\"{from}\" is now \"{to}\" because another show uses its name.")
            });
        let failed = self
            .failed
            .iter()
            .map(|(what, error)| format!("Could not convert {what}: {error}"));
        let lines: Vec<_> = renamed.chain(failed).collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

/// Return whether a folder holds show data.
fn has_snapshot(folder: &Path) -> bool {
    showfile_snapshot_path_in_dir(folder).is_file()
}

/// List the show folders with show data directly inside `directory`, as their names without
/// the show folder extension. Show folders that already keep their own saves are left out.
fn old_show_folders(directory: &Path) -> Result<Vec<String>, String> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(format!("Cannot read {}: {error}", directory.display())),
    };
    let extension = format!(".{SHOWFILE_FOLDER_EXTENSION}");
    let mut stems = vec![];
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("Cannot read {}: {error}", directory.display()))?;
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(&extension)) else {
            continue;
        };
        let path = entry.path();
        if path.is_dir() && has_snapshot(&path) && !ShowStorage::is_show(&path) {
            stems.push(stem.to_owned());
        }
    }
    stems.sort();
    Ok(stems)
}

/// Split the folder name of an earlier save into its show's name, the time in its name and its
/// number among the saves of that second. Names look like `Tour-20260520-010203` or
/// `Tour-20260520-010203-2`.
fn parse_backup_stem(stem: &str) -> Option<(String, i64, u32)> {
    /// Split a name that ends with `-YYYYMMDD-HHMMSS`.
    fn timed(stem: &str) -> Option<(String, i64)> {
        let (name, time) = stem.split_at_checked(stem.len().checked_sub(16)?)?;
        let time = jiff::civil::DateTime::strptime("-%Y%m%d-%H%M%S", time)
            .ok()?
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .ok()?
            .timestamp()
            .as_millisecond();
        (!name.is_empty()).then(|| (name.to_owned(), time))
    }
    if let Some((name, time)) = timed(stem) {
        return Some((name, time, 0));
    }
    let (rest, number) = stem.rsplit_once('-')?;
    let (name, time) = timed(rest)?;
    Some((name, time, number.parse().ok()?))
}

/// Find the shows that `old_root` holds in the earlier layout, sorted by name.
///
/// A show is found by its saved folder, its draft or its earlier saves, so a show that was never
/// saved and earlier saves whose show is gone are converted too.
pub(super) fn old_shows(old_root: &Path) -> Result<Vec<OldShow>, String> {
    /// Return the entry of the show called `name`, added when it is new. Names that cannot be
    /// show names have no entry.
    fn show<'a>(shows: &'a mut BTreeMap<String, OldShow>, name: &str) -> Option<&'a mut OldShow> {
        let name = showfile_name_stem(Some(name)).ok()?;
        Some(shows.entry(name.clone()).or_insert(OldShow {
            name,
            saved: None,
            draft: None,
            backups: vec![],
        }))
    }
    let mut shows: BTreeMap<String, OldShow> = BTreeMap::new();
    let folder = |stem: &str| format!("{stem}.{SHOWFILE_FOLDER_EXTENSION}");
    for stem in old_show_folders(old_root)? {
        if let Some(show) = show(&mut shows, &stem) {
            show.saved = Some(PathBuf::from(folder(&stem)));
        }
    }
    for stem in old_show_folders(&old_root.join(OLD_DRAFTS_DIR))? {
        if let Some(show) = show(&mut shows, &stem) {
            show.draft = Some(Path::new(OLD_DRAFTS_DIR).join(folder(&stem)));
        }
    }
    let mut backups = vec![];
    for stem in old_show_folders(&old_root.join(OLD_BACKUPS_DIR))? {
        match parse_backup_stem(&stem) {
            Some((name, time, number)) => backups.push((time, number, name, folder(&stem))),
            None => tracing::warn!("Left the earlier save {stem} alone: its name has no time"),
        }
    }
    backups.sort();
    for (_, _, name, folder) in backups {
        if let Some(show) = show(&mut shows, &name) {
            show.backups.push(Path::new(OLD_BACKUPS_DIR).join(folder));
        }
    }
    Ok(shows.into_values().collect())
}

/// Return the size of every file below `folder`, in bytes. Unreadable entries count as empty.
fn folder_size(folder: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(metadata) if metadata.is_dir() => folder_size(&entry.path()),
            Ok(metadata) => metadata.len(),
            Err(_) => 0,
        })
        .sum()
}

/// List the names of the shows that an interrupted conversion finished building in
/// `shows_root` without giving them their place among the shows.
fn complete_staged_shows(shows_root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(shows_root) else {
        return vec![];
    };
    entries
        .flatten()
        .filter(|entry| entry.path().join(STAGED_MARKER).is_file())
        .filter_map(|entry| {
            let name = entry.file_name();
            Some(name.to_str()?.strip_prefix(STAGING_PREFIX)?.to_owned())
        })
        .collect()
}

/// Return what converting the shows in `data_dir` into `shows_root` involves, or `None` when
/// there is nothing to convert.
///
/// A show that an interrupted conversion built and did not publish counts too, so the next
/// conversion finishes it.
pub(super) fn pending_conversion(data_dir: &Path, shows_root: &Path) -> Option<PendingConversion> {
    let shows = match old_shows(data_dir) {
        Ok(shows) => shows,
        Err(error) => {
            tracing::warn!("Cannot look for shows of an earlier version: {error}");
            return None;
        }
    };
    let staged = complete_staged_shows(shows_root)
        .into_iter()
        .filter(|name| shows.iter().all(|show| show.name != *name))
        .count();
    if shows.is_empty() && staged == 0 {
        return None;
    }
    Some(PendingConversion {
        shows: shows.len() + staged,
    })
}

/// Return an error when the disk that holds `data_dir` has less free space than converting
/// `shows` can need.
///
/// A conversion copies, so it needs at most the size of the shows it converts. Earlier saves
/// usually share their assets with the saved show and a shared asset is stored once, so most
/// conversions use less. A disk whose free space cannot be read does not stop the conversion.
fn check_free_space(data_dir: &Path, shows: &[OldShow]) -> Result<(), String> {
    let needed: u64 = shows
        .iter()
        .flat_map(OldShow::folders)
        .map(|folder| folder_size(&data_dir.join(folder)))
        .sum();
    match fs4::available_space(data_dir) {
        Ok(available) => enough_space(needed, available),
        Err(error) => {
            tracing::warn!("Cannot read the free disk space for the conversion: {error}");
            Ok(())
        }
    }
}

/// Compare the space a conversion can need with the free space, both in bytes.
fn enough_space(needed: u64, available: u64) -> Result<(), String> {
    if needed <= available {
        return Ok(());
    }
    /// Format a number of bytes in megabytes, rounded up.
    fn megabytes(bytes: u64) -> String {
        format!("{} MB", bytes.div_ceil(1_000_000))
    }
    Err(format!(
        "The disk has {} free and the conversion can need {}. Free up disk space and try again.",
        megabytes(available),
        megabytes(needed)
    ))
}

/// Move the deleted shows of the earlier layout beside the current ones when no show is left
/// to convert, so they stay restorable without a conversion.
///
/// While shows wait to be converted, their conversion moves the deleted shows too, after the
/// operator has agreed to it. A conversion that is running anywhere in the process holds the
/// conversion lock, and this call then does nothing and leaves the move to a later call.
pub(super) fn settle_old_trash(data_dir: &Path, shows_root: &Path) {
    let Ok(_converting) = CONVERTING.try_lock() else {
        return;
    };
    settle_old_trash_unlocked(data_dir, shows_root);
}

/// Do the work of [`settle_old_trash`] for a caller that already holds the conversion lock.
fn settle_old_trash_unlocked(data_dir: &Path, shows_root: &Path) {
    if !data_dir.join(SHOWFILE_TRASH_DIR).is_dir()
        || pending_conversion(data_dir, shows_root).is_some()
    {
        return;
    }
    if let Err(error) = move_old_trash(data_dir, shows_root) {
        tracing::warn!("Cannot move the deleted shows of an earlier version: {error}");
    }
}

/// Read the show data of an old show folder in its stored, compressed form.
fn compressed_snapshot(folder: &Path) -> Result<Vec<u8>, String> {
    let read = |name: &str| {
        let path = folder.join(name);
        std::fs::read(&path).map_err(|error| format!("Cannot read {}: {error}", path.display()))
    };
    if folder.join(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME).is_file() {
        return read(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME);
    }
    let json = read(SHOWFILE_SNAPSHOT_FILENAME)?;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(&json)
        .and_then(|()| encoder.finish())
        .map_err(|error| {
            format!(
                "Cannot compress the show data of {}: {error}",
                folder.display()
            )
        })
}

/// Read only the version details of compressed show data. Show data that cannot be read gets
/// empty details, because a conversion stores it as it is and never refuses it.
///
/// Show data from before schema 38 names these fields in camelCase, and a conversion reads it
/// without migrating it, so both spellings are accepted.
fn peek_metadata(compressed: &[u8]) -> ShowfileMetadata {
    /// The one part of the show data that is read.
    #[derive(Deserialize)]
    struct Peek {
        #[serde(default)]
        metadata: PeekedMetadata,
    }
    /// The version details under either spelling of their names.
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct PeekedMetadata {
        #[serde(alias = "nightfallVersion")]
        nightfall_version: String,
        #[serde(alias = "showfileVersion")]
        showfile_version: u32,
        #[serde(alias = "lastSavedUnixSec")]
        last_saved_unix_sec: u64,
    }
    let reader = BufReader::new(flate2::read::GzDecoder::new(compressed));
    serde_json::from_reader::<_, Peek>(reader)
        .map(|peek| ShowfileMetadata {
            nightfall_version: peek.metadata.nightfall_version,
            showfile_version: peek.metadata.showfile_version,
            last_saved_unix_sec: peek.metadata.last_saved_unix_sec,
        })
        .unwrap_or_default()
}

/// Store one old show folder as the next save of the show being built.
fn store_old_save(writer: &mut ShowStorageWriter, folder: &Path) -> Result<(), String> {
    let snapshot = compressed_snapshot(folder)?;
    let metadata = peek_metadata(&snapshot);
    let mut assets = Assets::new();
    for name in
        loose_files(folder).map_err(|error| format!("Cannot read {}: {error}", folder.display()))?
    {
        if !storable_name(&name) {
            tracing::warn!("Left {name} out of the converted show: its name cannot be stored");
            continue;
        }
        let stored = writer
            .assets()
            .put_file(&name, &folder.join(&name))
            .map_err(|error| format!("Cannot store {name}: {error}"))?;
        assets.insert(name, stored);
    }
    let sidecar = read_current_showfile_manifest_from_dir(folder).ok();
    let modified_ms = || {
        let modified = showfile_snapshot_path_in_dir(folder).metadata().ok()?;
        let since_epoch = modified.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        u64::try_from(since_epoch.as_millis()).ok()
    };
    let saved_at_ms = Some(metadata.last_saved_unix_sec.saturating_mul(1000))
        .filter(|saved| *saved > 0)
        .or_else(|| sidecar.as_ref().map(|sidecar| sidecar.updated_at_unix_ms()))
        .or_else(modified_ms);
    let state_hash = sidecar
        .as_ref()
        .map_or(UNKNOWN_STATE_HASH, |sidecar| sidecar.state_hash());
    writer
        .publish(
            RevisionContents {
                snapshot: &snapshot,
                assets,
            },
            SaveParams {
                showfile_version: metadata.showfile_version,
                nightfall_version: &metadata.nightfall_version,
                state_hash,
                saved_at_ms,
                based_on: None,
            },
            0,
            |_| Ok(()),
        )
        .map_err(|error| format!("Cannot store the save from {}: {error}", folder.display()))?;
    Ok(())
}

/// Return the folder in which the show called `name` is built before it joins `shows_root`.
fn staging_dir(shows_root: &Path, name: &str) -> PathBuf {
    shows_root.join(format!("{STAGING_PREFIX}{name}"))
}

/// Build the show folder of `show` in its staging folder and return that folder.
///
/// A staging folder that an interrupted conversion finished building is used as it is. One that
/// was left half built is built again.
fn stage_show(old_root: &Path, show: &OldShow, shows_root: &Path) -> Result<PathBuf, String> {
    let staging = staging_dir(shows_root, &show.name);
    if staging.join(STAGED_MARKER).is_file() {
        return Ok(staging);
    }
    let io_error = |error: std::io::Error| format!("Cannot prepare {}: {error}", staging.display());
    match std::fs::remove_dir_all(&staging) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(io_error(error)),
        _ => {}
    }
    std::fs::create_dir_all(shows_root).map_err(io_error)?;
    {
        let mut writer = ShowStorageWriter::open(&staging).map_err(io_error)?;
        for folder in show.backups.iter().chain(&show.saved) {
            store_old_save(&mut writer, &old_root.join(folder))?;
        }
    }
    if let Some(draft) = &show.draft {
        let new_draft = draft_dir_in_show(&staging);
        copy_directory_recursive(&old_root.join(draft), &new_draft)?;
        ShowAssets::at(&new_draft)
            .change(|writer| writer.store_loose_files())
            .map_err(io_error)?;
    }
    std::fs::File::create(staging.join(STAGED_MARKER))
        .and_then(|marker| marker.sync_all())
        .map_err(io_error)?;
    Ok(staging)
}

/// Give a staged show its place among the shows and return the name it got: its own while that
/// is free, otherwise the next free numbered name.
fn publish_staged_show(shows_root: &Path, staging: &Path, name: &str) -> Result<String, String> {
    let final_name = free_showfile_name_in_root(shows_root, name)?;
    let destination = shows_root.join(showfile_folder_name(Some(&final_name))?);
    std::fs::rename(staging, &destination).map_err(|error| {
        format!(
            "Cannot move {} to {}: {error}",
            staging.display(),
            destination.display()
        )
    })?;
    let _ = std::fs::remove_file(destination.join(STAGED_MARKER));
    Ok(final_name)
}

/// Convert one show of the earlier layout into the show folder `destination`, which must not
/// exist yet. The show's old folders below `old_root` stay as they are.
pub(super) fn convert_old_show(
    old_root: &Path,
    show: &OldShow,
    destination: &Path,
) -> Result<(), String> {
    let shows_root = destination
        .parent()
        .ok_or_else(|| format!("{} has no parent folder", destination.display()))?;
    let _converting = CONVERTING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // A staging folder with this name belongs to another conversion of a show with this name.
    let _ = std::fs::remove_dir_all(staging_dir(shows_root, &show.name));
    let staging = stage_show(old_root, show, shows_root)?;
    let published = std::fs::rename(&staging, destination).map_err(|error| {
        format!(
            "Cannot move {} to {}: {error}",
            staging.display(),
            destination.display()
        )
    });
    match published {
        Ok(()) => {
            let _ = std::fs::remove_file(destination.join(STAGED_MARKER));
            Ok(())
        }
        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging);
            Err(error)
        }
    }
}

/// Move the trash entries of the earlier layout beside the current ones, unchanged. An entry
/// whose name is taken gets the next free numbered name.
fn move_old_trash(data_dir: &Path, shows_root: &Path) -> Result<(), String> {
    let old_trash = data_dir.join(SHOWFILE_TRASH_DIR);
    let entries = match std::fs::read_dir(&old_trash) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("Cannot read {}: {error}", old_trash.display())),
    };
    let trash_root = shows_root.join(SHOWFILE_TRASH_DIR);
    std::fs::create_dir_all(&trash_root)
        .map_err(|error| format!("Cannot create {}: {error}", trash_root.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let destination = (1..1000)
            .map(|number| match number {
                1 => trash_root.join(&*name),
                _ => trash_root.join(format!("{name}-{number}")),
            })
            .find(|candidate| candidate.symlink_metadata().is_err())
            .ok_or_else(|| format!("Cannot find a free name for the deleted show {name}"))?;
        std::fs::rename(entry.path(), &destination).map_err(|error| {
            format!(
                "Cannot move {} to {}: {error}",
                entry.path().display(),
                destination.display()
            )
        })?;
    }
    let _ = std::fs::remove_dir(&old_trash);
    Ok(())
}

/// Convert one show of the data directory and move its originals to Recently deleted. Returns
/// the name the converted show got.
fn convert_data_dir_show(
    data_dir: &Path,
    shows_root: &Path,
    show: &OldShow,
    now_ms: u64,
) -> Result<String, String> {
    let staging = stage_show(data_dir, show, shows_root)?;
    trash::trash_show_before_conversion(shows_root, data_dir, &show.name, &show.folders(), now_ms)?;
    publish_staged_show(shows_root, &staging, &show.name)
}

/// Finish or discard what an interrupted conversion left in its staging folders.
///
/// A staged show that was completely built and whose originals are all in Recently deleted only
/// needs its place among the shows. The others are discarded here: a complete one whose
/// originals are still there is used again by [`stage_show`], which finds it by its marker.
fn resume_staged_shows(shows_root: &Path, pending: &[OldShow], report: &mut ConversionReport) {
    let Ok(entries) = std::fs::read_dir(shows_root) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name
            .to_str()
            .and_then(|name| name.strip_prefix(STAGING_PREFIX))
        else {
            continue;
        };
        let complete = entry.path().join(STAGED_MARKER).is_file();
        if complete && pending.iter().any(|show| show.name == name) {
            continue;
        }
        if !complete {
            let _ = std::fs::remove_dir_all(entry.path());
            continue;
        }
        match publish_staged_show(shows_root, &entry.path(), name) {
            Ok(final_name) => report.converted.push((name.to_owned(), final_name)),
            Err(error) => report.failed.push((format!("\"{name}\""), error)),
        }
    }
}

/// Convert every show that `data_dir` holds in the earlier layout into `shows_root`.
///
/// One show that cannot be converted does not hold back the others. It stays where it was, so
/// the next start offers the conversion again.
pub(super) fn convert_data_dir(
    data_dir: &Path,
    shows_root: &Path,
    now_ms: u64,
) -> ConversionReport {
    let _converting = CONVERTING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut report = ConversionReport::default();
    if let Err(error) = move_old_trash(data_dir, shows_root) {
        report.failed.push(("the deleted shows".into(), error));
    }
    let shows = match old_shows(data_dir) {
        Ok(shows) => shows,
        Err(error) => {
            report.failed.push(("the shows".into(), error));
            return report;
        }
    };
    if let Err(error) = check_free_space(data_dir, &shows) {
        report.failed.push(("the shows".into(), error));
        return report;
    }
    resume_staged_shows(shows_root, &shows, &mut report);
    for show in &shows {
        match convert_data_dir_show(data_dir, shows_root, show, now_ms) {
            Ok(final_name) => {
                tracing::info!("Converted the show {} as {final_name}", show.name);
                report.converted.push((show.name.clone(), final_name));
            }
            Err(error) => {
                tracing::error!("Could not convert the show {}: {error}", show.name);
                report.failed.push((format!("\"{}\"", show.name), error));
            }
        }
    }
    for directory in [OLD_DRAFTS_DIR, OLD_BACKUPS_DIR] {
        let _ = std::fs::remove_dir(data_dir.join(directory));
    }
    report
}

/// Convert the shows of an earlier version in this computer's data directory.
pub(super) fn convert_library() -> Result<ConversionReport, String> {
    let data_dir = nightfall::nightfall_data_dir()
        .ok_or("could not determine nightfall app data directory")?;
    let shows_root =
        nightfall::showfile_library_dir().ok_or("could not determine the shows folder")?;
    Ok(convert_data_dir(&data_dir, &shows_root, trash::now_ms()))
}

/// Convert the shows of an earlier version without asking, for a start that nobody watches.
pub(crate) fn convert_library_unattended() {
    let pending = nightfall::nightfall_data_dir()
        .zip(nightfall::showfile_library_dir())
        .and_then(|(data_dir, shows_root)| pending_conversion(&data_dir, &shows_root));
    if pending.is_none() {
        return;
    }
    match convert_library() {
        Ok(report) => {
            tracing::info!(
                "Converted {} shows of an earlier version. The originals are in Recently deleted.",
                report.converted.len()
            );
            if let Some(problems) = report.problems() {
                tracing::warn!("{problems}");
            }
        }
        Err(error) => tracing::error!("Could not convert the shows of an earlier version: {error}"),
    }
}

#[cfg(test)]
mod tests;
