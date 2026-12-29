// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Checks a show's stored files before it opens.
//!
//! Listing shows never reads their data, so damage is found when a show is about to open. The
//! check compares the show data of the chosen save and every media file it uses with the
//! digests recorded when they were saved. It runs off the engine thread and reports how far it
//! is, so the show that is open keeps running and the operator sees progress.
//!
//! A check never changes or repairs anything. The client decides with the operator what to do
//! about what it found.

use std::{
    io::{self, Read},
    path::Path,
};

use nightfall::draft_assets;
use nightfall_showfile::CURRENT_SHOWFILE_VERSION;
use nightfall_showfile_history::{Asset, History, reader_digest};
use serde::Serialize;

use super::paths::{draft_dir_in_show, showfile_snapshot_path_in_dir};

/// Whether the show data of a save can be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum SaveState {
    /// The show data is as it was saved, or the check was not about a save.
    Ok,
    /// The show data is missing or has changed since it was saved.
    Damaged,
    /// The save was written by a newer version that this one cannot read.
    Newer,
}

/// What is wrong with one media file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum MediaProblemKind {
    /// The file is not in the show folder.
    Missing,
    /// The file's contents are not what was saved.
    Changed,
}

/// One media file that cannot be used as it was saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MediaProblem {
    /// Name of the file as the show refers to it, such as `timeline-audio/song.mp3`.
    pub(super) name: String,
    /// What is wrong with it.
    pub(super) problem: MediaProblemKind,
}

/// Another save of the same show that the operator can open instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct EarlierSave {
    /// Name under which clients open the save.
    pub(super) revision: String,
    /// When it was saved, in milliseconds since the Unix epoch.
    pub(super) saved_at_ms: u64,
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ShowCheck {
    /// Whether the show data of the checked save can be opened.
    pub(super) save: SaveState,
    /// Whether the checked save is the show's newest one.
    pub(super) latest: bool,
    /// When the checked save was made, in milliseconds since the Unix epoch.
    pub(super) saved_at_ms: Option<u64>,
    /// Version that wrote the checked save.
    pub(super) nightfall_version: Option<String>,
    /// The save before the checked one. It has not been checked.
    pub(super) earlier_save: Option<EarlierSave>,
    /// Whether the show has a working draft.
    pub(super) has_draft: bool,
    /// Media files that are missing or changed, by name.
    pub(super) media: Vec<MediaProblem>,
}

impl ShowCheck {
    /// Return the result for a show with nothing to check.
    fn nothing_to_check(has_draft: bool) -> Self {
        Self {
            save: SaveState::Ok,
            latest: true,
            saved_at_ms: None,
            nightfall_version: None,
            earlier_save: None,
            has_draft,
            media: vec![],
        }
    }
}

/// What a check looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CheckTarget {
    /// The show's newest save.
    Latest,
    /// One save, by its folder name.
    Revision(String),
    /// The working draft, of which only the media it shares with the saves is checked.
    Draft,
}

/// Reader that reports every chunk it passes on.
struct Counted<R, F> {
    /// Where the bytes come from.
    inner: R,
    /// Called with the size of each chunk.
    read: F,
}

impl<R: Read, F: FnMut(u64)> Read for Counted<R, F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        (self.read)(count as u64);
        Ok(count)
    }
}

/// Compare stored media with its recorded digests. `progress` gets the bytes read so far and
/// the bytes to read in all.
fn check_media<'a>(
    history: &History,
    assets: impl Iterator<Item = (&'a String, Asset)>,
    mut progress: impl FnMut(u64, u64),
) -> Vec<MediaProblem> {
    let mut problems = vec![];
    let mut present = vec![];
    let mut total = 0;
    for (name, asset) in assets {
        match history.asset_path(&asset).and_then(|path| {
            let size = path.metadata()?.len();
            Ok((path, size))
        }) {
            Ok((path, size)) => {
                total += size;
                present.push((name, asset, path));
            }
            Err(_) => problems.push(MediaProblem {
                name: name.clone(),
                problem: MediaProblemKind::Missing,
            }),
        }
    }
    let mut done = 0;
    progress(done, total);
    for (name, asset, path) in present {
        let digest = std::fs::File::open(&path).and_then(|file| {
            reader_digest(Counted {
                inner: file,
                read: |count| {
                    done += count;
                    progress(done, total);
                },
            })
        });
        match digest {
            Ok(digest) if digest == asset.sha256 => {}
            Ok(_) => problems.push(MediaProblem {
                name: name.clone(),
                problem: MediaProblemKind::Changed,
            }),
            Err(error) => {
                tracing::warn!("Cannot read {}: {error}", path.display());
                problems.push(MediaProblem {
                    name: name.clone(),
                    problem: MediaProblemKind::Missing,
                });
            }
        }
    }
    problems.sort_by(|a, b| a.name.cmp(&b.name));
    problems
}

