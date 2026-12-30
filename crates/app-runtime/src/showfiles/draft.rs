// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use bevy_ecs::{prelude::*, system::SystemParam};
use bevy_state::state::State;
use nightfall_engine::prelude::AppState;
use nightfall_showfile_storage::REVISIONS;

use super::{
    CurrentShowfile, InitialShowfileAsset, ShowfileCleanSnapshotHash, ShowfileSaveState,
    ShowfileSnapshot,
    assets::{
        Unreferenced, normalize_scene_object_model_paths_for_showfile, paths_refer_to_same_file,
        remove_unreferenced_assets,
    },
    background::{ShowfileSaveJob, ShowfileSaver},
    current_showfile_metadata,
    folders::{
        copy_directory_recursive_excluding_names, replace_showfile_dir_with_temp,
        temporary_showfile_dir,
    },
    manifest::{read_current_showfile_manifest_from_dir, snapshot_hash_label},
    paths::{
        EARLIER_SHOWFILE_MANIFEST_FILENAME, LEGACY_SHOWFILE_DRAFT_METADATA_FILENAME,
        SHOWFILE_MANIFEST_FILENAME, show_data_dir_path, showfile_draft_dir_path,
        showfile_folder_name, showfile_snapshot_path_in_dir,
    },
    snapshot::{
        hash_showfile_snapshot_with_metadata, read_showfile_snapshot,
        read_showfile_snapshot_from_path, write_showfile_snapshot_with_manifest_to_dir,
    },
    snapshot_from_save_state, validate_showfile_asset_versions,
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
    pub(crate) saver: ShowfileSaver<'w, 's>,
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

/// Controls how draft saves seed files before writing the canonical snapshot.
#[derive(Debug, Clone, Copy)]
enum DraftAssetSource<'a> {
    /// Copy the currently mounted show data directory so referenced assets are preserved.
    ActiveShowDataDir,
    /// Start with a fresh directory and install only the supplied bundled files.
    InitialAssets(&'a [InitialShowfileAsset]),
}

/// Copy the active show root into the target draft folder when saving under a new name.
pub(super) fn prepare_working_draft_for_save(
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

    let draft_parent = draft_dir
        .parent()
        .ok_or_else(|| format!("invalid showfile draft path {}", draft_dir.display()))?;
    std::fs::create_dir_all(draft_parent).map_err(|error| {
        format!(
            "failed to create showfile drafts directory {}: {}",
            draft_parent.display(),
            error
        )
    })?;

    let temp_dir = temporary_showfile_dir(draft_parent, &showfile_folder_name(showfile_name)?);
    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir).map_err(|error| {
            format!(
                "failed to remove stale draft temp directory {}: {}",
                temp_dir.display(),
                error
            )
        })?;
    }
    if active_dir.exists() {
        copy_directory_recursive_excluding_names(
            &active_dir,
            &temp_dir,
            &[
                LEGACY_SHOWFILE_DRAFT_METADATA_FILENAME,
                SHOWFILE_MANIFEST_FILENAME,
                EARLIER_SHOWFILE_MANIFEST_FILENAME,
            ],
        )?;
        super::assets::materialize(&active_dir, &temp_dir)?;
    } else {
        std::fs::create_dir_all(&temp_dir).map_err(|error| {
            format!(
                "failed to create working draft directory {}: {}",
                temp_dir.display(),
                error
            )
        })?;
    }

    replace_showfile_dir_with_temp(&temp_dir, &draft_dir)?;
    nightfall::set_active_show_data_dir(draft_dir.clone());
    Ok(draft_dir)
}

/// Activate a show with its assets mounted, restoring the outgoing mount and the recovery
/// draft if the engine rejects the show at any point during the load.
pub(super) fn activate_showfile_session<T>(
    source_dir: &std::path::Path,
    showfile_name: Option<&str>,
    activate: impl FnOnce(ShowfileSnapshot) -> Result<T, String>,
) -> Result<T, String> {
    let previous_dir = nightfall::active_show_data_dir();
    let previous_storage = nightfall::show_storage_is_failover();
    let result = stage_showfile_session(source_dir, showfile_name).and_then(|(snapshot, temp)| {
        let draft_dir = showfile_draft_dir_path(showfile_name)?;
        let mount = || {
            nightfall::set_active_show_data_dir(&draft_dir);
            activate(snapshot)
        };
        match temp {
            Some(temp) => super::folders::install_showfile_dir(&temp, &draft_dir, mount),
            None => mount(),
        }
    });
    if result.is_err() {
        nightfall::set_show_storage_failover(previous_storage);
        if let Some(dir) = previous_dir {
            nightfall::set_active_show_data_dir(dir);
        } else {
            nightfall::clear_active_show_data_dir();
        }
    }
    result
}

