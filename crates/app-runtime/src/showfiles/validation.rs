// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Validates a show's stored files before it opens.
//!
//! Listing shows never reads their data, so damage is found when a show is about to open. The
//! validation compares the show data of the chosen save and every asset it uses with the
//! digests recorded when they were saved. It runs off the engine thread and reports how far it
//! is, so the show that is open keeps running and the operator sees progress.
//!
//! A validation never changes or repairs anything. The client decides with the operator what to do
//! about what it found.

use std::{
    io::{self, Read},
    ops::ControlFlow,
    path::Path,
};

use nightfall_show_assets::prelude::*;
use nightfall_showfile::CURRENT_SHOWFILE_VERSION;
use nightfall_showfile_storage::{Asset, AssetStore, ShowStorage, reader_digest};
use serde::Serialize;

use super::paths::{draft_dir_in_show, showfile_snapshot_path_in_dir};

/// Whether the show data of a save can be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum SaveState {
    /// The show data is as it was saved, or the validation was not about a save.
    Ok,
    /// The show data is missing or has changed since it was saved.
    Damaged,
    /// The save was written by a newer version that this one cannot read.
    Newer,
}

/// What is wrong with one asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AssetProblemKind {
    /// The file is not in the show folder.
    Missing,
    /// The file's contents are not what was saved.
    Changed,
}

/// One asset that cannot be used as it was saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct AssetProblem {
    /// Name of the file as the show refers to it, such as `timeline-audio/song.mp3`.
    pub(super) name: String,
    /// What is wrong with it.
    pub(super) problem: AssetProblemKind,
}

/// Another save of the same show that the operator can open instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct EarlierSave {
    /// Name under which clients open the save.
    pub(super) revision: String,
    /// When it was saved, in milliseconds since the Unix epoch.
    pub(super) saved_at_ms: u64,
}

/// What a validation found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct ShowValidation {
    /// Whether the show data of the validated save can be opened.
    pub(super) save: SaveState,
    /// Whether the validated save is the show's newest one.
    pub(super) latest: bool,
    /// When the validated save was made, in milliseconds since the Unix epoch.
    pub(super) saved_at_ms: Option<u64>,
    /// Version that wrote the validated save.
    pub(super) nightfall_version: Option<String>,
    /// The save before the validated one. It has not been validated.
    pub(super) earlier_save: Option<EarlierSave>,
    /// Whether the show has a working draft.
    pub(super) has_draft: bool,
    /// Assets that are missing or changed, by name.
    pub(super) asset_problems: Vec<AssetProblem>,
}

impl ShowValidation {
    /// Return the result for a show with nothing to validation.
    fn nothing_to_validate(has_draft: bool) -> Self {
        Self {
            save: SaveState::Ok,
            latest: true,
            saved_at_ms: None,
            nightfall_version: None,
            earlier_save: None,
            has_draft,
            asset_problems: vec![],
        }
    }
}

/// What a validation looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ValidationTarget {
    /// The show's newest save.
    Latest,
    /// One save, by its folder name.
    Revision(String),
    /// The working draft, of which only the assets it shares with the saves are validated.
    Draft,
}

/// Reader that reports every chunk it passes on and stops reading when told to.
struct Counted<R, F> {
    /// Where the bytes come from.
    inner: R,
    /// Called with the size of each chunk. Reading fails once it returns `Break`.
    read: F,
}

impl<R: Read, F: FnMut(u64) -> ControlFlow<()>> Read for Counted<R, F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        if (self.read)(count as u64).is_break() {
            return Err(io::Error::other(STOPPED));
        }
        Ok(count)
    }
}

/// Error of a validation that its caller stopped before it finished.
const STOPPED: &str = "The validation was stopped";

/// Compare stored assets with their recorded digests. `progress` gets the bytes read so far and
/// the bytes to read in all, and returns `Break` to stop the validation, which then returns
/// `None`.
fn validate_assets<'a>(
    store: &AssetStore,
    assets: impl Iterator<Item = (&'a String, &'a Asset)>,
    mut progress: impl FnMut(u64, u64) -> ControlFlow<()>,
) -> Option<Vec<AssetProblem>> {
    let mut problems = vec![];
    let mut present = vec![];
    let mut total = 0;
    for (name, asset) in assets {
        match store.path(asset).and_then(|path| {
            let size = path.metadata()?.len();
            Ok((path, size))
        }) {
            Ok((path, size)) => {
                total += size;
                present.push((name, asset, path));
            }
            Err(_) => problems.push(AssetProblem {
                name: name.clone(),
                problem: AssetProblemKind::Missing,
            }),
        }
    }
    let mut done = 0;
    let mut stopped = progress(done, total).is_break();
    for (name, asset, path) in present {
        if stopped {
            return None;
        }
        let digest = std::fs::File::open(&path).and_then(|file| {
            reader_digest(Counted {
                inner: file,
                read: |count| {
                    done += count;
                    let flow = progress(done, total);
                    stopped |= flow.is_break();
                    flow
                },
            })
        });
        if stopped {
            return None;
        }
        match digest {
            Ok(digest) if digest == asset.sha256 => {}
            Ok(_) => problems.push(AssetProblem {
                name: name.clone(),
                problem: AssetProblemKind::Changed,
            }),
            Err(error) => {
                tracing::warn!("Cannot read {}: {error}", path.display());
                problems.push(AssetProblem {
                    name: name.clone(),
                    problem: AssetProblemKind::Missing,
                });
            }
        }
    }
    if stopped {
        return None;
    }
    problems.sort_by(|a, b| a.name.cmp(&b.name));
    Some(problems)
}

