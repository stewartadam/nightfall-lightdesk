// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! A show's files, by the names the show uses.
//!
//! A show refers to its audio, images, 3D objects, fixture profiles and FX modules by a logical
//! name, such as `timeline-audio/<timeline>/track.wav`. [`ShowAssets`] adds, reads, lists and
//! removes files by that name. No other code needs to know where the contents are.
//!
//! The working draft of a show is the `draft` folder inside the show folder. Its files go
//! straight into the show's `assets` folder, which keeps one copy per content. The
//! draft's manifest maps names to stored files, and so does the manifest of each save.
//! Every change to the store holds the show's writer lock, so adding a file waits for a save
//! that is running, and a save never deletes a file that was just added.
//!
//! The `nightfall-showfile-storage` crate knows how all of this is laid out on disk.
//!
//! A plain show folder, such as an export, has no store. Its files are in the folder under their
//! own names, and [`ShowAssets`] reads and writes them there.
//!
//! [`ShowAssets`]: prelude::ShowAssets

mod assets;

/// The crate's public types and functions.
pub mod prelude {
    pub use nightfall_showfile_storage::DRAFT_DIR;

    pub use crate::assets::mounted::{AssetBinding, AssetIndex, MountedAssets, PendingAsset};
    pub use crate::assets::{AssetWriter, ShowAssets, loose_files};
}
