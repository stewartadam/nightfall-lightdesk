// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Save the current show and remember its contents so later edits count as unsaved.

use std::path::Path;

use nightfall_show_assets::prelude::*;
use nightfall_showfile_storage::PreparedDraft;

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

    /// Copies the library files into the show's working draft now instead of during [`Self::run`].
    ///
    /// Call it before running the save on another thread. The user can replace or delete library
    /// files meanwhile, and the show needs the contents it was using when the save was asked for.
    pub(super) fn copy_library_files(&mut self, assets: &ShowAssets) {
        library_files::copy_missing(&std::mem::take(&mut self.library_files), assets);
    }

    /// Save the show in its current folder, including when the show belongs to a failover pair.
    pub(super) fn run(self) -> Result<ShowSaveOutcome, String> {
        let show = showfile_dir_path(self.showfile_name.as_deref())?;
        self.save_to(&show, nightfall::show_storage_is_failover())
    }

    /// Save under a new name in this computer's library, even when the original
    /// show came from a primary. Keep the original show's files available on failure.
    pub(super) fn save_as(self) -> Result<ShowSaveOutcome, String> {
        let show = library_showfile_dir_path(self.showfile_name.as_deref())?;
        self.save_to(&show, false)
    }

    /// Save in place when the open draft belongs to `show`. Otherwise give
    /// `show` a copy of the open show's files and switch to it after saving.
    fn save_to(self, show: &Path, failover: bool) -> Result<ShowSaveOutcome, String> {
        let source = show_data_dir_path()?;
        let draft_dir = draft_dir_in_show(show);
        if assets::paths_refer_to_same_file(&source, &draft_dir) {
            return self.write_revision(show, &ShowAssets::at(&draft_dir), None);
        }

        // Wait for uploads already writing so the copy includes their files.
        let draft = PreparedDraft::for_checkout(show).map_err(|error| error.to_string())?;
        let uploads = nightfall::pause_asset_uploads();
        let assets = ShowAssets::at(&source)
            .copy_to_show(&draft)
            .map_err(|error| format!("Cannot copy files from {}: {error}", source.display()))?;
        let saved = if draft.creates_show() {
            // Finish the entire show before taking its name in the library.
            let saved = self.write_revision(draft.asset_store_root(), &assets, None)?;
            draft
                .commit()
                .map_err(|error| format!("Cannot create show: {error}"))?;
            saved
        } else {
            // The destination may have unsaved edits. Replace its draft and save together.
            self.write_revision(show, &assets, Some(draft))?
        };
        uploads.switch_show_storage(Some(draft_dir), failover);
        Ok(saved)
    }

    /// Write the same show data to the draft and the new save. When saving in
    /// place, record which earlier save the operator opened. A copy has no
    /// earlier save of its own to refer to.
    fn write_revision(
        mut self,
        saved_dir: &Path,
        assets: &ShowAssets,
        replacement: Option<PreparedDraft>,
    ) -> Result<ShowSaveOutcome, String> {
        let draft_dir = replacement
            .as_ref()
            .map_or_else(|| draft_dir_in_show(saved_dir), PreparedDraft::staging_dir);
        library_files::copy_missing(&self.library_files, assets);
        normalize_scene_object_model_paths_for_showfile(&mut self.snapshot.scene_objects, assets);
        let saved_hash =
            hash_showfile_snapshot_with_metadata(&self.snapshot, &self.snapshot.metadata)?;
        let encoded = snapshot::EncodedSnapshot::new(&self.snapshot)?;
        let based_on = manifest::draft_base_revision(&draft_dir);
        replace_working_draft_with_saved_snapshot(&encoded, &draft_dir, saved_hash)?;
        let revisions::Saved { revision, left_out } = revisions::save(
            saved_dir,
            replacement,
            &encoded,
            saved_hash,
            based_on,
            self.retention,
            &self.unused_profiles,
        )?;
        if let Err(error) =
            manifest::set_draft_base_revision(&draft_dir_in_show(saved_dir), &revision)
        {
            tracing::warn!("The draft does not record the save it belongs to: {error}");
        }
        tracing::debug!("Saved {} as {revision}", saved_dir.display());
        Ok(ShowSaveOutcome {
            baseline: ShowfileCleanSnapshotHash {
                hash: Some(saved_hash),
                metadata: self.snapshot.metadata,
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
