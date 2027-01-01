// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Create, copy, save and discard working drafts.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use bevy_ecs::{prelude::*, system::SystemParam};
use bevy_state::state::State;
use nightfall_engine::prelude::AppState;
use nightfall_show_assets::prelude::*;
use nightfall_showfile_storage::{PreparedDraft, storable_name};

use super::{
    CurrentShowfile, InitialShowfileAsset, ShowfileCleanSnapshotHash, ShowfileSaveState,
    ShowfileSnapshot,
    assets::{normalize_scene_object_model_paths_for_showfile, paths_refer_to_same_file},
    background::{ShowfileSaveJob, ShowfileSaver},
    current_showfile_metadata,
    draft_mount::PendingDraftMount,
    manifest::{read_current_showfile_manifest_from_dir, snapshot_hash_label},
    paths::{show_data_dir_path, showfile_draft_dir_path, showfile_snapshot_path_in_dir},
    snapshot::{
        hash_showfile_snapshot_with_metadata, write_showfile_snapshot_with_manifest_to_dir,
    },
    snapshot_from_save_state, snapshot_from_world, update_clean_snapshot_hash,
};

/// Result of a draft save attempt after comparing runtime state to the clean baseline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DraftSaveOutcome {
    /// Runtime state and the mounted draft already match the clean snapshot.
    SkippedClean,
    /// Runtime state is clean, but the draft files were rewritten to match the clean baseline.
    NormalizedCleanDraft,
    /// Runtime state differs from the clean snapshot and was preserved as a dirty draft.
    SavedDirtyDraft,
    /// No show is open, so there is no draft to save. The world a fresh process starts with, or
    /// the one left after closing a show, holds nothing but defaults.
    NoShowOpen,
}

/// The outcome of a [`DraftSaveJob`] with the clean baseline that applies after it.
pub(super) type DraftSaveResult = Result<(DraftSaveOutcome, ShowfileCleanSnapshotHash), String>;

/// The open show's working draft, with everything a system needs to save it without a client
/// asking: on a timer, when the last client leaves, and when the backend stops.
#[derive(SystemParam)]
pub(crate) struct OpenShowDraft<'w, 's> {
    save_state: ShowfileSaveState<'w, 's>,
    current_showfile: Res<'w, CurrentShowfile>,
    app_state: Res<'w, State<AppState>>,
    pub(crate) saver: ShowfileSaver<'w>,
}

impl OpenShowDraft<'_, '_> {
    /// Saves the open show's draft before returning, when it differs from its clean snapshot.
    ///
    /// Waits for a write that is still running first, so nothing is left to write afterwards.
    /// Use it only where the world is about to go away. See [`save_draft_showfile_if_dirty`].
    pub(crate) fn save_if_dirty(&mut self) -> Result<DraftSaveOutcome, String> {
        self.saver.finish();
        let result = save_draft_showfile_if_dirty(
            &self.save_state,
            self.app_state.get(),
            self.current_showfile.name(),
            &self.saver.clean_snapshot_hash,
        );
        self.saver.record_draft(result)
    }

    /// Starts saving the open show's draft in the background, when it differs from its clean
    /// snapshot.
    ///
    /// Does nothing while another write is running, because that one just captured the show.
    pub(crate) fn start_saving_if_dirty(&mut self) {
        if self.saver.is_active() || *self.app_state.get() != AppState::Ready {
            return;
        }
        let name = self.current_showfile.name();
        if !working_draft_is_active(name) {
            let _ = self.save_if_dirty();
            return;
        }
        let job = DraftSaveJob::new(&self.save_state, name, &self.saver.clean_snapshot_hash);
        self.saver.start(ShowfileSaveJob::Draft(job), None);
    }
}

/// Returns whether the show's working draft is the active show folder.
///
/// Only then can a write run in the background: it changes files in place and leaves the active
/// show folder alone. Other writes first copy the active folder and then switch to the copy.
pub(super) fn working_draft_is_active(showfile_name: Option<&str>) -> bool {
    show_data_dir_path()
        .and_then(|active| {
            Ok(paths_refer_to_same_file(
                &active,
                &showfile_draft_dir_path(showfile_name)?,
            ))
        })
        .unwrap_or(false)
}

