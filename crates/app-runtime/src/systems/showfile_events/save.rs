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
    /// Draft the show was saved from.
    pub(super) draft_dir: std::path::PathBuf,
    /// Files of the draft that the save stores, which the draft no longer needs a copy of.
    pub(super) stored_media: Vec<history::StoredMedia>,
}

/// A save with its own copy of the show, so it can run without the world.
pub(super) struct SavedShowWrite {
    snapshot: ShowfileSnapshot,
    showfile_name: Option<String>,
    retention: u32,
}

impl SavedShowWrite {
    /// Captures the show to save under `showfile_name`.
    pub(super) fn new(
        showfile_save_state: &ShowfileSaveState,
        showfile_name: Option<&str>,
    ) -> Self {
        let mut snapshot = snapshot_from_save_state(showfile_save_state);
        snapshot.metadata = current_showfile_metadata();
        Self {
            snapshot,
            showfile_name: showfile_name.map(str::to_string),
            retention: showfile_save_state.showfile_settings.as_deref().map_or(
                nightfall_showfile::DEFAULT_SHOWFILE_BACKUP_RETENTION,
                |settings| settings.backup_retention,
            ),
        }
    }

    /// Writes the draft and publishes it as the show's newest save.
    ///
    /// The draft keeps its media until the engine thread calls [`history::bind_saved`], because
    /// systems can read, add and delete those files while this runs.
    pub(super) fn write(self) -> Result<SavedShowfile, String> {
        let Self {
            mut snapshot,
            showfile_name,
            retention,
        } = self;
        let showfile_name = showfile_name.as_deref();
        let draft_dir = prepare_working_draft_for_save(showfile_name)?;
        normalize_scene_object_model_paths_for_showfile(&mut snapshot.scene_objects, &draft_dir);
        let saved_hash = hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata)?;
        let encoded = nightfall_showfile_history::EncodedSnapshot::new(&snapshot)?;
        replace_working_draft_with_saved_snapshot(&encoded, &draft_dir, saved_hash)?;

        let saved_dir = showfile_dir_path(showfile_name)?;
        let (revision, stored_media) =
            history::save(&saved_dir, &draft_dir, &encoded, saved_hash, retention)?;
        if let Err(error) = manifest::set_draft_base_revision(&draft_dir, &revision) {
            tracing::warn!("The draft does not record the save it belongs to: {error}");
        }
        tracing::debug!("Saved {} as {revision}", saved_dir.display());
        Ok(SavedShowfile {
            baseline: ShowfileCleanSnapshotHash {
                hash: Some(saved_hash),
                metadata: snapshot.metadata,
            },
            draft_dir,
            stored_media,
        })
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
    if assets::paths_refer_to_same_file(source, &showfile_dir_path(showfile_name)?) {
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
