// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! A show folder that keeps its own saves.
//!
//! Each save adds one folder to `revisions/`, named by its save time so that the folders sort in
//! save order. It holds the compressed snapshot and a manifest naming the assets the snapshot
//! uses. An asset is a file the show uses, such as timeline audio or a fixture file. Each asset is
//! stored once per content in `assets/`, named by its SHA-256 digest, so saving a cue edit leaves
//! the audio where it is. Saved revisions and assets never change.
//!
//! The revision folders are the list of saves. A save is published by renaming a finished
//! temporary folder, so a folder with a manifest is always complete. A revision without a
//! manifest is skipped as if the show did not have it, so a revision folder can be deleted by
//! hand. A revision whose manifest cannot be read is reported as damaged and nothing is deleted
//! while one exists.
//!
//! [`ShowStorage`] reads a show without locking it, because published objects never change.
//! [`ShowStorageWriter`] holds the show's writer lock for as long as it lives.
//!
//! [`AssetStore`] is the `assets` folder. The working draft and the saves share it, so everything
//! that changes it holds the writer lock too.
//!
//! The crate knows the layout of the folder and not the contents of a snapshot, so it depends on no
//! engine crate. Code that uses a show's files by the names the show gives them goes through the
//! `nightfall-show-assets` crate instead.

mod assets;
mod disk;
mod draft;
mod folder;
mod manifest;
mod revisions;
mod store;

pub use assets::{ASSETS, asset_file_name, file_digest, reader_digest, storable_name};
pub use draft::{PreparedDraft, discard_draft};
pub use folder::*;
pub use manifest::{
    Asset, Assets, BasedOn, MANIFEST, Manifest, ManifestFields, NewerSave, RevisionContents,
    SaveParams, VERSION, folder_assets, read_folder_manifest, set_folder_assets,
};
pub use revisions::{
    REVISIONS, RevisionId, RevisionManifest, SNAPSHOT, ShowStorage, ShowStorageWriter,
    valid_revision_id,
};
pub use store::{AssetStore, LockedStore, Staged};

/// Name of the folder inside a show folder that holds its working draft.
pub const DRAFT_DIR: &str = "draft";
