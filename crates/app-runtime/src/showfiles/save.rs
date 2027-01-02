// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Snapshot collection, durable save promotion, and clean-baseline tracking.

use nightfall_show_assets::prelude::*;

use super::*;

/// What a finished [`ShowSaveJob`] returns, for the engine thread to record in the world.
pub(super) struct ShowSaveOutcome {
    /// Clean baseline matching the save exactly.
    pub(super) baseline: ShowfileCleanSnapshotHash,
    /// Show-relative names of files the save left out, because a show cannot store their names.
    pub(super) left_out: Vec<String>,
}

/// Saves the show under a name from its own copy of the show, so it can run on another thread.
pub(super) struct ShowSaveJob {
    snapshot: ShowfileSnapshot,
    showfile_name: Option<String>,
    id: Option<ShowfileId>,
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
            id: None,
            retention: showfile_save_state.showfile_settings.as_deref().map_or(
                nightfall_showfile::DEFAULT_SHOWFILE_BACKUP_RETENTION,
                |settings| settings.backup_retention,
            ),
        }
    }

    /// Pin an in-place save to the origin world even when a name is reused.
    pub(super) fn for_show(mut self, id: Option<ShowfileId>) -> Self {
        self.id = id;
        self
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

    /// Copies the library files into the show's working draft now instead of during [`Self::run`].
    ///
    /// Call it before running the save on another thread. The user can replace or delete library
    /// files meanwhile, and the show needs the contents it was using when the save was asked for.
    pub(super) fn copy_library_files(&mut self, assets: &ShowAssets) {
        library_files::copy_missing(&std::mem::take(&mut self.library_files), assets);
    }

    /// Stage Save As separately so a failed save or a concurrent name claim
    /// cannot replace the open show's files or switch its active draft.
    pub(super) fn save_as(self) -> Result<ShowSaveOutcome, String> {
        let root = showfile_library_root_path()?;
        let name = showfile_name_stem(self.showfile_name.as_deref())?;
        let staged = tempfile::tempdir_in(&root).map_err(|error| error.to_string())?;
        let draft = draft_dir_in_show(staged.path());
        draft::copy_into_draft(&show_data_dir_path()?, &draft, staged.path())?;
        let outcome = self.write(staged.path(), &draft)?;
        let folder = library::Library::open(&root)?.publish(staged.path(), &name, None)?;
        nightfall::set_active_show_data_dir(draft_dir_in_show(&folder));
        Ok(outcome)
    }

    /// Writes the draft and publishes it as the show's newest save.
    ///
    /// The show first takes its own copy of each library file it uses and doesn't hold yet.
    pub(super) fn run(self) -> Result<ShowSaveOutcome, String> {
        let draft_dir = prepare_working_draft_for_save(self.showfile_name.as_deref(), self.id)?;
        let saved_dir = draft_dir.parent().ok_or("The draft has no show folder.")?;
        self.write(saved_dir, &draft_dir)
    }

    /// Publish to the exact folder selected for this save, even if the display name changes.
    fn write(
        self,
        saved_dir: &std::path::Path,
        draft_dir: &std::path::Path,
    ) -> Result<ShowSaveOutcome, String> {
        let Self {
            mut snapshot,
            retention,
            library_files,
            unused_profiles,
            ..
        } = self;
        // Rewriting the draft for this save drops the save it was based on, so read it first.
        let based_on = manifest::draft_base_revision(draft_dir);
        let assets = ShowAssets::at(draft_dir);
        library_files::copy_missing(&library_files, &assets);
        normalize_scene_object_model_paths_for_showfile(&mut snapshot.scene_objects, &assets);
        let saved_hash = hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata)?;
        let encoded = super::snapshot::EncodedSnapshot::new(&snapshot)?;
        replace_working_draft_with_saved_snapshot(&encoded, draft_dir, saved_hash)?;

        let revisions::Saved { revision, left_out } = revisions::save(
            saved_dir,
            draft_dir,
            &encoded,
            saved_hash,
            based_on,
            retention,
            &unused_profiles,
        )?;
        if let Err(error) = manifest::set_draft_base_revision(draft_dir, &revision) {
            tracing::warn!("The draft does not record the save it belongs to: {error}");
        }
        tracing::debug!("Saved {} as {revision}", saved_dir.display());
        Ok(ShowSaveOutcome {
            baseline: ShowfileCleanSnapshotHash {
                hash: Some(saved_hash),
                metadata: snapshot.metadata,
            },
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
    saved_dir: &std::path::Path,
    settings_registry: Option<&SettingsRegistry>,
) -> Result<(), String> {
    match read_showfile_snapshot_from_path(saved_dir) {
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

    world
        .get_resource_or_init::<CurrentShowfile>()
        .bind_draft()?;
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
    let saved_dir = save_folder(showfile_name, state::mounted_show_id()?)?;
    // A copy received from a primary sits inside the show's folder in the failover folder. It is
    // the saved state of that show until this computer saves the show itself.
    let received_copy = nightfall::show_storage_is_failover()
        && !revisions::managed(&saved_dir)
        && source != draft_dir_in_show(&saved_dir)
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
                    &saved_dir,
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
