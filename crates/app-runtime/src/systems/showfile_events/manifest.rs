// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Lightweight sidecar metadata for showfile discovery and draft recovery.

use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use super::paths::{
    LEGACY_SHOWFILE_DRAFT_METADATA_FILENAME, SHOWFILE_MANIFEST_FILENAME,
    showfile_snapshot_path_in_dir,
};

const SHOWFILE_MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Rebuildable metadata stored beside a showfile snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct ShowfileManifest {
    schema_version: u32,
    snapshot: ShowfileSnapshotManifest,
    #[serde(skip_serializing_if = "Option::is_none")]
    draft: Option<ShowfileDraftManifest>,
}

/// Snapshot identity and compatibility metadata needed without parsing showfile JSON.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ShowfileSnapshotManifest {
    state_hash: String,
    snapshot_size_bytes: u64,
    snapshot_modified_at_unix_nanos: u64,
    updated_at_unix_ms: u64,
}

/// Draft lineage used to determine whether recovery should interrupt startup.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ShowfileDraftManifest {
    based_on_state_hash: String,
    /// The save the draft was checked out from or last saved as. It identifies the draft's base
    /// even when that save was written by an older version and hashes differently once loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    based_on_revision: Option<String>,
}

impl ShowfileManifest {
    /// Return the label of the show state the adjacent snapshot holds.
    pub(super) fn state_hash(&self) -> &str {
        &self.snapshot.state_hash
    }

    /// Return when the sidecar was written for operator-facing discovery metadata.
    pub(super) fn updated_at_unix_ms(&self) -> u64 {
        self.snapshot.updated_at_unix_ms
    }

    /// Return whether this draft holds nothing beyond the show's newest save.
    ///
    /// A draft that records the save it is based on is clean when that is the newest save and
    /// the draft has not changed since. Other drafts are compared by state hash.
    pub(super) fn is_clean_draft_of(
        &self,
        newest_revision: Option<&str>,
        saved_state_hash: Option<&str>,
    ) -> bool {
        let Some(draft) = &self.draft else {
            return false;
        };
        match (&draft.based_on_revision, newest_revision) {
            (Some(base), Some(newest)) => {
                base == newest && draft.based_on_state_hash == self.snapshot.state_hash
            }
            _ => saved_state_hash.is_some_and(|saved| self.matches_clean_state_hash(saved)),
        }
    }

    /// Return whether both sides of a clean draft match an expected semantic state hash.
    pub(super) fn matches_clean_state_hash(&self, expected_state_hash: &str) -> bool {
        self.snapshot.state_hash == expected_state_hash
            && self
                .draft
                .as_ref()
                .is_some_and(|draft| draft.based_on_state_hash == expected_state_hash)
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
pub(super) fn snapshot_hash_label(hash: u64) -> String {
    format!("showfile-snapshot-v1:{hash:016x}")
}

/// Write a sidecar corresponding to snapshot JSON already written into a show-data directory.
pub(super) fn write_showfile_manifest_to_dir(
    show_data_dir: &Path,
    state_hash: u64,
    based_on_state_hash: Option<u64>,
) -> Result<(), String> {
    let snapshot_path = showfile_snapshot_path_in_dir(show_data_dir);
    let (snapshot_size_bytes, snapshot_modified_at_unix_nanos) =
        snapshot_file_identity(&snapshot_path)?;
    let path = show_data_dir.join(SHOWFILE_MANIFEST_FILENAME);
    // A rewrite on the same base keeps the save the draft belongs to.
    let previous_base = read_manifest_file(&path)
        .ok()
        .and_then(|manifest| manifest.draft);
    let manifest = ShowfileManifest {
        schema_version: SHOWFILE_MANIFEST_SCHEMA_VERSION,
        snapshot: ShowfileSnapshotManifest {
            state_hash: snapshot_hash_label(state_hash),
            snapshot_size_bytes,
            snapshot_modified_at_unix_nanos,
            updated_at_unix_ms: current_unix_millis(),
        },
        draft: based_on_state_hash.map(|hash| {
            let based_on_state_hash = snapshot_hash_label(hash);
            let based_on_revision = previous_base
                .filter(|previous| previous.based_on_state_hash == based_on_state_hash)
                .and_then(|previous| previous.based_on_revision);
            ShowfileDraftManifest {
                based_on_state_hash,
                based_on_revision,
            }
        }),
    };
    write_manifest_file(&path, &manifest)?;
    let legacy_path = show_data_dir.join(LEGACY_SHOWFILE_DRAFT_METADATA_FILENAME);
    match std::fs::remove_file(&legacy_path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "failed to remove legacy showfile metadata {}: {error}",
            legacy_path.display()
        )),
    }
}

