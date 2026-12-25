// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Finds the sequences that stored cue and sequence changes affect, so systems that derive state
//! from sequences can leave the others alone.
//!
//! All cues live in one [`DataProvider`] resource, so Bevy's change detection reports that some
//! cue changed, but not which one. The provider's journal records the changed UIDs. This module
//! tracks nothing itself: a [`DefinitionCursor`] remembers the journal revisions a system last
//! read, and [`DefinitionChanges`] matches what changed since against the cues a sequence uses.
//!
//! # When to use `ObjectChanged` instead
//!
//! [`ObjectChanged`] messages come from the same journals and suit systems that run after
//! [`ObjectChangePublication`], in `ApplyCommands` or `Update`. The systems that use a cursor run
//! at other times:
//!
//! - [`sync_release_cue_rows`](crate::events::sync_release_cue_rows) runs while commands are being
//!   applied, before the messages are written, so its rows would lag behind the edit.
//! - [`send_sequence_lookahead_states`](crate::websocket::send_sequence_lookahead_states) runs in
//!   `Render`, which updates that only handle input skip. Bevy drops messages after two updates,
//!   so it could miss an edit. A cursor reports every change since its last read, however long
//!   ago that was.

use nightfall_engine::prelude::*;

use crate::cue::{Cue, Sequence};

/// How far a system has followed the cue and sequence stores.
///
/// Each system keeps its own, usually in a `Local`, because systems read at different times.
#[derive(Debug, Default)]
pub struct DefinitionCursor {
    cues: DataRevision,
    sequences: DataRevision,
}

impl DefinitionCursor {
    /// Returns what changed in the stores since the last call and moves the cursor past it.
    ///
    /// The first call reports everything as changed.
    pub fn advance(
        &mut self,
        cues: &DataProvider<Cue>,
        sequences: &DataProvider<Sequence>,
    ) -> DefinitionChanges {
        let changes = DefinitionChanges {
            cues: cues.changes_since(self.cues),
            sequences: sequences.changes_since(self.sequences),
        };
        self.cues = cues.revision();
        self.sequences = sequences.revision();
        changes
    }
}

/// Cues and sequences that changed between two [`DefinitionCursor`] positions.
#[derive(Debug)]
pub struct DefinitionChanges {
    /// Changed cue definitions.
    pub cues: DataChanges,
    /// Changed sequence definitions.
    pub sequences: DataChanges,
}

impl DefinitionChanges {
    /// Returns whether neither store changed.
    pub fn is_empty(&self) -> bool {
        self.cues.is_empty() && self.sequences.is_empty()
    }

    /// Returns whether the sequence itself or a cue it steps through changed.
    pub fn affect_sequence(&self, sequence: &Sequence) -> bool {
        self.sequences.contains(&sequence.identifiers.uid)
            || sequence.steps.iter().any(|cue| self.cues.contains(&cue.0))
    }
}
