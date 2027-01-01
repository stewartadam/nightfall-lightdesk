// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Showfile lifecycle composition and public integration facade.
//!
//! Responsibility-focused child modules own command routing, persistence, replacement loading,
//! snapshot contracts, revisions, imports, draft management, assets, and operator feedback.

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
use nightfall_fx_module::prelude::*;
use nightfall_programming::prelude::*;
use nightfall_showfile::ShowfileCommand;
use nightfall_undo::prelude::*;

/// External resource staged with a newly created show before its draft is published.
#[derive(Debug)]
pub(crate) struct InitialShowfileAsset {
    /// Path within the new show folder; only normal relative components are accepted.
    pub relative_path: &'static str,
    /// Source file resolved from the application resource directory.
    pub source_path: std::path::PathBuf,
}

mod assets;
mod background;
mod board_images;
mod commands;
mod conversion;
mod draft;
mod draft_status;
pub mod export;
mod feedback;
mod folders;
mod http_routes;
mod import;
mod library;
mod library_files;
pub(crate) use library::record_mirror;
mod listing;
mod load;
mod manifest;
pub(crate) mod media;
mod paths;
mod revisions;
mod save;
mod snapshot;
mod state;
mod trash;
mod validation;

use assets::{normalize_scene_object_model_paths_for_showfile, prepare_imported_showfile_assets};
pub(crate) use background::{BackgroundShowfileWrite, record_finished_showfile_write};
#[cfg(test)]
use commands::effective_save_showfile_name;
pub use commands::handle_events;
pub(crate) use conversion::convert_library_unattended;
#[cfg(test)]
use draft::normalize_clean_snapshot_hash_metadata;
pub(crate) use draft::{DraftSaveOutcome, OpenShowDraft};
use draft::{
    prepare_showfile_session, prepare_working_draft_for_save, remove_draft_showfile,
    replace_working_draft_with_saved_snapshot, save_initial_draft_showfile_snapshot,
};
pub use draft_status::DraftSaveStatus;
pub use draft_status::draft_save_failure;
pub(crate) use draft_status::mirror_draft_save_status;
use feedback::*;
#[cfg(test)]
use folders::{
    copy_directory_recursive, copy_directory_recursive_excluding_names,
    replace_showfile_dir_with_temp,
};
pub(crate) use http_routes::register_showfile_http_routes;
#[cfg(test)]
use import::resolve_import_showfile_path;
use import::{import_showfile_path, merge_showfile_snapshots};
pub(crate) use load::ShowfileLoadState;
#[cfg(test)]
use load::load_showfile_in_place;
pub use load::load_showfile_into_world;
use load::load_showfile_snapshot_from_state;
#[cfg(test)]
use manifest::{read_current_showfile_manifest_from_dir, write_showfile_manifest_to_dir};
pub(crate) use nightfall_showfile::ShowfileSaveState;
pub(crate) use nightfall_showfile::validate_showfile_snapshot_json;
use nightfall_showfile::{
    RoutesSnapshot, ShowfileApplyState, ShowfileMetadata, ShowfileSnapshot,
    apply_showfile_snapshot, current_showfile_metadata, serialize_showfile_snapshot_json,
    snapshot_from_save_state, snapshot_from_world, stabilize_showfile_group_refs,
    validate_showfile_asset_versions,
};
#[cfg(test)]
use nightfall_showfile::{ShowfileLoadDomain, ordered_showfile_load_domains};
pub(crate) use paths::select_library_show_storage;
use paths::*;
pub(crate) use save::{
    persist_new_showfile_draft_from_world, refresh_clean_snapshot_hash_after_showfile_bootstrap,
    refresh_clean_snapshot_hash_from_world, serialize_showfile_snapshot_json_from_world,
};
use save::{update_clean_snapshot_hash, update_clean_snapshot_hash_from_saved_show};
use snapshot::hash_showfile_snapshot_with_metadata;
#[cfg(test)]
use snapshot::write_showfile_snapshot_with_manifest_to_dir;
pub(crate) use snapshot::{live_showfile_revision, read_showfile_snapshot_from_path};
pub use state::{CurrentShowfile, ShowfileCleanSnapshotHash};
use trash::{
    empty_showfile_trash_in_root, restore_trashed_showfile_in_root, trash_showfile_in_root,
};

/// Complete any interrupted name-to-UUID moves before clients select a show.
pub(crate) fn prepare_library() -> Result<(), String> {
    library::Library::open(&showfile_library_root_path()?).map(drop)
}

#[cfg(test)]
/// Locate the library folder that a runtime test expects to have been published.
pub(crate) fn test_show_path(name: &str) -> Result<std::path::PathBuf, String> {
    library_showfile_dir_path(Some(name))
}

#[cfg(test)]
mod tests;
