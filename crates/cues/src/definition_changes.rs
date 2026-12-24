// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Finds the sequences that stored cue and sequence changes affect, so systems that derive state
//! from sequences can leave the others alone.

use nightfall_engine::prelude::*;

use crate::cue::{Cue, Sequence};

/// How far a system has followed the cue and sequence stores.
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
