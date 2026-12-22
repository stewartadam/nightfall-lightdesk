// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Registry facade for explicit built-in fixture profiles.
//!
//! These profiles support sample data and direct fixture creation for a small set
//! of exact make/model identifiers. User-imported GDTF and OFL definitions are
//! scanned and converted by the separate `nightfall-fixture-library` crate; this
//! module intentionally does not duplicate that general profile system.
//!
//! Submodules define the fixture-library command contract (`commands`), the
//! built-in profile catalog (`catalog`), and fixture instantiation with parameter
//! spawning (`instantiate`), shared by every runtime that serves fixture profiles,
//! including the embedded browser demo, which has no file-backed library.

pub mod catalog;
pub mod commands;
pub mod instantiate;
mod moving_heads;
mod pixel_bars;
mod strobes;
pub mod virtual_dimmer;

#[cfg(test)]
mod tests;

use crate::prelude::Fixture;

/// Updates known built-in fixture profiles that may have been persisted before profile fixes.
///
/// Built-in fixtures get these fixes when they are created, and shows saved before schema 35
/// get them once when they are migrated. Loading a show never applies them, since a show
/// keeps the fixture types it saved, so a fix added here reaches existing shows only through
/// a showfile migration of its own.
pub fn normalize_fixture_profile(fixture: &mut Fixture) {
    moving_heads::normalize_fixture_profile(fixture);
}

/// Creates an explicit built-in fixture for an exact make/model identifier.
///
/// An empty mode selects the profile's default mode. A retired built-in model resolves to
/// the mode of the profile that replaced it, so commands written for it keep working.
/// Returns `None` for a mode the profile doesn't offer, and for identifiers owned by
/// imported fixture-library sources or otherwise unknown to this registry.
pub fn create_fixture_from_library(
    id: u32,
    make: &str,
    model: &str,
    mode: &str,
) -> Option<Fixture> {
    let Some(profile) = catalog::find_builtin_fixture_profile(make, model) else {
        let (profile, mode) = catalog::resolve_retired_builtin_model(make, model, mode)?;
        return profile.create_fixture(id, mode);
    };
    let mode = if mode.is_empty() {
        profile.default_mode()
    } else {
        mode
    };
    profile.create_fixture(id, mode)
}
