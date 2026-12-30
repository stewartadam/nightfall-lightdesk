// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Snapshot collection, durable save promotion, and clean-baseline tracking.

use super::*;

/// What a finished [`ShowSaveJob`] returns, for the engine thread to record in the world.
pub(super) struct ShowSaveOutcome {
    /// Clean baseline matching the save exactly.
    pub(super) baseline: ShowfileCleanSnapshotHash,
    /// Draft the show was saved from.
    pub(super) draft_dir: std::path::PathBuf,
    /// Files of the draft that the save stores, which the draft no longer needs a copy of.
    pub(super) stored_assets: Vec<assets::StoredAsset>,
    /// Show-relative names of files the save left out, because a show cannot store their names.
    pub(super) left_out: Vec<String>,
}

/// Saves the show under a name from its own copy of the show, so it can run on another thread.
pub(super) struct ShowSaveJob {
    snapshot: ShowfileSnapshot,
    showfile_name: Option<String>,
    retention: u32,
    /// Library files the show uses, which the save copies into the show.
    library_files: library_files::LibraryFiles,
    /// Fixture profiles the show holds and doesn't use.
    unused_profiles: library_files::UnusedProfiles,
}

impl ShowSaveJob {
    /// Captures the show to save under `showfile_name`.
    pub(super) fn new(
        showfile_save_state: &ShowfileSaveState,
        showfile_name: Option<&str>,
    ) -> Self {
        let mut snapshot = snapshot_from_save_state(showfile_save_state);
        snapshot.metadata = current_showfile_metadata();
        let library_files = match nightfall::nightfall_data_dir() {
            Some(data_dir) => library_files::fx_modules(&snapshot, &data_dir),
            None => library_files::LibraryFiles::new(),
        };
        Self {
            library_files,
            unused_profiles: Default::default(),
            snapshot,
            showfile_name: showfile_name.map(str::to_string),
            retention: showfile_save_state.showfile_settings.as_deref().map_or(
                nightfall_showfile::DEFAULT_SHOWFILE_BACKUP_RETENTION,
                |settings| settings.backup_retention,
            ),
        }
    }

    /// Adds the library files of the fixture profiles the show uses to the files the save copies,
    /// and records which profiles the show holds without using them.
    #[cfg(feature = "fixture-library")]
    pub(super) fn with_fixture_profiles(
        mut self,
        library: &nightfall_fixture_library::manager::FixtureLibraryManager,
    ) -> Self {
        let (files, unused) = library_files::fixture_profiles(&self.snapshot, library);
        self.library_files.extend(files);
        self.unused_profiles = unused;
        self
    }

    /// Copies the library files the show uses into `draft` on the calling thread.
    ///
    /// A save that runs in the background calls this on the engine thread first, because the
    /// write thread only reads the draft's assets.
    pub(super) fn copy_library_files(&mut self, draft: &std::path::Path) {
        library_files::copy_missing(&std::mem::take(&mut self.library_files), draft);
    }

    /// Writes the draft and publishes it as the show's newest save.
    ///
    /// The show first takes its own copy of each library file it uses and doesn't hold yet,
    /// unless [`Self::copy_library_files`] already made the copies. The draft keeps its assets
    /// until the engine thread calls [`assets::share_saved_assets`], because systems can read,
    /// add and delete those files while this runs.
    pub(super) fn run(self) -> Result<ShowSaveOutcome, String> {
        let name = self.showfile_name.as_deref();
        let draft_dir = prepare_working_draft_for_save(name)?;
        let folder = showfile_dir_path(name)?;
        self.write(&folder, draft_dir, false)
    }

    /// Write into an unpublished show folder without changing the open draft.
    pub(super) fn stage(self, folder: &std::path::Path) -> Result<ShowSaveOutcome, String> {
        let draft = draft_dir_in_show(folder);
        draft::copy_active_draft_to(&draft)?;
        self.write(folder, draft, true)
    }

    /// Write the same revision for both kinds of save. A staged save can still fail if the
    /// draft cannot record its base, while a live revision is already published at that point.
    fn write(
        self,
        saved_dir: &std::path::Path,
        draft_dir: std::path::PathBuf,
        staged: bool,
    ) -> Result<ShowSaveOutcome, String> {
        let Self {
            mut snapshot,
            retention,
            library_files,
            unused_profiles,
            ..
        } = self;
        // Rewriting the draft for this save drops the save it was based on, so read it first.
        let based_on = manifest::draft_base_revision(&draft_dir);
        library_files::copy_missing(&library_files, &draft_dir);
        normalize_scene_object_model_paths_for_showfile(&mut snapshot.scene_objects, &draft_dir);
        let saved_hash = hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata)?;
        let encoded = super::snapshot::EncodedSnapshot::new(&snapshot)?;
        replace_working_draft_with_saved_snapshot(&encoded, &draft_dir, saved_hash)?;

        let revisions::Saved {
            revision,
            stored_assets,
            left_out,
        } = revisions::save(
            saved_dir,
            &draft_dir,
            &encoded,
            saved_hash,
            based_on,
            retention,
            &unused_profiles,
        )?;
        if let Err(error) = manifest::set_draft_base_revision(&draft_dir, &revision) {
            if staged {
                return Err(error);
            }
            tracing::warn!("The draft does not record the save it belongs to: {error}");
        }
        tracing::debug!("Saved {} as {revision}", saved_dir.display());
        Ok(ShowSaveOutcome {
            baseline: ShowfileCleanSnapshotHash {
                hash: Some(saved_hash),
                metadata: snapshot.metadata,
            },
            draft_dir,
            stored_assets,
            left_out,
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