/// Return when the save in the folder `id` was made according to the folder's name, in
/// milliseconds since the Unix epoch.
fn save_time_ms(id: &str) -> Option<u64> {
    let time =
        jiff::civil::DateTime::strptime("%Y%m%dT%H%M%SZ", ShowStorage::save_time(id)).ok()?;
    let time = time
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .ok()?
        .timestamp();
    u64::try_from(time.as_millisecond()).ok()
}

/// Validate what `target` selects in the show folder `show_dir`.
///
/// A save whose show data cannot be opened is reported without validating its assets, because the
/// operator has to pick another save first. `progress` gets the bytes read so far and the bytes
/// to read in all. When it returns `Break`, reading stops and the validation fails.
pub(super) fn validate_show(
    show_dir: &Path,
    target: &ValidationTarget,
    progress: impl FnMut(u64, u64) -> ControlFlow<()>,
) -> Result<ShowValidation, String> {
    let draft_dir = draft_dir_in_show(show_dir);
    let has_draft = showfile_snapshot_path_in_dir(&draft_dir).is_file();
    if !ShowStorage::is_show(show_dir) {
        return Ok(ShowValidation::nothing_to_validate(has_draft));
    }
    let storage = super::open::open_storage(show_dir)?;
    if *target == ValidationTarget::Draft {
        let read_error =
            |error: io::Error| format!("Cannot read the draft's list of stored assets: {error}");
        let stored = ShowAssets::at(&draft_dir).stored().map_err(read_error)?;
        // A file that someone put into the draft folder is read instead of the stored one.
        let loose = if draft_dir.is_dir() {
            loose_files(&draft_dir).map_err(read_error)?
        } else {
            vec![]
        };
        // A draft keeps the assets of replaced tracks and images so that undo can bring them
        // back. The draft that opens does not use them, so their state is not its problem. A
        // draft that cannot be read is validated in full, and opening it reports why.
        let unused = super::open::read_showfile_snapshot_from_path(&showfile_snapshot_path_in_dir(
            &draft_dir,
        ))
        .map(|snapshot| super::assets::unused_assets(&snapshot, &stored))
        .unwrap_or_default();
        let assets = stored
            .iter()
            .filter(|(name, _)| !unused.contains(name) && !loose.contains(name));
        return Ok(ShowValidation {
            asset_problems: validate_assets(storage.assets(), assets, progress).ok_or(STOPPED)?,
            ..ShowValidation::nothing_to_validate(has_draft)
        });
    }
    let newest = storage.newest().map(|(id, _)| id.to_owned());
    let id = match target {
        ValidationTarget::Revision(id) => Some(id.clone()),
        _ => newest.clone(),
    };
    let earlier = |before: Option<&str>| {
        storage
            .saved()
            .take_while(|saved| Some(*saved) != before)
            .last()
            .and_then(|earlier| {
                let manifest = storage.manifest(earlier).ok()?;
                let show_name = super::paths::showfile_name_from_dir(show_dir).ok()?;
                Some(EarlierSave {
                    revision: super::listing::revision_name(&show_name, manifest),
                    saved_at_ms: manifest.timestamp_ms,
                })
            })
    };
    if *target == ValidationTarget::Latest
        && let Some(unreadable) = storage.unreadable_latest()
    {
        tracing::warn!(
            "The save {unreadable} of {} cannot be read",
            show_dir.display()
        );
        let newer = storage.newer(unreadable);
        return Ok(ShowValidation {
            save: if newer.is_some() {
                SaveState::Newer
            } else {
                SaveState::Damaged
            },
            saved_at_ms: newer
                .and_then(|save| save.timestamp_ms)
                .or_else(|| save_time_ms(unreadable)),
            nightfall_version: newer.and_then(|save| save.nightfall_version.clone()),
            earlier_save: earlier(None),
            ..ShowValidation::nothing_to_validate(has_draft)
        });
    }
    let Some(id) = id else {
        return Ok(ShowValidation::nothing_to_validate(has_draft));
    };
    let manifest = storage
        .manifest(&id)
        .map_err(|_| "This save is no longer available".to_owned())?;
    let earlier_save = earlier(Some(id.as_str()));
    let (save, bytes) = if manifest.showfile_version > CURRENT_SHOWFILE_VERSION {
        (SaveState::Newer, None)
    } else {
        match storage.snapshot(nightfall_showfile_storage::RevisionId::Saved(&id)) {
            Ok(bytes) => (SaveState::Ok, Some(bytes)),
            Err(error) => {
                tracing::warn!(
                    "The save {id} of {} is damaged. Skipping its files: {error}",
                    show_dir.display()
                );
                (SaveState::Damaged, None)
            }
        }
    };
    let asset_problems = match bytes {
        Some(bytes) => {
            let mut problems = validate_assets(storage.assets(), manifest.assets.iter(), progress)
                .ok_or(STOPPED)?;
            // A save leaves out an asset whose file was already gone, and the show still uses it.
            if let Ok(snapshot) = super::snapshot::parse_compressed_snapshot(&bytes, &id) {
                let left_out = super::assets::missing_assets(&snapshot, &manifest.assets);
                problems.extend(left_out.into_iter().map(|name| AssetProblem {
                    name,
                    problem: AssetProblemKind::Missing,
                }));
            }
            problems
        }
        _ => vec![],
    };
    Ok(ShowValidation {
        save,
        latest: newest.as_deref() == Some(id.as_str()),
        saved_at_ms: Some(manifest.timestamp_ms),
        nightfall_version: Some(manifest.nightfall_version.clone()),
        earlier_save,
        has_draft,
        asset_problems,
    })
}

#[cfg(test)]
mod tests;