/// Ensure the save has a working draft. Save As copies the open show and mounts the
/// copy before the new revision is written. Saving in place keeps the current mount.
pub(super) fn ensure_draft_mounted_for_save(
    showfile_name: Option<&str>,
) -> Result<PathBuf, String> {
    let draft_dir = showfile_draft_dir_path(showfile_name)?;
    let active_dir = show_data_dir_path()?;
    if paths_refer_to_same_file(&active_dir, &draft_dir) {
        std::fs::create_dir_all(&draft_dir).map_err(|error| {
            format!(
                "failed to create working draft directory {}: {}",
                draft_dir.display(),
                error
            )
        })?;
        return Ok(draft_dir);
    }

    copy_and_mount_draft(&active_dir, &draft_dir, |_| Ok(()))?;
    Ok(draft_dir)
}

/// Copy the source snapshot and assets into a temporary draft, apply `edit_copy`,
/// then install and mount the copy at `target`. An error leaves the current mount unchanged.
///
/// The mount lock waits for active uploads before copying. Uploads still receiving data
/// when the mount changes are rejected before they can write to the new draft.
fn copy_and_mount_draft(
    source: &Path,
    target: &Path,
    edit_copy: impl FnOnce(&PreparedDraft) -> Result<(), String>,
) -> Result<(), String> {
    let show = target.parent().ok_or("Missing show directory")?;
    let draft = PreparedDraft::for_checkout(show).map_err(|e| e.to_string())?;
    nightfall::install_show_mount(
        Some(target.to_owned()),
        nightfall::show_storage_is_failover(),
        || {
            copy_show_files_into_draft(source, &draft)?;
            edit_copy(&draft)?;
            draft
                .commit()
                .map_err(|error| format!("Cannot install show: {error}"))
        },
    )
}

/// Save a draft for the target showfile if current state differs from the clean baseline.
///
/// Saves nothing unless a show is open. With no show open the world's showfile name is unset,
/// which is also how the show named "default" is stored, so a save would replace that show's
/// draft with an empty project.
pub(super) fn save_draft_showfile_if_dirty(
    showfile_save_state: &ShowfileSaveState,
    app_state: &AppState,
    showfile_name: Option<&str>,
    clean_snapshot_hash: &ShowfileCleanSnapshotHash,
) -> DraftSaveResult {
    if *app_state != AppState::Ready {
        return Ok((DraftSaveOutcome::NoShowOpen, clean_snapshot_hash.clone()));
    }
    DraftSaveJob::new(showfile_save_state, showfile_name, clean_snapshot_hash).run()
}

/// Saves the working draft from its own copy of the show, so it can run on another thread.
pub(super) struct DraftSaveJob {
    snapshot: ShowfileSnapshot,
    showfile_name: Option<String>,
    clean: ShowfileCleanSnapshotHash,
}

impl DraftSaveJob {
    /// Captures the show and the baseline to compare it with.
    pub(super) fn new(
        showfile_save_state: &ShowfileSaveState,
        showfile_name: Option<&str>,
        clean_snapshot_hash: &ShowfileCleanSnapshotHash,
    ) -> Self {
        Self {
            snapshot: snapshot_from_save_state(showfile_save_state),
            showfile_name: showfile_name.map(str::to_string),
            clean: clean_snapshot_hash.clone(),
        }
    }

