// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Runtime resources describing the active showfile and its clean snapshot baseline.

use std::hash::{Hash, Hasher};

use super::*;

/// Name of the showfile currently loaded in the runtime.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct CurrentShowfile {
    pub(super) name: Option<String>,
}

impl CurrentShowfile {
    /// Return the current named showfile, or `None` for the default showfile.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Set the current showfile name, normalizing `default` to the default showfile.
    pub fn set_name(&mut self, showfile_name: Option<&str>) -> Result<(), String> {
        self.name = current_showfile_name(showfile_name)?;
        Ok(())
    }
}

/// Hash of the clean showfile snapshot for dirty detection.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct ShowfileCleanSnapshotHash {
    pub(super) hash: Option<u64>,
    pub(super) metadata: ShowfileMetadata,
}

/// Decide what counts as an unsaved edit. Opening a show from its own folder
/// or receiving it from a primary starts with no edits. When the operator opens
/// a draft or an earlier save, compare it with the latest save.
pub(super) fn set_clean_baseline_after_load(
    world: &mut World,
    source: &std::path::Path,
    mount: &PendingDraftMount,
) -> Result<(), String> {
    let target = mount.draft_dir();
    let saved_dir = target.parent().ok_or("Missing show directory")?;
    // A copy received from a primary sits inside the show's folder in the failover folder. It is
    // the saved state of that show until this computer saves the show itself.
    let received_copy = mount.failover
        && !nightfall_showfile_storage::ShowStorage::is_show(saved_dir)
        && source != target
        && source
            .parent()
            .is_some_and(|parent| assets::paths_refer_to_same_file(parent, saved_dir));
    if received_copy || assets::paths_refer_to_same_file(source, saved_dir) {
        refresh_clean_snapshot_hash_from_world(world)
    } else {
        if !world.contains_resource::<ShowfileCleanSnapshotHash>() {
            return Err("showfile clean hash resource is missing".to_string());
        }
        let result = world.resource_scope(
            |world, mut clean_snapshot_hash: Mut<ShowfileCleanSnapshotHash>| {
                update_clean_hash_from_path(
                    &mut clean_snapshot_hash,
                    saved_dir,
                    world.get_resource::<SettingsRegistry>(),
                )
            },
        );
        if let Err(error) = result {
            tracing::warn!(
                "Could not read the saved show for comparison. The draft will count as changed: {}",
                error
            );
        }
        Ok(())
    }
}

/// Updates the clean snapshot hash resource from a snapshot that was loaded or saved.
pub(super) fn update_clean_snapshot_hash(
    clean_snapshot_hash: &mut ShowfileCleanSnapshotHash,
    snapshot: &ShowfileSnapshot,
) -> Result<(), String> {
    clean_snapshot_hash.metadata = snapshot.metadata.clone();
    clean_snapshot_hash.hash = Some(hash_showfile_snapshot_with_metadata(
        snapshot,
        &clean_snapshot_hash.metadata,
    )?);
    Ok(())
}

/// Updates the clean snapshot hash from the show's newest save on disk.
///
/// With a settings registry, the saved settings are first filled in the way loading them would,
/// so a show saved by an older build or one with fewer settings is not dirty as soon as it loads.
pub(super) fn update_clean_snapshot_hash_from_saved_show(
    clean_snapshot_hash: &mut ShowfileCleanSnapshotHash,
    showfile_name: Option<&str>,
    settings_registry: Option<&SettingsRegistry>,
) -> Result<(), String> {
    update_clean_hash_from_path(
        clean_snapshot_hash,
        &showfile_dir_path(showfile_name)?,
        settings_registry,
    )
}

/// Compare against the saved snapshot with settings defaults filled in. If the save
/// cannot be read, clear the baseline so the next edit is preserved.
pub(super) fn update_clean_hash_from_path(
    clean_snapshot_hash: &mut ShowfileCleanSnapshotHash,
    path: &std::path::Path,
    settings_registry: Option<&SettingsRegistry>,
) -> Result<(), String> {
    match read_showfile_snapshot_from_path(path) {
        Ok(mut snapshot) => {
            if let Some(registry) = settings_registry {
                snapshot.settings = registry.canonical_saved(&snapshot.settings);
            }
            update_clean_snapshot_hash(clean_snapshot_hash, &snapshot)
        }
        Err(error) => {
            clean_snapshot_hash.hash = None;
            clean_snapshot_hash.metadata = ShowfileMetadata::default();
            Err(error)
        }
    }
}

/// Refreshes the clean snapshot hash resource from the current world state.
pub(crate) fn refresh_clean_snapshot_hash_from_world(world: &mut World) -> Result<(), String> {
    let snapshot = snapshot_from_world(world)?;
    let mut clean_snapshot_hash = world
        .get_resource_mut::<ShowfileCleanSnapshotHash>()
        .ok_or_else(|| "showfile clean hash resource is missing".to_string())?;
    update_clean_snapshot_hash(&mut clean_snapshot_hash, &snapshot)
}

/// Recalculate the hash for a show that predates versioned metadata so the next
/// autosave can recognize an unchanged draft.
pub(super) fn normalize_clean_snapshot_hash_metadata(
    clean_snapshot_hash: &mut ShowfileCleanSnapshotHash,
    showfile_snapshot: &ShowfileSnapshot,
) -> Result<(), String> {
    if clean_snapshot_hash.metadata.showfile_version != 0 {
        return Ok(());
    }

    let metadata = current_showfile_metadata();
    let hash = hash_showfile_snapshot_with_metadata(showfile_snapshot, &metadata)?;
    clean_snapshot_hash.metadata = metadata;
    clean_snapshot_hash.hash = Some(hash);
    Ok(())
}
/// Hash a showfile snapshot after replacing volatile save metadata with a stable baseline.
///
/// The hash covers a canonical JSON form with every object's keys sorted, so two snapshots of
/// identical state hash the same even when a persisted `HashMap` iterates in a different order.
pub(crate) fn hash_showfile_snapshot_with_metadata(
    snapshot: &ShowfileSnapshot,
    metadata: &ShowfileMetadata,
) -> Result<u64, String> {
    let to_value = |value: Result<serde_json::Value, serde_json::Error>| {
        value.map_err(|error| format!("failed to serialize showfile json: {error}"))
    };
    let mut value = to_value(serde_json::to_value(snapshot))?;
    let serde_json::Value::Object(fields) = &mut value else {
        return Err("failed to serialize showfile json: snapshot is not an object".to_string());
    };
    fields.insert(
        "metadata".to_string(),
        to_value(serde_json::to_value(metadata))?,
    );
    value.sort_all_objects();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.to_string().hash(&mut hasher);
    Ok(hasher.finish())
}
