// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

pub mod backup_mirror;
pub mod deleted_object_instances;
pub mod quit_event;
mod showfile_http;

/// Showfile lifecycle, re-exported with the native HTTP routes that serve it.
pub mod showfile_events {
    pub use nightfall_showfile_storage::*;

    pub(crate) use super::showfile_http::register_showfile_http_routes;
}