    /// Writes the draft unless the show and its draft already match the clean baseline.
    pub(super) fn run(self) -> DraftSaveResult {
        let Self {
            mut snapshot,
            showfile_name,
            mut clean,
        } = self;
        let showfile_name = showfile_name.as_deref();
        let current_hash = hash_showfile_snapshot_with_metadata(&snapshot, &clean.metadata)?;
        if clean.hash == Some(current_hash) {
            normalize_clean_snapshot_hash_metadata(&mut clean, &snapshot)?;
            let clean_hash = clean.hash.ok_or_else(|| {
                "clean showfile hash was cleared while normalizing metadata".to_string()
            })?;
            if working_draft_matches_snapshot_hash(showfile_name, clean_hash) {
                return Ok((DraftSaveOutcome::SkippedClean, clean));
            }
            snapshot.metadata = clean.metadata.clone();
            save_draft_showfile_snapshot(&mut snapshot, showfile_name, clean_hash, clean_hash)?;
            return Ok((DraftSaveOutcome::NormalizedCleanDraft, clean));
        }

        snapshot.metadata = current_showfile_metadata();
        save_draft_showfile_snapshot(
            &mut snapshot,
            showfile_name,
            clean.hash.unwrap_or(current_hash),
            current_hash,
        )?;
        Ok((DraftSaveOutcome::SavedDirtyDraft, clean))
    }
}

/// Write the new world's snapshot and bundled files to a private draft. The show name
/// is claimed at mount time, so abandoning the world leaves the name available.
pub(crate) fn stage_new_show_draft(
    world: &mut World,
    showfile_name: Option<&str>,
    initial_assets: &[InitialShowfileAsset],
) -> Result<PendingDraftMount, String> {
    let mut snapshot = snapshot_from_world(world)?;
    snapshot.metadata = current_showfile_metadata();
    let snapshot_hash = hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata)?;
    super::paths::validate_new_showfile_name(showfile_name)?;
    let show_dir = super::paths::library_showfile_dir_path(showfile_name)?;
    let draft = PreparedDraft::new_show(&show_dir)
        .map_err(|error| format!("Cannot create new show: {error}"))?;
    let staged_draft = draft.staging_dir();
    let assets = ShowAssets::at(&staged_draft);
    assets
        .change(|writer| {
            initial_assets
                .iter()
                .try_for_each(|asset| writer.add_file(asset.relative_path, &asset.source_path))
        })
        .map_err(|error| format!("failed to install the bundled show assets: {error}"))?;
    normalize_scene_object_model_paths_for_showfile(&mut snapshot.scene_objects, &assets);
    write_showfile_snapshot_with_manifest_to_dir(
        &snapshot,
        &staged_draft,
        snapshot_hash,
        Some(snapshot_hash),
    )?;

    let mut clean = world
        .get_resource_mut::<ShowfileCleanSnapshotHash>()
        .ok_or_else(|| "showfile clean hash resource is missing".to_string())?;
    update_clean_snapshot_hash(&mut clean, &snapshot)?;
    Ok(PendingDraftMount::from_staged_draft(draft, false))
}

/// Write the already normalized snapshot without changing any hashed paths.
pub(super) fn replace_working_draft_with_saved_snapshot(
    encoded: &super::snapshot::EncodedSnapshot<'_>,
    draft_dir: &std::path::Path,
    snapshot_hash: u64,
) -> Result<(), String> {
    super::snapshot::write_encoded_snapshot_to_dir(
        encoded,
        draft_dir,
        snapshot_hash,
        Some(snapshot_hash),
    )
}

/// Promote an unversioned clean metadata baseline before writing clean draft files.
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

/// Save a draft snapshot to the single draft folder for the target showfile.
fn save_draft_showfile_snapshot(
    showfile_snapshot: &mut ShowfileSnapshot,
    showfile_name: Option<&str>,
    based_on_snapshot_hash: u64,
    draft_snapshot_hash: u64,
) -> Result<(), String> {
    let draft_dir = showfile_draft_dir_path(showfile_name)?;
    let active_dir = show_data_dir_path()?;
    if paths_refer_to_same_file(&active_dir, &draft_dir) {
        normalize_scene_object_model_paths_for_showfile(
            &mut showfile_snapshot.scene_objects,
            &ShowAssets::at(&draft_dir),
        );
        return write_showfile_snapshot_with_manifest_to_dir(
            showfile_snapshot,
            &draft_dir,
            draft_snapshot_hash,
            Some(based_on_snapshot_hash),
        );
    }

    copy_and_mount_draft(&active_dir, &draft_dir, |draft| {
        let temp_dir = draft.staging_dir();
        let assets = ShowAssets::preparing(&temp_dir, draft.asset_store_root());
        normalize_scene_object_model_paths_for_showfile(
            &mut showfile_snapshot.scene_objects,
            &assets,
        );
        write_showfile_snapshot_with_manifest_to_dir(
            showfile_snapshot,
            &temp_dir,
            draft_snapshot_hash,
            Some(based_on_snapshot_hash),
        )?;
        if let Err(error) = super::assets::remove_unreferenced_assets(showfile_snapshot, &assets) {
            tracing::warn!("Kept unused files in the draft: {error}");
        }
        Ok(())
    })?;

    tracing::debug!("Wrote draft showfile to {}", draft_dir.display());
    Ok(())
}