/// Validate the selected snapshot and stage its replacement folder. Resuming the existing
/// draft needs no replacement.
fn stage_showfile_session(
    source_dir: &std::path::Path,
    showfile_name: Option<&str>,
) -> Result<(ShowfileSnapshot, Option<PathBuf>), String> {
    if super::revisions::managed(source_dir) {
        // Opening the save before an unreadable newest one is the operator's choice, made by
        // loading that save or the draft. A load of the show itself fails, also when none of
        // the show's saves can be read.
        let storage = super::revisions::open(source_dir)?;
        if let Some(unreadable) = super::revisions::unreadable_latest(&storage) {
            tracing::warn!(
                "The newest save {unreadable} of {} cannot be read. The show was not opened",
                source_dir.display()
            );
            return Err(if storage.newer(unreadable).is_some() {
                "A newer version of Nightfall made the newest save of this show. Open an earlier save, or update Nightfall."
                    .to_owned()
            } else {
                "The newest save of this show is damaged. Open an earlier save.".to_owned()
            });
        }
        // A show that has never been saved exists only as its draft.
        let unsaved_draft = super::paths::draft_dir_in_show(source_dir);
        if storage.newest().is_none() && showfile_snapshot_path_in_dir(&unsaved_draft).is_file() {
            return stage_showfile_session(&unsaved_draft, showfile_name);
        }
    }
    let selected = super::revisions::selected(source_dir)?;
    let (snapshot, checkout) = if let Some((storage, id)) = selected {
        let (snapshot, manifest) = super::revisions::decode(&storage, &id)?;
        (snapshot, Some((storage, manifest, id)))
    } else {
        (read_showfile_snapshot_from_path(source_dir)?, None)
    };
    validate_showfile_asset_versions(&snapshot)?;
    super::paths::select_show_storage_for_source(source_dir);
    let draft_dir = showfile_draft_dir_path(showfile_name)?;
    if paths_refer_to_same_file(source_dir, &draft_dir) {
        if let Err(error) = remove_unreferenced_assets(&snapshot, &draft_dir, Unreferenced::All) {
            tracing::warn!("Failed to remove unreferenced assets from the draft: {error}");
        }
        return Ok((snapshot, None));
    }
    let source_hash = hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata)?;
    let saved_dir = super::paths::showfile_dir_path(showfile_name)?;
    if let Some((storage, manifest, id)) = checkout {
        let owns_draft = paths_refer_to_same_file(source_dir, &saved_dir)
            || source_dir.starts_with(saved_dir.join(REVISIONS));
        std::fs::create_dir_all(&saved_dir).map_err(|error| error.to_string())?;
        let temp = temporary_showfile_dir(&saved_dir, super::paths::SHOWFILE_DRAFT_DIR);
        super::revisions::checkout(&storage, &manifest, owns_draft, &temp)
            .map_err(|error| format!("Cannot prepare the working draft: {error}"))?;
        write_showfile_snapshot_with_manifest_to_dir(
            &snapshot,
            &temp,
            source_hash,
            Some(source_hash),
        )?;
        if owns_draft {
            // The draft is clean for as long as this stays the show's newest save.
            super::manifest::set_draft_base_revision(&temp, &id)?;
        }
        return Ok((snapshot, Some(temp)));
    }
    let saved_hash = read_showfile_snapshot(showfile_name)
        .and_then(|saved| hash_showfile_snapshot_with_metadata(&saved, &saved.metadata))
        .ok();
    let temp = stage_working_draft_from_source(
        showfile_name,
        source_dir,
        &snapshot,
        source_hash,
        saved_hash,
    )?;
    Ok((snapshot, Some(temp)))
}

