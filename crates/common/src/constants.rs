// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

pub const APP_LOG_FILE_NAME: &str = "nightfall.log";

pub static SHOW_DATA_DIR: &str = "default.nightfall-show";

/// Library under an isolated world’s data directory when no native host runs.
pub const SHOWS_DIR: &str = "shows";

/// Folder under the data directory that holds a failover pair's show and its assets.
pub const FAILOVER_DIR: &str = "failover";