/// Return whether the draft sidecar describes the saved snapshot hash without parsing JSON.
fn working_draft_matches_snapshot_hash(showfile_name: Option<&str>, snapshot_hash: u64) -> bool {
    let Ok(draft_dir) = showfile_draft_dir_path(showfile_name) else {
        return false;
    };
    let expected_state_hash = snapshot_hash_label(snapshot_hash);
    read_current_showfile_manifest_from_dir(&draft_dir)
        .is_ok_and(|manifest| manifest.matches_clean_state_hash(&expected_state_hash))
}

/// Remove the draft folder of one of this computer's own showfiles when one exists. Drafts of a
/// failover pair's show are never discarded this way.
///
/// A show that was never saved consists of its draft alone, so its folder goes with it and its
/// name becomes free again.
pub(super) fn remove_draft_showfile(showfile_name: Option<&str>) -> Result<(), String> {
    let draft_dir = super::paths::library_showfile_draft_dir_path(showfile_name)?;
    if !draft_dir.exists() {
        return Ok(());
    }
    std::fs::remove_dir_all(&draft_dir).map_err(|error| {
        format!(
            "failed to remove showfile draft {}: {}",
            draft_dir.display(),
            error
        )
    })?;
    let show_dir = super::paths::library_showfile_dir_path(showfile_name)?;
    let unsaved = super::revisions::managed(&show_dir)
        && super::revisions::open(&show_dir).is_ok_and(|storage| {
            storage.newest().is_none()
                && storage.skipped().is_empty()
                && storage.damaged().is_empty()
        });
    if unsaved {
        std::fs::remove_dir_all(&show_dir).map_err(|error| {
            format!(
                "failed to remove unsaved show {}: {}",
                show_dir.display(),
                error
            )
        })?;
    }
    Ok(())
}

/// Copy a draft or standalone show into the prepared folder. A missing source creates
/// an empty draft. Files the asset store cannot name stay loose for the next save to report.
pub(super) fn copy_show_files_into_draft(
    source: &Path,
    prepared: &PreparedDraft,
) -> Result<(), String> {
    let draft = prepared.staging_dir();
    let copy = || -> io::Result<()> {
        fs::create_dir(&draft)?;
        if !source.exists() {
            return Ok(());
        }
        let snapshot = showfile_snapshot_path_in_dir(source);
        if let Some(name) = snapshot.file_name().filter(|_| snapshot.is_file()) {
            fs::copy(&snapshot, draft.join(name))?;
        }
        let left_out = ShowAssets::preparing(&draft, prepared.asset_store_root())
            .change(|writer| writer.add_all(&ShowAssets::at(source)))?;
        let mut unstorable = loose_files(source)?;
        unstorable.retain(|name| !storable_name(name));
        for name in &unstorable {
            let target = draft.join(name);
            target.parent().map_or(Ok(()), fs::create_dir_all)?;
            fs::copy(source.join(name), target)?;
        }
        for file in left_out {
            if !unstorable.iter().any(|name| file.starts_with(name)) {
                tracing::warn!("Copied the show without {file}");
            }
        }
        Ok(())
    };
    copy().map_err(|error| format!("Cannot copy the show at {}: {error}", source.display()))
}