/// Copy a parsed source directory into a temporary draft beside the destination.
fn stage_working_draft_from_source(
    showfile_name: Option<&str>,
    source_dir: &std::path::Path,
    source_snapshot: &ShowfileSnapshot,
    source_hash: u64,
    based_on_hash: Option<u64>,
) -> Result<PathBuf, String> {
    let draft_dir = showfile_draft_dir_path(showfile_name)?;
    if draft_dir.starts_with(source_dir) {
        return Err(format!(
            "{} is stored in the layout of an earlier Nightfall version and has not been \
             converted yet",
            source_dir.display()
        ));
    }
    let draft_parent = draft_dir
        .parent()
        .ok_or_else(|| format!("invalid showfile draft path {}", draft_dir.display()))?;
    std::fs::create_dir_all(draft_parent).map_err(|error| {
        format!(
            "failed to create showfile directory {}: {}",
            draft_parent.display(),
            error
        )
    })?;

    let temp_dir = temporary_showfile_dir(draft_parent, &showfile_folder_name(showfile_name)?);
    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir).map_err(|error| {
            format!(
                "failed to remove stale draft temp directory {}: {}",
                temp_dir.display(),
                error
            )
        })?;
    }
    copy_directory_recursive_excluding_names(
        source_dir,
        &temp_dir,
        &[
            LEGACY_SHOWFILE_DRAFT_METADATA_FILENAME,
            SHOWFILE_MANIFEST_FILENAME,
            EARLIER_SHOWFILE_MANIFEST_FILENAME,
        ],
    )?;
    super::assets::materialize(source_dir, &temp_dir)?;
    write_showfile_snapshot_with_manifest_to_dir(
        source_snapshot,
        &temp_dir,
        source_hash,
        based_on_hash,
    )?;
    Ok(temp_dir)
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
            save_draft_showfile_snapshot(
                &mut snapshot,
                showfile_name,
                clean_hash,
                clean_hash,
                DraftAssetSource::ActiveShowDataDir,
            )?;
            return Ok((DraftSaveOutcome::NormalizedCleanDraft, clean));
        }

        snapshot.metadata = current_showfile_metadata();
        save_draft_showfile_snapshot(
            &mut snapshot,
            showfile_name,
            clean.hash.unwrap_or(current_hash),
            current_hash,
            DraftAssetSource::ActiveShowDataDir,
        )?;
        Ok((DraftSaveOutcome::SavedDirtyDraft, clean))
    }
}

