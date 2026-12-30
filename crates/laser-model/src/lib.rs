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
use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;

/// Require the same compact lowercase keys in commands and saved libraries.
pub fn deserialize_id<'de, D: Deserializer<'de>>(input: D) -> Result<Uuid, D::Error> {
    let key = String::deserialize(input)?;
    let id = Uuid::parse_str(&key).map_err(serde::de::Error::custom)?;
    if id.simple().to_string() != key {
        return Err(serde::de::Error::custom(
            "Expected a lowercase 32-digit laser ID",
        ));
    }
    Ok(id)
}

/// Stable identity of a pattern asset in the show.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PatternId(
    #[serde(
        serialize_with = "uuid::serde::simple::serialize",
        deserialize_with = "deserialize_id"
    )]
    pub Uuid,
);

/// Identity within a projector, preserved across reordering and undo.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LayerId(
    #[serde(
        serialize_with = "uuid::serde::simple::serialize",
        deserialize_with = "deserialize_id"
    )]
    pub Uuid,
);

/// A named shared procedural path. Saving an edit preserves the pattern ID.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(deny_unknown_fields)]
pub struct LaserPattern {
    /// Stable asset key, independent of its display name.
    #[typeshare(serialized_as = "String")]
    pub id: PatternId,
    /// Operator-facing name.
    pub name: String,
    /// Procedural generator key.
    pub shape: String,
    /// Percent of the projector spread.
    pub scale: f32,
    /// Base orientation in degrees.
    pub rotation: f32,
}

impl LaserPattern {
    /// Reject unknown geometry, empty names and non-finite or unbounded controls.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.name.trim().is_empty() || self.name.chars().count() > 80 {
            return Err("Laser pattern names must contain 1 to 80 characters");
        }
        if !matches!(
            self.shape.as_str(),
            "fan" | "line" | "wave" | "circle" | "tunnel" | "disconnected"
        ) {
            return Err("Unknown laser pattern shape");
        }
        if !(1.0..=100.0).contains(&self.scale) || !(0.0..=359.0).contains(&self.rotation) {
            return Err("Laser pattern scale or rotation out of range");
        }
        Ok(())
    }
}

/// An instance of a pattern with its own animation offset.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(deny_unknown_fields)]
pub struct LaserLayer {
    /// Target for cues and effects regardless of the layer's position.
    #[typeshare(serialized_as = "String")]
    pub id: LayerId,
    /// Default asset selected when playback releases its overrides.
    #[typeshare(serialized_as = "String")]
    pub pattern_id: PatternId,
    /// Initial offset in degrees.
    pub phase: f32,
    /// Rotation in revolutions per minute, negative for clockwise.
    pub speed: f32,
    /// Layer gain in percent before the projector master.
    pub intensity: f32,
}

/// A projector's layers in drawing order. An empty stack has no content.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Vec<LaserLayer>")]
pub struct LayerStack(Vec<LaserLayer>);

impl TryFrom<Vec<LaserLayer>> for LayerStack {
    type Error = &'static str;

    /// Reject ambiguous cue targets and invalid offsets on edit and load.
    fn try_from(layers: Vec<LaserLayer>) -> Result<Self, Self::Error> {
        if layers.len() > 8 {
            return Err("A projector supports at most eight laser layers");
        }
        let mut ids = HashSet::with_capacity(layers.len());
        for layer in &layers {
            if !ids.insert(layer.id) {
                return Err("duplicate laser layer ID within projector");
            }
            if !(0.0..=359.0).contains(&layer.phase)
                || !(-60.0..=60.0).contains(&layer.speed)
                || !(0.0..=100.0).contains(&layer.intensity)
            {
                return Err("Laser layer phase, speed or intensity out of range");
            }
        }
        Ok(Self(layers))
    }
}

impl LayerStack {
    /// Borrow the layers in drawing order without exposing their IDs for mutation.
    pub fn layers(&self) -> &[LaserLayer] {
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

/// An ordered stack bound to one patched virtual projector.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(deny_unknown_fields)]
pub struct LaserProjector {
    /// Original fixture identity survives changes to the fixture number.
    #[typeshare(serialized_as = "String")]
    #[serde(
        serialize_with = "uuid::serde::simple::serialize",
        deserialize_with = "deserialize_id"
    )]
    pub fixture_uid: Uuid,
    /// Layers in drawing order.
    #[typeshare(serialized_as = "Vec<LaserLayer>")]
    pub layers: LayerStack,
}

/// Named assets and the projectors that instance them in a show.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(deny_unknown_fields)]
pub struct LaserLibrary {
    /// Shared definitions in pool order.
    pub patterns: Vec<LaserPattern>,
    /// One independent layer stack per configured fixture.
    pub projectors: Vec<LaserProjector>,
}

impl LaserLibrary {
    /// Validate the complete graph before publishing a revision or loading a show.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.patterns.len() > 1024 || self.projectors.len() > 256 {
            return Err("Laser library exceeds 1024 patterns or 256 projectors");
        }
        let mut ids = HashSet::new();
        for pattern in &self.patterns {
            pattern.validate()?;
            if !ids.insert(pattern.id) {
                return Err("Duplicate laser pattern ID");
            }
        }
        let mut fixtures = HashSet::new();
        for projector in &self.projectors {
            if !fixtures.insert(projector.fixture_uid) {
                return Err("Duplicate laser projector ID");
            }
            for layer in projector.layers.layers() {
                if !ids.contains(&layer.pattern_id) {
                    return Err("A laser layer references a missing pattern");
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Give two independently targetable layers the same source asset.
    fn pair() -> [LaserLayer; 2] {
        let first = LaserLayer {
            id: LayerId(Uuid::from_u128(1)),
            pattern_id: PatternId(Uuid::from_u128(3)),
            phase: 0.0,
            speed: 0.0,
            intensity: 100.0,
        };
        let second = LaserLayer {
            id: LayerId(Uuid::from_u128(2)),
            phase: 180.0,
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
        assert_eq!(
            snapshot[0]["pattern_id"],
            "00000000000000000000000000000003"
        );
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
        let invalid = LaserLayer {
            phase: f32::NAN,
            ..first
        };
        assert!(LayerStack::try_from(vec![invalid]).is_err());
    }
}
