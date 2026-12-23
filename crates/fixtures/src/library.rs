// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Fixture-library contract shared by every runtime that serves fixture types.
//!
//! Submodules define the fixture-library command contract (`commands`), fixture
//! instantiation with parameter spawning (`instantiate`), and the virtual dimmer
//! relations GDTF and OFL importers build (`virtual_dimmer`). The types themselves come
//! from the runtime's library: imported GDTF and OFL files on the desk, and the built-in
//! GDTF descriptions everywhere.

pub mod commands;
pub mod instantiate;
pub mod virtual_dimmer;

#[cfg(test)]
mod tests;
