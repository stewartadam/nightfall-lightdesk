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
//! the audio where it is. Revisions and assets never change.
//!
//! The revision folders are the list of saves. A save is published by renaming a finished
//! temporary folder, so a folder with a manifest is always complete. A revision without a
//! manifest is skipped as if the show did not have it, so a revision folder can be deleted by
//! hand. A revision whose manifest cannot be read is reported as damaged and nothing is deleted
//! while one exists.
//!
//! [`ShowStorage`] reads a show without locking it, because published objects never change.
//! [`ShowStorageWriter`] holds the show's writer lock for as long as it lives.

mod assets;
mod disk;
#[cfg(feature = "engine")]
mod engine;
mod manifest;
mod revisions;

pub use assets::{ASSETS, asset_file_name, file_digest, reader_digest, valid_asset_file};
#[cfg(feature = "engine")]
pub use engine::{EncodedSnapshot, missing_assets};
pub use manifest::{Asset, Assets, BasedOn, MANIFEST, Manifest, NewRevision, NewerSave, VERSION};
pub use revisions::{REVISIONS, SNAPSHOT, ShowStorage, ShowStorageWriter, valid_revision_id};
