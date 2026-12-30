// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Portable projector layers and their references to shared laser patterns.

use std::collections::HashSet;

#[cfg(not(target_arch = "wasm32"))]
use nightfall_workspace_hack as _;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Stable identity of a pattern asset in the show.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PatternId(#[serde(with = "uuid::serde::simple")] pub Uuid);

/// Identity within a projector, preserved across reordering and undo.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LayerId(#[serde(with = "uuid::serde::simple")] pub Uuid);

/// An instance of a pattern with its own animation offset.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    /// Target for cues and effects regardless of the layer's position.
    pub id: LayerId,
    /// Default asset selected when playback releases its overrides.
    pub pattern: PatternId,
    /// Offset in turns, with 0.5 placing this instance half a cycle ahead.
    pub phase_turns: f32,
}

/// A projector's layers in drawing order. An empty stack has no content.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Layer>")]
pub struct LayerStack(Vec<Layer>);

impl TryFrom<Vec<Layer>> for LayerStack {
    type Error = &'static str;

    /// Reject ambiguous cue targets and invalid offsets on edit and load.
    fn try_from(layers: Vec<Layer>) -> Result<Self, Self::Error> {
        let mut ids = HashSet::with_capacity(layers.len());
        for layer in &layers {
            if !ids.insert(layer.id) {
                return Err("duplicate laser layer ID within projector");
            }
            if !layer.phase_turns.is_finite() {
                return Err("laser phase offset must be finite");
            }
        }
        Ok(Self(layers))
    }
}

impl LayerStack {
    /// Borrow the layers in drawing order without exposing their IDs for mutation.
    pub fn layers(&self) -> &[Layer] {
        &self.0
    }

    /// Move a layer to a final zero-based index. Invalid edits leave the stack intact.
    pub fn move_layer(&mut self, id: LayerId, index: usize) -> Result<(), &'static str> {
        if index >= self.0.len() {
            return Err("laser layer position out of bounds");
        }
        let from = self
            .0
            .iter()
            .position(|layer| layer.id == id)
            .ok_or("unknown laser layer")?;
        let layer = self.0.remove(from);
        self.0.insert(index, layer);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Give two independently targetable layers the same source asset.
    fn pair() -> [Layer; 2] {
        let first = Layer {
            id: LayerId(Uuid::from_u128(1)),
            pattern: PatternId(Uuid::from_u128(3)),
            phase_turns: 0.0,
        };
        let second = Layer {
            id: LayerId(Uuid::from_u128(2)),
            phase_turns: 0.5,
            ..first
        };
        [first, second]
    }

    /// Verify references and phase offsets survive editing, reload and inverse reordering.
    #[test]
    fn reordering_preserves_shared_pattern_and_layer_identity() {
        let [first, second] = pair();
        let mut stack = LayerStack::try_from(vec![first, second]).unwrap();
        stack.move_layer(first.id, 1).unwrap();
        let snapshot = serde_json::to_value(&stack).unwrap();
        assert_eq!(snapshot[0]["id"], "00000000000000000000000000000002");
        assert_eq!(snapshot[0]["pattern"], "00000000000000000000000000000003");
        let mut restored: LayerStack = serde_json::from_value(snapshot).unwrap();
        assert_eq!(restored.layers(), &[second, first]);
        restored.move_layer(first.id, 0).unwrap();
        assert_eq!(restored.layers(), &[first, second]);
    }

    /// Reject duplicate identities even if the stack came from a showfile.
    #[test]
    fn load_rejects_ambiguous_targets() {
        let [first, _] = pair();
        let snapshot = serde_json::to_value([first, first]).unwrap();
        assert!(serde_json::from_value::<LayerStack>(snapshot).is_err());
    }

    /// Failed moves preserve order, including when a referenced layer was deleted.
    #[test]
    fn invalid_edits_are_atomic() {
        let [first, second] = pair();
        let mut stack = LayerStack::try_from(vec![first]).unwrap();
        assert!(stack.move_layer(first.id, 1).is_err());
        assert!(stack.move_layer(second.id, 0).is_err());
        assert_eq!(stack.layers(), &[first]);
        let invalid = Layer {
            phase_turns: f32::NAN,
            ..first
        };
        assert!(LayerStack::try_from(vec![invalid]).is_err());
    }
}
