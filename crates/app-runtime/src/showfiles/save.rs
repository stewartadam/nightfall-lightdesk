// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Save the current show and remember its contents so later edits count as unsaved.

use std::{io, path::Path};

use nightfall_show_assets::prelude::*;
use nightfall_showfile_storage::{
    Assets, BasedOn, PreparedDraft, RevisionContents, SaveParams, ShowStorageWriter,
    snapshot_hash_label,
};

use super::*;
use super::{
    assets::{is_unused, missing_assets, used_assets},
    library_files::{CopyUse, UnusedProfiles},
    snapshot::{EncodedSnapshot, parse_compressed_snapshot},
};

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
        library_files::copy_missing(&self.library_files, assets);
        normalize_scene_object_model_paths_for_showfile(&mut self.snapshot.scene_objects, assets);
        let saved_hash =
            hash_showfile_snapshot_with_metadata(&self.snapshot, &self.snapshot.metadata)?;
        let encoded = EncodedSnapshot::new(&self.snapshot)?;
        let Saved { revision, left_out } = save_revision(
            saved_dir,
            replacement,
            &encoded,
            saved_hash,
            self.retention,
            &self.unused_profiles,
        )?;
        if let Err(error) = nightfall_showfile_storage::set_draft_base_revision(
            &draft_dir_in_show(saved_dir),
            &revision,
        ) {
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

/// Save an encoded snapshot together with the assets it uses, and return the revision's ID.
///
/// The save is parsed back from disk before it is published, and earlier saves beyond
/// `retention` expire only after that.
pub(super) fn publish_snapshot(
    storage: &mut ShowStorageWriter,
    encoded: &EncodedSnapshot<'_>,
    state_hash: &str,
    assets: Assets,
    based_on: Option<BasedOn>,
    retention: u32,
    replacement: Option<PreparedDraft>,
) -> Result<String, String> {
    let snapshot = encoded.snapshot();
    validate_showfile_asset_versions(snapshot)?;
    storage
        .publish_with_draft(
            RevisionContents {
                snapshot: encoded.bytes(),
                assets,
            },
            SaveParams {
                showfile_version: snapshot.metadata.showfile_version,
                nightfall_version: &snapshot.metadata.nightfall_version,
                state_hash,
                saved_at_ms: None,
                based_on,
            },
            retention,
            replacement,
            |bytes| {
                parse_compressed_snapshot(bytes, "the new save")
                    .map(drop)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
            },
        )
        .map_err(|e| e.to_string())
}

/// What [`save_revision`] did.
pub(super) struct Saved {
    /// ID of the new revision.
    pub(super) revision: String,
    /// Show-relative names of files the save left out, because a show cannot store their names.
    pub(super) left_out: Vec<String>,
}

/// Record the draft's base before replacing its snapshot. If publication fails, an
/// in-place save leaves the edits recoverable. A staged replacement stays private.
///
/// Assets the show refers to but no longer has are reported and left out, so they never keep an
/// operator from saving. Earlier saves beyond `retention` and assets nothing uses any more are
/// removed only after the new save and any replacement draft are in place.
///
/// Library copies that the show no longer uses are left out of the save. The draft keeps them, so
/// that undo can bring back what used them.
pub(super) fn save_revision(
    root: &Path,
    replacement: Option<PreparedDraft>,
    encoded: &EncodedSnapshot<'_>,
    hash: u64,
    retention: u32,
    unused_profiles: &UnusedProfiles,
) -> Result<Saved, String> {
    let snapshot = encoded.snapshot();
    // Save As writes a temporary draft. Its files already belong to the destination show.
    let draft = replacement
        .as_ref()
        .map_or_else(|| draft_dir_in_show(root), PreparedDraft::staging_dir);
    let based_on = nightfall_showfile_storage::draft_base_revision(&draft);
    snapshot::write_encoded_snapshot_to_dir(encoded, &draft, hash, Some(hash))?;
    let assets = ShowAssets::preparing(&draft, root);
    // This takes the show's writer lock itself, so it runs before the storage is opened.
    let mut left_out = assets
        .change(|writer| writer.store_loose_files())
        .map_err(|error| format!("Cannot store the show's files: {error}"))?;
    let mut storage = ShowStorageWriter::open(root)
        .map_err(|error| format!("Cannot open the show for saving: {error}"))?;

    // No file can be added while the storage is open for writing, so nothing that this list
    // lacks can be mistaken for unused below.
    let stored = assets
        .stored()
        .map_err(|error| format!("Cannot read the show's files: {error}"))?;
    let used = used_assets(snapshot);
    left_out.retain(|name| !is_unused(&used, name));
    let copies = CopyUse::new(snapshot, unused_profiles);
    let assets: Assets = stored
        .iter()
        .filter(|(name, asset)| {
            !is_unused(&used, name)
                && !copies.is_unused_copy(name, asset)
                && storage.assets().path(asset).is_ok()
        })
        .map(|(name, asset)| (name.clone(), asset.clone()))
        .collect();
    let missing = missing_assets(snapshot, &assets);
    if !missing.is_empty() {
        tracing::warn!(
            "Saved the show without missing assets: {}",
            missing.join(", ")
        );
    }

    let based_on = based_on.map(|revision| BasedOn { revision });
    let id = publish_snapshot(
        &mut storage,
        encoded,
        &snapshot_hash_label(hash),
        assets,
        based_on,
        retention,
        replacement,
    )?;
    // Undo can bring back assets that only the draft still refers to.
    let pinned = stored.into_values().map(|asset| asset.file).collect();
    if let Err(error) = storage.collect(pinned) {
        tracing::warn!("Kept unused show assets: {error}");
    }
    Ok(Saved {
        revision: id,
        left_out,
    })
}

#[cfg(test)]
mod tests;
