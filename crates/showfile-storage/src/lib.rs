// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Showfile lifecycle on `std::fs`: command routing, persistence, replacement loading, snapshot
//! contracts, revisions, imports, exports, drafts, backups, the trash, assets and operator
//! feedback.
//!
//! The desktop app runs it on the native filesystem, and the browser demo runs it on the WASI
//! filesystem its engine worker backs with browser storage. HTTP routes stay with the host.

#[cfg(test)]
use std::path::Path;

use bevy_ecs::hierarchy::ChildOf;
use bevy_ecs::observer::Observer;
use bevy_ecs::prelude::*;
use bevy_ecs::resource::IsResource;
use bevy_ecs::system::RunSystemOnce;
use nightfall::prelude::*;
use nightfall_clips::InstanceIndex;
use nightfall_compositor::prelude::*;
use nightfall_engine::prelude::*;
use nightfall_fixtures::prelude::*;
#[cfg(feature = "fx-module")]
use nightfall_fx_module::prelude::*;
use nightfall_programming::prelude::*;
use nightfall_showfile::{ShowfileCommand, ShowfileRevisionSelection};
use nightfall_undo::prelude::*;

/// External resource staged with a newly created show before its draft is published.
#[derive(Debug)]
pub struct InitialShowfileAsset {
    /// Path within the new show folder; only normal relative components are accepted.
    pub relative_path: &'static str,
    /// Source file resolved from the application resource directory.
    pub source_path: std::path::PathBuf,
}

pub mod api;
mod assets;
mod backup;
pub mod board_images;
mod commands;
mod draft;
mod draft_status;
pub mod export;
mod feedback;
mod import;
pub mod listing;
mod load;
mod manifest;
pub mod paths;
mod revision;
mod save;
mod state;
mod storage;
pub mod trash;
mod world_swap;

pub use world_swap::{
    PendingWorldSwap, PendingWorldSwapRequest, complete_and_publish_world_swap_success,
    fail_world_swap, publish_outgoing_draft_save_failure, publish_world_replaced,
    queue_current_showfile_changed, save_outgoing_show_draft,
};

/// Returns the mutex used to serialize tests that mutate process-wide configuration.
#[cfg(test)]
pub(crate) fn process_config_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(std::sync::Mutex::default)
}

#[cfg(all(test, feature = "object-library"))]
use assets::copy_imported_scene_object_assets;
use assets::{
    normalize_scene_object_model_paths_for_showfile, prepare_imported_showfile_assets,
    remove_orphaned_showfile_object_snapshots, remove_orphaned_timeline_audio_assets_after_save,
};
#[cfg(test)]
use assets::{
    remove_orphaned_timeline_audio_assets, remove_orphaned_timeline_audio_assets_in_save_dirs,
};
#[cfg(test)]
use backup::copy_directory_recursive;
use backup::{
    backup_show_data_directory, copy_directory_recursive_excluding_names,
    list_show_data_backup_directories,
};
use board_images::remove_orphaned_board_images;
#[cfg(test)]
use commands::effective_save_showfile_name;
pub use commands::handle_events;
#[cfg(test)]
use draft::normalize_clean_snapshot_hash_metadata;
pub use draft::{DraftSaveOutcome, OpenShowDraft, save_draft_showfile_if_dirty};
use draft::{
    prepare_showfile_session, prepare_working_draft_for_save, remove_draft_showfile,
    replace_working_draft_with_saved_snapshot, save_initial_draft_showfile_snapshot,
};
pub use draft_status::DraftSaveStatus;
use draft_status::clear_draft_save_failure;
pub use draft_status::draft_save_failure;
pub use draft_status::mirror_draft_save_status;
pub use draft_status::record_draft_save_result;
use feedback::*;
#[cfg(test)]
use import::resolve_import_showfile_path;
use import::{import_showfile_path, merge_showfile_snapshots};
pub use load::ShowfileLoadState;
#[cfg(test)]
use load::load_showfile_in_place;
pub use load::load_showfile_into_world;
use load::load_showfile_snapshot_from_state;
#[cfg(test)]
use manifest::{read_current_showfile_manifest_from_dir, write_showfile_manifest_to_dir};
pub use nightfall_showfile::ShowfileSaveState;
pub use nightfall_showfile::validate_showfile_snapshot_json;
use nightfall_showfile::{
    RoutesSnapshot, ShowfileApplyState, ShowfileMetadata, ShowfileSnapshot,
    apply_showfile_snapshot, current_showfile_metadata, serialize_showfile_snapshot_json,
    snapshot_from_save_state, snapshot_from_world, stabilize_showfile_group_refs,
    validate_showfile_asset_versions,
};
#[cfg(test)]
use nightfall_showfile::{ShowfileLoadDomain, ordered_showfile_load_domains};
pub use paths::select_library_show_storage;
use paths::*;
pub use save::{
    persist_new_showfile_draft_from_world, refresh_clean_snapshot_hash_after_showfile_bootstrap,
    refresh_clean_snapshot_hash_from_world, serialize_showfile_snapshot_json_from_world,
};
use save::{save_showfile, update_clean_snapshot_hash, update_clean_snapshot_hash_from_saved_show};
pub use state::{CurrentShowfile, ShowfileCleanSnapshotHash};
use storage::{
    hash_showfile_snapshot_with_metadata, read_showfile_snapshot,
    repair_showfile_manifest_for_existing_snapshot_to_dir, replace_showfile_dir_with_temp,
    temporary_showfile_dir, write_showfile_snapshot_with_manifest_to_dir,
};
pub use storage::{
    live_showfile_revision, read_showfile_json_from_path, read_showfile_snapshot_from_path,
};
use trash::{
    empty_showfile_trash_in_root, restore_trashed_showfile_in_root, trash_showfile_in_root,
};

#[cfg(test)]
mod tests;