/// Save a freshly constructed showfile snapshot as the initial working draft.
pub(super) fn save_initial_draft_showfile_snapshot(
    showfile_snapshot: &mut ShowfileSnapshot,
    showfile_name: Option<&str>,
    snapshot_hash: u64,
    initial_assets: &[InitialShowfileAsset],
) -> Result<(), String> {
    save_draft_showfile_snapshot(
        showfile_snapshot,
        showfile_name,
        snapshot_hash,
        snapshot_hash,
        DraftAssetSource::InitialAssets(initial_assets),
    )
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
    asset_source: DraftAssetSource<'_>,
) -> Result<(), String> {
    if matches!(asset_source, DraftAssetSource::InitialAssets(_)) {
        super::paths::validate_new_showfile_name(showfile_name)?;
    }
    let draft_dir = showfile_draft_dir_path(showfile_name)?;
    // Assets already live here. Replacing the entire tree rewrites every audio
    // file and risks losing uploads and files that undo can still reference.
    if matches!(asset_source, DraftAssetSource::ActiveShowDataDir)
        && paths_refer_to_same_file(&show_data_dir_path()?, &draft_dir)
    {
        normalize_scene_object_model_paths_for_showfile(
            &mut showfile_snapshot.scene_objects,
            &draft_dir,
        );
        return write_showfile_snapshot_with_manifest_to_dir(
            showfile_snapshot,
            &draft_dir,
            draft_snapshot_hash,
            Some(based_on_snapshot_hash),
        );
    }
    let show_dir = draft_dir
        .parent()
        .ok_or_else(|| format!("invalid showfile draft path {}", draft_dir.display()))?;
    // A new show is staged beside the other shows, so its folder appears only once it is complete.
    let draft_parent = if matches!(asset_source, DraftAssetSource::InitialAssets(_)) {
        show_dir
            .parent()
            .ok_or_else(|| format!("invalid showfile path {}", show_dir.display()))?
    } else {
        show_dir
    };
    std::fs::create_dir_all(draft_parent).map_err(|error| {
        format!(
            "failed to create showfile directory {}: {}",
            draft_parent.display(),
            error
        )
    })?;

    let temp_dir = draft_parent.join(format!(
        ".{}.tmp-{}-{}",
        showfile_folder_name(showfile_name)?,
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir).map_err(|error| {
            format!(
                "failed to remove stale draft temp directory {}: {}",
                temp_dir.display(),
                error
            )
        })?;
    }
    match asset_source {
        DraftAssetSource::ActiveShowDataDir => {
            let active_dir = show_data_dir_path()?;
            if active_dir.exists() {
                copy_directory_recursive_excluding_names(
                    &active_dir,
                    &temp_dir,
                    &[
                        LEGACY_SHOWFILE_DRAFT_METADATA_FILENAME,
                        SHOWFILE_MANIFEST_FILENAME,
                        EARLIER_SHOWFILE_MANIFEST_FILENAME,
                    ],
                )?;
                super::assets::materialize(&active_dir, &temp_dir)?;
            } else {
                std::fs::create_dir_all(&temp_dir).map_err(|error| {
                    format!(
                        "failed to create showfile draft directory {}: {}",
                        temp_dir.display(),
                        error
                    )
                })?;
            }
        }
        DraftAssetSource::InitialAssets(_) => {
            std::fs::create_dir_all(&temp_dir).map_err(|error| {
                format!(
                    "failed to create initial showfile draft directory {}: {}",
                    temp_dir.display(),
                    error
                )
            })?;
        }
    }
    if let DraftAssetSource::InitialAssets(initial_assets) = asset_source {
        for asset in initial_assets {
            let relative_path = std::path::Path::new(asset.relative_path);
            if relative_path.as_os_str().is_empty()
                || !relative_path
                    .components()
                    .all(|component| matches!(component, std::path::Component::Normal(_)))
            {
                return Err(format!(
                    "invalid bundled show asset path: {}",
                    asset.relative_path
                ));
            }
            let destination = temp_dir.join(relative_path);
            std::fs::create_dir_all(destination.parent().expect("asset has a staging parent"))
                .and_then(|()| std::fs::copy(&asset.source_path, &destination))
                .map_err(|error| {
                    format!(
                        "failed to install bundled show asset {}: {error}",
                        destination.display()
                    )
                })?;
        }
    }
    normalize_scene_object_model_paths_for_showfile(
        &mut showfile_snapshot.scene_objects,
        &temp_dir,
    );

    write_showfile_snapshot_with_manifest_to_dir(
        showfile_snapshot,
        &temp_dir,
        draft_snapshot_hash,
        Some(based_on_snapshot_hash),
    )?;

    if let Err(error) =
        remove_unreferenced_assets(showfile_snapshot, &temp_dir, Unreferenced::AudioAndObjects)
    {
        tracing::warn!("Failed to remove unreferenced assets from the draft: {error}");
    }

    if matches!(asset_source, DraftAssetSource::InitialAssets(_)) {
        // Reserve the destination exclusively; never remove another show's directory.
        let mut reserved_destination = false;
        let publish = (|| -> Result<(), String> {
            super::paths::validate_new_showfile_name(showfile_name)?;
            std::fs::create_dir(show_dir)
                .map_err(|error| format!("Cannot create new show: {error}"))?;
            reserved_destination = true;
            for part in [
                nightfall_showfile_storage::ASSETS,
                nightfall_showfile_storage::REVISIONS,
            ] {
                std::fs::create_dir(show_dir.join(part))
                    .map_err(|error| format!("Cannot create new show: {error}"))?;
            }
            std::fs::rename(&temp_dir, &draft_dir)
                .map_err(|error| format!("Cannot install new show: {error}"))
        })();
        let _ = std::fs::remove_dir_all(&temp_dir);
        if publish.is_err() && reserved_destination {
            let _ = std::fs::remove_dir_all(show_dir);
        }
        publish?;
    } else {
        replace_showfile_dir_with_temp(&temp_dir, &draft_dir)?;
    }
    nightfall::set_active_show_data_dir(draft_dir.clone());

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
