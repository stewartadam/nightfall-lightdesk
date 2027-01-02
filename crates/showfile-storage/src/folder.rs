// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Metadata for mutable drafts and standalone snapshots, including earlier layouts.

use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{
    MANIFEST as SHOWFILE_MANIFEST_FILENAME, SNAPSHOT as SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME,
    VERSION as CONTAINER_VERSION,
};

pub const SHOWFILE_SNAPSHOT_FILENAME: &str = "showfile.json";
const EARLIER_SHOWFILE_MANIFEST_FILENAME: &str = "showfile-manifest.json";
const LEGACY_SHOWFILE_DRAFT_METADATA_FILENAME: &str = "metadata.json";

/// Names reserved for snapshot data and metadata in current and earlier folders.
pub const SHOW_DATA_FILES: [&str; 5] = [
    SHOWFILE_SNAPSHOT_FILENAME,
    SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME,
    SHOWFILE_MANIFEST_FILENAME,
    EARLIER_SHOWFILE_MANIFEST_FILENAME,
    LEGACY_SHOWFILE_DRAFT_METADATA_FILENAME,
];

/// Prefer the compressed snapshot when both encodings are present.
pub fn showfile_snapshot_path_in_dir(path: &Path) -> std::path::PathBuf {
    let compressed = path.join(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME);
    if compressed.exists() {
        compressed
    } else {
        path.join(SHOWFILE_SNAPSHOT_FILENAME)
    }
}

/// What the manifest of a plain show folder says about the show data beside it.
///
/// The fields a save's manifest also has carry the same names. Fields this build doesn't know,
/// such as the list of stored files, are ignored here and kept when the manifest is rewritten.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShowfileManifest {
    /// Version of the container format, as in a save's manifest.
    container_version: u32,
    /// Label of the show state the show data holds.
    state_hash: String,
    /// Size of the show data file in bytes.
    snapshot_size: u64,
    /// Modification time of the show data file. With the size it tells whether the manifest
    /// still describes that file, without reading it.
    snapshot_modified_at_unix_nanos: u64,
    /// When the manifest was written, in milliseconds since the Unix epoch.
    timestamp_ms: u64,
    /// What a draft was made from. Folders that are not drafts have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    based_on: Option<DraftBase>,
}

/// What a draft was made from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct DraftBase {
    /// Label of the show state the draft started from. A draft whose own label equals it has no
    /// changes.
    state_hash: String,
    /// The save the draft was checked out from or last saved as. It identifies the draft's base
    /// even when that save was written by an older version and hashes differently once loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
}

/// The manifest that earlier versions wrote as `showfile-manifest.json`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EarlierManifest {
    snapshot: EarlierSnapshot,
    draft: Option<EarlierDraft>,
}

/// The part of an [`EarlierManifest`] about the show data file.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EarlierSnapshot {
    state_hash: String,
    snapshot_size_bytes: u64,
    snapshot_modified_at_unix_nanos: u64,
    updated_at_unix_ms: u64,
}

/// The part of an [`EarlierManifest`] about a draft's base.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EarlierDraft {
    based_on_state_hash: String,
}

impl From<EarlierManifest> for ShowfileManifest {
    /// Carry an earlier manifest's facts over under the current field names.
    fn from(earlier: EarlierManifest) -> Self {
        Self {
            container_version: CONTAINER_VERSION,
            state_hash: earlier.snapshot.state_hash,
            snapshot_size: earlier.snapshot.snapshot_size_bytes,
            snapshot_modified_at_unix_nanos: earlier.snapshot.snapshot_modified_at_unix_nanos,
            timestamp_ms: earlier.snapshot.updated_at_unix_ms,
            based_on: earlier.draft.map(|draft| DraftBase {
                state_hash: draft.based_on_state_hash,
                revision: None,
            }),
        }
    }
}

impl ShowfileManifest {
    /// Return the label of the show state the adjacent snapshot holds.
    pub fn state_hash(&self) -> &str {
        &self.state_hash
    }

    /// Return when the sidecar was written for operator-facing discovery metadata.
    pub fn updated_at_unix_ms(&self) -> u64 {
        self.timestamp_ms
    }

    /// Return whether this draft holds nothing beyond the show's newest save.
    ///
    /// A draft that records the save it is based on is clean when that is the newest save and
    /// the draft has not changed since. Other drafts are compared by state hash.
    pub fn is_clean_draft_of(
        &self,
        newest_revision: Option<&str>,
        saved_state_hash: Option<&str>,
    ) -> bool {
        let Some(draft) = &self.based_on else {
            return false;
        };
        match (&draft.revision, newest_revision) {
            (Some(base), Some(newest)) => base == newest && draft.state_hash == self.state_hash,
            _ => saved_state_hash.is_some_and(|saved| self.matches_clean_state_hash(saved)),
        }
    }