/// Replace a sidecar file so that a reader never sees part of it.
fn write_manifest_file(path: &Path, manifest: &ShowfileManifest) -> Result<(), String> {
    let json = serde_json::to_string_pretty(manifest)
        .map_err(|error| format!("failed to serialize showfile manifest: {error}"))?;
    let write = || -> std::io::Result<()> {
        let mut temporary =
            tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
        std::io::Write::write_all(&mut temporary, json.as_bytes())?;
        temporary.as_file().sync_all()?;
        temporary.persist(path).map_err(|error| error.error)?;
        Ok(())
    };
    write().map_err(|error| {
        format!(
            "failed to write showfile manifest {}: {error}",
            path.display()
        )
    })
}

/// Read and parse a sidecar file without comparing it to the snapshot beside it.
fn read_manifest_file(manifest_path: &Path) -> Result<ShowfileManifest, String> {
    let json = std::fs::read_to_string(manifest_path).map_err(|error| {
        format!(
            "failed to read showfile manifest {}: {error}",
            manifest_path.display()
        )
    })?;
    let manifest: ShowfileManifest = serde_json::from_str(&json).map_err(|error| {
        format!(
            "failed to deserialize showfile manifest {}: {error}",
            manifest_path.display()
        )
    })?;
    if manifest.schema_version != SHOWFILE_MANIFEST_SCHEMA_VERSION {
        return Err(format!(
            "unsupported showfile manifest version {} in {}",
            manifest.schema_version,
            manifest_path.display()
        ));
    }
    Ok(manifest)
}

/// Return the save that the draft in `draft_dir` was checked out from or last saved as, if its
/// manifest records one.
pub(super) fn draft_base_revision(draft_dir: &Path) -> Option<String> {
    read_manifest_file(&draft_dir.join(SHOWFILE_MANIFEST_FILENAME))
        .ok()?
        .draft?
        .based_on_revision
}

/// Record the save a draft was checked out from or has just been saved as.
pub(super) fn set_draft_base_revision(draft_dir: &Path, revision: &str) -> Result<(), String> {
    let path = draft_dir.join(SHOWFILE_MANIFEST_FILENAME);
    let mut manifest = read_manifest_file(&path)?;
    let draft = manifest
        .draft
        .as_mut()
        .ok_or_else(|| format!("{} does not describe a draft", path.display()))?;
    draft.based_on_revision = Some(revision.to_owned());
    write_manifest_file(&path, &manifest)
}

/// Read a sidecar and reject metadata that cannot describe the adjacent snapshot file.
pub(super) fn read_current_showfile_manifest_from_dir(
    show_data_dir: &Path,
) -> Result<ShowfileManifest, String> {
    let manifest_path = show_data_dir.join(SHOWFILE_MANIFEST_FILENAME);
    let manifest = read_manifest_file(&manifest_path)?;

    let snapshot_path = showfile_snapshot_path_in_dir(show_data_dir);
    let (snapshot_size_bytes, snapshot_modified_at_unix_nanos) =
        snapshot_file_identity(&snapshot_path)?;
    if snapshot_size_bytes != manifest.snapshot.snapshot_size_bytes {
        return Err(format!(
            "stale showfile manifest {}: expected snapshot size {}, found {}",
            manifest_path.display(),
            manifest.snapshot.snapshot_size_bytes,
            snapshot_size_bytes
        ));
    }
    if snapshot_modified_at_unix_nanos != manifest.snapshot.snapshot_modified_at_unix_nanos {
        return Err(format!(
            "stale showfile manifest {}: expected snapshot modification time {}, found {}",
            manifest_path.display(),
            manifest.snapshot.snapshot_modified_at_unix_nanos,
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