/// Return when the save in the folder `id` was made according to the folder's name, in
/// milliseconds since the Unix epoch.
fn save_time_ms(id: &str) -> Option<u64> {
    let time =
        jiff::civil::DateTime::strptime("%Y%m%dT%H%M%SZ", super::history::save_time(id)).ok()?;
    let time = time
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .ok()?
        .timestamp();
    u64::try_from(time.as_millisecond()).ok()
}

/// Check what `target` selects in the show folder `show_dir`.
///
/// A save whose show data cannot be opened is reported without checking its media, because the
/// operator has to pick another save first.
pub(super) fn check_show(
    show_dir: &Path,
    target: &CheckTarget,
    progress: impl FnMut(u64, u64),
) -> Result<ShowCheck, String> {
    let draft_dir = draft_dir_in_show(show_dir);
    let has_draft = showfile_snapshot_path_in_dir(&draft_dir).is_file();
    if !History::is_show(show_dir) {
        return Ok(ShowCheck::nothing_to_check(has_draft));
    }
    let history = super::history::open(show_dir)?;
    if *target == CheckTarget::Draft {
        let bindings = draft_assets::bindings(&draft_dir)
            .map_err(|error| format!("Cannot read the draft's media list: {error}"))?;
        // A draft keeps the media of replaced tracks and images so that undo can bring them
        // back. The draft that opens does not use them, so their state is not its problem. A
        // draft that cannot be read is checked in full, and opening it reports why.
        let unused = super::storage::read_showfile_snapshot_from_path(
            &showfile_snapshot_path_in_dir(&draft_dir),
        )
        .map(|snapshot| super::history::unused_media(&snapshot, bindings.keys()))
        .unwrap_or_default();
        let checked = bindings
            .iter()
            .filter(|(name, _)| !unused.contains(name) && !draft_dir.join(name.as_str()).is_file());
        let assets = checked.map(|(name, binding)| {
            let asset = Asset {
                file: binding.file.clone(),
                sha256: binding.sha256.clone(),
            };
            (name, asset)
        });
        return Ok(ShowCheck {
            media: check_media(&history, assets, progress),
            ..ShowCheck::nothing_to_check(has_draft)
        });
    }
    let newest = history.newest().map(|(id, _)| id.to_owned());
    let id = match target {
        CheckTarget::Revision(id) => Some(id.clone()),
        _ => newest.clone(),
    };
    let earlier = |before: Option<&str>| {
        history
            .saved()
            .take_while(|saved| Some(*saved) != before)
            .last()
            .and_then(|earlier| {
                let manifest = history.manifest(earlier).ok()?;
                let show_name = super::paths::showfile_name_from_dir(show_dir).ok()?;
                Some(EarlierSave {
                    revision: super::history::revision_name(&show_name, manifest),
                    saved_at_ms: manifest.timestamp_ms,
                })
            })
    };
    if *target == CheckTarget::Latest
        && let Some(unreadable) = super::history::unreadable_latest(&history)
    {
        tracing::warn!(
            "The save {unreadable} of {} cannot be read",
            show_dir.display()
        );
        let newer = history.newer(unreadable);
        return Ok(ShowCheck {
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
            ..ShowCheck::nothing_to_check(has_draft)
        });
    }
    let Some(id) = id else {
        return Ok(ShowCheck::nothing_to_check(has_draft));
    };
    let manifest = history
        .manifest(&id)
        .map_err(|_| "This save is no longer available".to_owned())?;
    let earlier_save = earlier(Some(id.as_str()));
    let save = if manifest.showfile_version > CURRENT_SHOWFILE_VERSION {
        SaveState::Newer
    } else if let Err(error) = history.snapshot(&id) {
        tracing::warn!(
            "The save {id} of {} is damaged: {error}",
            show_dir.display()
        );
        SaveState::Damaged
    } else {
        SaveState::Ok
    };
    let media = match save {
        SaveState::Ok => {
            let assets = manifest
                .assets
                .iter()
                .map(|(name, asset)| (name, asset.clone()));
            let mut media = check_media(&history, assets, progress);
            // A save leaves out media whose file was already gone, and the show still uses it.
            if let Ok((snapshot, _)) = history.decode(&id) {
                let left_out =
                    super::history::media_without_a_stored_file(&snapshot, &manifest.assets);
                media.extend(left_out.into_iter().map(|name| MediaProblem {
                    name,
                    problem: MediaProblemKind::Missing,
                }));
            }
            media
        }
        _ => vec![],
    };
    Ok(ShowCheck {
        save,
        latest: newest.as_deref() == Some(id.as_str()),
        saved_at_ms: Some(manifest.timestamp_ms),
        nightfall_version: Some(manifest.nightfall_version.clone()),
        earlier_save,
        has_draft,
        media,
    })
}

#[cfg(test)]
mod tests;
