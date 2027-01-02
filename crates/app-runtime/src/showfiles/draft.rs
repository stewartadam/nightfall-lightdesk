// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Keep unsaved edits in each show's working draft so they can be recovered later.

use bevy_ecs::{prelude::*, system::SystemParam};
use bevy_state::state::State;
use nightfall_engine::prelude::AppState;
use nightfall_show_assets::prelude::*;
use nightfall_showfile_storage::{
    PreparedDraft, read_current_showfile_manifest_from_dir, snapshot_hash_label,
};

use super::{
    CurrentShowfile, DecodedShowfile, InitialShowfileAsset, ShowfileCleanSnapshotHash,
    ShowfileSaveState, ShowfileSnapshot, assets,
    assets::{normalize_scene_object_model_paths_for_showfile, paths_refer_to_same_file},
    background::{ShowfileSaveJob, ShowfileSaver},
    current_showfile_metadata,
    draft_mount::PendingDraftMount,
    hash_showfile_snapshot_with_metadata,
    paths::{
        draft_destination_for_load, show_data_dir_path, showfile_dir_path, showfile_draft_dir_path,
    },
    read_and_validate_showfile, read_showfile_snapshot_from_path, snapshot,
    snapshot::write_showfile_snapshot_with_manifest_to_dir,
    snapshot_from_save_state, snapshot_from_world,
    state::normalize_clean_snapshot_hash_metadata,
    update_clean_snapshot_hash,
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
/// Only the open draft can be saved in the background. Copying another
/// show's files must wait for uploads before it can start.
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

/// Write the first draft of `showfile_name` with the show data from `world` and
/// the files in `initial_assets`. Keep it in a temporary folder until the show
/// opens so a failed attempt leaves the name available.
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

/// Write the current edits to the working draft of `showfile_name`. When saving a
/// draft under another name, give the copy its own files. The original show
/// stays open for uploads and later autosaves.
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

    let show = showfile_dir_path(showfile_name)?;
    let draft = if show.try_exists().map_err(|error| error.to_string())? {
        PreparedDraft::for_checkout(&show)
    } else {
        PreparedDraft::new_show(&show)
    }
    .map_err(|error| error.to_string())?;
    let _uploads = nightfall::pause_asset_uploads();
    let assets = ShowAssets::at(&active_dir)
        .copy_to_show(&draft)
        .map_err(|error| format!("Cannot copy files from {}: {error}", active_dir.display()))?;
    normalize_scene_object_model_paths_for_showfile(&mut showfile_snapshot.scene_objects, &assets);
    write_showfile_snapshot_with_manifest_to_dir(
        showfile_snapshot,
        &draft.staging_dir(),
        draft_snapshot_hash,
        Some(based_on_snapshot_hash),
    )?;
    if let Err(error) = super::assets::remove_unreferenced_assets(showfile_snapshot, &assets) {
        tracing::warn!("Kept unused files in the draft: {error}");
    }
    draft
        .commit()
        .map_err(|error| format!("Cannot install draft: {error}"))?;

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
    let show = super::paths::library_showfile_dir_path(showfile_name)?;
    nightfall_showfile_storage::discard_draft(&show)
}

/// Prepare the working draft of `showfile_name` from `show` without replacing its
/// current draft. Reopening the draft uses it as it stands. Opening a save of
/// the same show reuses its stored files. A different show needs its own copies.
pub(super) fn stage_working_draft(
    show: DecodedShowfile,
    showfile_name: Option<&str>,
) -> Result<(ShowfileSnapshot, PendingDraftMount), String> {
    let source_dir = &show.source_dir;
    let snapshot = &show.contents.snapshot;
    let (target, failover) = draft_destination_for_load(source_dir, showfile_name)?;
    if assets::paths_refer_to_same_file(source_dir, &target) {
        let mount = PendingDraftMount::resume(target, failover, snapshot);
        return Ok((show.contents.snapshot, mount));
    }
    let saved_dir = target.parent().ok_or("Missing show directory")?;
    let draft = PreparedDraft::for_checkout(saved_dir).map_err(|e| e.to_string())?;
    let staged_dir = draft.staging_dir();
    let source_hash = hash_showfile_snapshot_with_metadata(snapshot, &snapshot.metadata)?;
    if let Some(id) = show.saved_id {
        let same_show = assets::paths_refer_to_same_file(source_dir, saved_dir);
        let encoded = snapshot::EncodedSnapshot::new(snapshot)?;
        let missing = draft
            .stage_contents(
                &nightfall_showfile_storage::AssetStore::new(source_dir),
                nightfall_showfile_storage::RevisionContents {
                    snapshot: encoded.bytes(),
                    assets: show.contents.assets,
                },
                source_hash,
                same_show,
            )
            .map_err(|error| format!("Cannot prepare the working draft: {error}"))?;
        for (name, error) in missing {
            tracing::warn!("Opened the show without {name}: {error}");
        }
        if same_show {
            nightfall_showfile_storage::set_draft_base_revision(&staged_dir, &id)?;
        }
    } else {
        if target.starts_with(source_dir) {
            return Err(format!(
                "{} is stored in the layout of an earlier Nightfall version and has not been converted yet",
                source_dir.display()
            ));
        }
        let saved_hash = read_showfile_snapshot_from_path(saved_dir)
            .and_then(|saved| hash_showfile_snapshot_with_metadata(&saved, &saved.metadata))
            .ok();
        ShowAssets::at(source_dir)
            .copy_to_show(&draft)
            .map_err(|error| format!("Cannot copy files from {}: {error}", source_dir.display()))?;
        write_showfile_snapshot_with_manifest_to_dir(
            snapshot,
            &staged_dir,
            source_hash,
            saved_hash,
        )?;
    }
    Ok((
        show.contents.snapshot,
        PendingDraftMount::from_staged_draft(draft, failover),
    ))
}

/// Read the show at `source_dir` and start using its draft immediately. Use this
/// when loading into the current world. A new world can wait until loading succeeds.
pub(super) fn read_showfile_and_mount_draft(
    source_dir: &std::path::Path,
    showfile_name: Option<&str>,
) -> Result<ShowfileSnapshot, String> {
    let show = read_and_validate_showfile(source_dir)?;
    let (snapshot, mount) = stage_working_draft(show, showfile_name)?;
    mount.mount()?;
    Ok(snapshot)
}
