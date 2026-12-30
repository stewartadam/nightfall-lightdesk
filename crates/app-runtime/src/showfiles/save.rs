// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Snapshot collection, durable save promotion, and clean-baseline tracking.

use super::*;

/// What a completed save hands back to the running show.
pub(super) struct SavedShowfile {
    /// Clean baseline matching the save exactly.
    pub(super) baseline: ShowfileCleanSnapshotHash,
    /// Show-relative names of files the draft no longer holds, because the save stores them.
    pub(super) stored_assets: Vec<String>,
    /// Show-relative names of files the save left out, because a show cannot store their names.
    pub(super) left_out: Vec<String>,
}

/// Publish the prepared draft and return its exact clean baseline only after success.
pub(super) fn save_showfile(
    showfile_save_state: &mut ShowfileSaveState,
    showfile_name: Option<&str>,
) -> Result<SavedShowfile, String> {
    let mut showfile_snapshot = snapshot_from_save_state(showfile_save_state);
    showfile_snapshot.metadata = current_showfile_metadata();

    let draft_dir = prepare_working_draft_for_save(showfile_name)?;
    // Rewriting the draft for this save drops the save it was based on, so read it first.
    let based_on = manifest::draft_base_revision(&draft_dir);
    normalize_scene_object_model_paths_for_showfile(
        &mut showfile_snapshot.scene_objects,
        &draft_dir,
    );
    let saved_hash =
        hash_showfile_snapshot_with_metadata(&showfile_snapshot, &showfile_snapshot.metadata)?;
    let encoded = super::snapshot::EncodedSnapshot::new(&showfile_snapshot)?;
    replace_working_draft_with_saved_snapshot(&encoded, &draft_dir, saved_hash)?;

    let saved_dir = showfile_dir_path(showfile_name)?;
    let retention = showfile_save_state.showfile_settings.as_deref().map_or(
        nightfall_showfile::DEFAULT_SHOWFILE_BACKUP_RETENTION,
        |settings| settings.backup_retention,
    );
    let revisions::Saved { revision, left_out } = revisions::save(
        &saved_dir, &draft_dir, &encoded, saved_hash, based_on, retention,
    )?;
    if let Err(error) = manifest::set_draft_base_revision(&draft_dir, &revision) {
        tracing::warn!("The draft does not record the save it belongs to: {error}");
    }
    let stored_assets =
        assets::share_saved_assets(&saved_dir, &draft_dir).unwrap_or_else(|error| {
            tracing::warn!("Show saved with local draft assets: {error}");
            vec![]
        });
    tracing::debug!("Saved {} as {revision}", saved_dir.display());
    Ok(SavedShowfile {
        baseline: ShowfileCleanSnapshotHash {
            hash: Some(saved_hash),
            metadata: showfile_snapshot.metadata,
        },
        stored_assets,
        left_out,
    })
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
    match read_showfile_snapshot(showfile_name) {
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

/// Persists a newly created showfile as a recoverable draft before its first save.
pub(crate) fn persist_new_showfile_draft_from_world(
    world: &mut World,
    showfile_name: Option<&str>,
    initial_assets: &[InitialShowfileAsset],
) -> Result<(), String> {
    let mut snapshot = snapshot_from_world(world)?;
    snapshot.metadata = current_showfile_metadata();
    let snapshot_hash = hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata)?;
    save_initial_draft_showfile_snapshot(
        &mut snapshot,
        showfile_name,
        snapshot_hash,
        initial_assets,
    )?;

    let mut clean_snapshot_hash = world
        .get_resource_mut::<ShowfileCleanSnapshotHash>()
        .ok_or_else(|| "showfile clean hash resource is missing".to_string())?;
    update_clean_snapshot_hash(&mut clean_snapshot_hash, &snapshot)
}

/// Refreshes the clean snapshot hash after a fresh-world showfile bootstrap.
pub(crate) fn refresh_clean_snapshot_hash_after_showfile_bootstrap(
    world: &mut World,
    showfile_name: Option<&str>,
    source: &std::path::Path,
) -> Result<(), String> {
    let saved_dir = showfile_dir_path(showfile_name)?;
    // A copy received from a primary sits inside the show's folder in the failover folder. It is
    // the saved state of that show until this computer saves the show itself.
    let received_copy = nightfall::show_storage_is_failover()
        && !revisions::managed(&saved_dir)
        && source != showfile_draft_dir_path(showfile_name)?
        && source
            .parent()
            .is_some_and(|parent| assets::paths_refer_to_same_file(parent, &saved_dir));
    if received_copy || assets::paths_refer_to_same_file(source, &saved_dir) {
        refresh_clean_snapshot_hash_from_world(world)
    } else {
        if !world.contains_resource::<ShowfileCleanSnapshotHash>() {
            return Err("showfile clean hash resource is missing".to_string());
        }
        let result = world.resource_scope(
            |world, mut clean_snapshot_hash: Mut<ShowfileCleanSnapshotHash>| {
                update_clean_snapshot_hash_from_saved_show(
                    &mut clean_snapshot_hash,
                    showfile_name,
                    world.get_resource::<SettingsRegistry>(),
                )
            },
        );
        if let Err(error) = result {
            tracing::warn!(
                "Failed to update clean showfile hash after draft load: {}",
                error
            );
        }
        Ok(())
    }
}

/// Serializes a standalone world through the runtime showfile snapshot path.
pub(crate) fn serialize_showfile_snapshot_json_from_world(
    world: &mut World,
    last_saved_unix_sec: u64,
) -> Result<String, String> {
    let mut snapshot = snapshot_from_world(world)?;
    snapshot.metadata = ShowfileMetadata {
        last_saved_unix_sec,
        ..current_showfile_metadata()
    };
    serialize_showfile_snapshot_json(&snapshot)
}