    /// Return whether both sides of a clean draft match an expected semantic state hash.
    pub fn matches_clean_state_hash(&self, expected_state_hash: &str) -> bool {
        self.state_hash == expected_state_hash
            && self
                .based_on
                .as_ref()
                .is_some_and(|draft| draft.state_hash == expected_state_hash)
    }
}

/// Return milliseconds since the Unix epoch for sidecar metadata.
fn current_unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Format the internal semantic snapshot hash for persisted sidecar metadata.
pub fn snapshot_hash_label(hash: u64) -> String {
    format!("showfile-snapshot-v1:{hash:016x}")
}

/// Write a sidecar corresponding to snapshot JSON already written into a show-data directory.
pub fn write_showfile_manifest_to_dir(
    show_data_dir: &Path,
    state_hash: u64,
    based_on_state_hash: Option<u64>,
) -> Result<(), String> {
    let snapshot_path = showfile_snapshot_path_in_dir(show_data_dir);
    let (snapshot_size_bytes, snapshot_modified_at_unix_nanos) =
        snapshot_file_identity(&snapshot_path)?;
    // A rewrite on the same base keeps the save the draft belongs to.
    let previous_base = read_manifest_file(show_data_dir)
        .ok()
        .and_then(|manifest| manifest.based_on);
    let manifest = ShowfileManifest {
        container_version: CONTAINER_VERSION,
        state_hash: snapshot_hash_label(state_hash),
        snapshot_size: snapshot_size_bytes,
        snapshot_modified_at_unix_nanos,
        timestamp_ms: current_unix_millis(),
        based_on: based_on_state_hash.map(|hash| {
            let state_hash = snapshot_hash_label(hash);
            let revision = previous_base
                .filter(|previous| previous.state_hash == state_hash)
                .and_then(|previous| previous.revision);
            DraftBase {
                state_hash,
                revision,
            }
        }),
    };
    write_manifest_file(show_data_dir, &manifest)?;
    for earlier in [
        EARLIER_SHOWFILE_MANIFEST_FILENAME,
        LEGACY_SHOWFILE_DRAFT_METADATA_FILENAME,
    ] {
        let path = show_data_dir.join(earlier);
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!(
                    "failed to remove earlier showfile metadata {}: {error}",
                    path.display()
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Replace the facts about the show data in a folder's manifest. The list of stored files that
/// a draft's manifest also holds stays as it is.
fn write_manifest_file(show_data_dir: &Path, manifest: &ShowfileManifest) -> Result<(), String> {
    let serde_json::Value::Object(mut fields) = serde_json::to_value(manifest)
        .map_err(|error| format!("failed to serialize showfile manifest: {error}"))?
    else {
        return Err("failed to serialize showfile manifest".to_owned());
    };
    crate::manifest::update_folder_manifest(show_data_dir, |current| {
        if let Some(assets) = current.remove(crate::manifest::ASSETS_KEY) {
            fields.insert(crate::manifest::ASSETS_KEY.to_owned(), assets);
        }
        *current = fields;
    })
    .map_err(|error| {
        format!(
            "failed to write showfile manifest {}: {error}",
            show_data_dir.join(SHOWFILE_MANIFEST_FILENAME).display()
        )
    })
}

/// Read and parse a folder's manifest without comparing it to the show data beside it.
///
/// A folder from an earlier version has `showfile-manifest.json` instead. That file is read
/// while `manifest.json` doesn't describe the show data yet, which is also the case when it
/// holds nothing but a converted draft's list of stored files.
fn read_manifest_file(show_data_dir: &Path) -> Result<ShowfileManifest, String> {
    /// Read one manifest file and parse it as `Manifest`.
    /// Decode the layout at this path and identify the failing file in errors.
    fn parse<Manifest: serde::de::DeserializeOwned>(path: &Path) -> Result<Manifest, String> {
        let json = std::fs::read_to_string(path).map_err(|error| {
            format!(
                "failed to read showfile manifest {}: {error}",
                path.display()
            )
        })?;
        serde_json::from_str(&json).map_err(|error| {
            format!(
                "failed to deserialize showfile manifest {}: {error}",
                path.display()
            )
        })
    }
    let path = show_data_dir.join(SHOWFILE_MANIFEST_FILENAME);
    let earlier_path = show_data_dir.join(EARLIER_SHOWFILE_MANIFEST_FILENAME);
    let manifest = match parse::<ShowfileManifest>(&path) {
        Err(_) if earlier_path.is_file() => parse::<EarlierManifest>(&earlier_path)?.into(),
        result => result?,
    };
    if manifest.container_version != CONTAINER_VERSION {
        return Err(format!(
            "unsupported showfile manifest version {} in {}",
            manifest.container_version,
            path.display()
        ));
    }
    Ok(manifest)
}

/// Return the save that the draft in `draft_dir` was checked out from or last saved as, if its
/// manifest records one.
pub fn draft_base_revision(draft_dir: &Path) -> Option<String> {
    read_manifest_file(draft_dir).ok()?.based_on?.revision
}

/// Record the save a draft was checked out from or has just been saved as.
pub fn set_draft_base_revision(draft_dir: &Path, revision: &str) -> Result<(), String> {
    let mut manifest = read_manifest_file(draft_dir)?;
    let draft = manifest.based_on.as_mut().ok_or_else(|| {
        format!(
            "{} does not describe a draft",
            draft_dir.join(SHOWFILE_MANIFEST_FILENAME).display()
        )
    })?;
    draft.revision = Some(revision.to_owned());
    write_manifest_file(draft_dir, &manifest)
}

/// Read a sidecar and reject metadata that cannot describe the adjacent snapshot file.
pub fn read_current_showfile_manifest_from_dir(
    show_data_dir: &Path,
) -> Result<ShowfileManifest, String> {
    let manifest_path = show_data_dir.join(SHOWFILE_MANIFEST_FILENAME);
    let manifest = read_manifest_file(show_data_dir)?;

    let snapshot_path = showfile_snapshot_path_in_dir(show_data_dir);
    let (snapshot_size_bytes, snapshot_modified_at_unix_nanos) =
        snapshot_file_identity(&snapshot_path)?;
    if snapshot_size_bytes != manifest.snapshot_size {
        return Err(format!(
            "stale showfile manifest {}: expected snapshot size {}, found {}",
            manifest_path.display(),
            manifest.snapshot_size,
            snapshot_size_bytes
        ));
    }
    if snapshot_modified_at_unix_nanos != manifest.snapshot_modified_at_unix_nanos {
        return Err(format!(
            "stale showfile manifest {}: expected snapshot modification time {}, found {}",
            manifest_path.display(),
            manifest.snapshot_modified_at_unix_nanos,
            snapshot_modified_at_unix_nanos
        ));
    }

    Ok(manifest)
}

/// Return stable filesystem identity fields used to detect an adjacent snapshot change.
fn snapshot_file_identity(snapshot_path: &Path) -> Result<(u64, u64), String> {
    let metadata = snapshot_path.metadata().map_err(|error| {
        format!(
            "failed to read showfile snapshot metadata {}: {error}",
            snapshot_path.display()
        )
    })?;
    let modified_at_unix_nanos = metadata
        .modified()
        .map_err(|error| {
            format!(
                "failed to read showfile snapshot modification time {}: {error}",
                snapshot_path.display()
            )
        })?
        .duration_since(UNIX_EPOCH)
        .map_err(|error| {
            format!(
                "invalid showfile snapshot modification time {}: {error}",
                snapshot_path.display()
            )
        })?
        .as_nanos()
        .try_into()
        .map_err(|_| {
            format!(
                "showfile snapshot modification time is out of range {}",
                snapshot_path.display()
            )
        })?;
    Ok((metadata.len(), modified_at_unix_nanos))
}

/// Reject a published revision even when a caller supplies a path through an alias.
pub(crate) fn require_mutable_folder(folder: &Path) -> std::io::Result<()> {
    let resolved = match folder.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => folder.to_owned(),
        Err(error) => return Err(error),
    };
    if resolved
        .parent()
        .is_some_and(|parent| parent.ends_with(crate::REVISIONS))
        && resolved
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(crate::valid_revision_id)
    {
        return Err(std::io::Error::other("Saved revisions are immutable"));
    }
    Ok(())
}

/// Close the writer before rename, then retire the alternate encoding and publish the sidecar.
pub fn write_folder_snapshot(
    show_data_dir: &Path,
    state_hash: u64,
    based_on_state_hash: Option<u64>,
    compressed: bool,
    write_payload: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> Result<(), String> {
    require_mutable_folder(show_data_dir).map_err(|error| error.to_string())?;
    std::fs::create_dir_all(show_data_dir).map_err(|error| {
        format!(
            "failed to create showfile directory {}: {}",
            show_data_dir.display(),
            error
        )
    })?;
    let (filename, alternate) = if compressed {
        (
            SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME,
            SHOWFILE_SNAPSHOT_FILENAME,
        )
    } else {
        (
            SHOWFILE_SNAPSHOT_FILENAME,
            SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME,
        )
    };
    let path = show_data_dir.join(filename);
    let write = || -> Result<(), std::io::Error> {
        let mut temporary = tempfile::NamedTempFile::new_in(show_data_dir)?;
        write_payload(temporary.as_file_mut())?;
        // A crash after the rename must not leave an empty or partial snapshot under its name.
        temporary.as_file().sync_all()?;
        temporary
            .into_temp_path()
            .persist(&path)
            .map_err(|error| error.error)?;
        match std::fs::remove_file(show_data_dir.join(alternate)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    };
    write().map_err(|error| format!("failed to write showfile {}: {error}", path.display()))?;
    write_showfile_manifest_to_dir(show_data_dir, state_hash, based_on_state_hash)
}
