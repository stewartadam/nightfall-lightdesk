// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Portable projector layers and their references to shared laser patterns.

pub mod playback;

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

/// Cartesian vector point with packed 0xRRGGBB color.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(deny_unknown_fields)]
pub struct LaserVertex {
    /// Horizontal position in the unit field.
    pub x: f32,
    /// Vertical position in the unit field.
    pub y: f32,
    /// Color of the segment leaving this point.
    pub rgb: u32,
}

/// Explicit point allowances for the virtual scanner, independent of physical calibration.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LaserTiming {
    /// Additional dark points before starting a stroke.
    pub blank_before: u8,
    /// Additional dark points after each stroke.
    pub blank_after: u8,
    /// Permit one extra sample at sharp turns.
    pub corner_dwell: bool,
}

/// A named shared path. Saving an edit preserves the pattern ID.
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
    /// Ordered lit strokes. Travel between strokes is always blanked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strokes: Option<Vec<Vec<LaserVertex>>>,
    /// Optional virtual timing profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<LaserTiming>,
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
        if self
            .timing
            .is_some_and(|t| t.blank_before > 32 || t.blank_after > 32)
        {
            return Err("Laser blanking must be between 0 and 32 samples");
        }
        if self.shape == "vector" {
            let strokes = self.strokes.as_ref().ok_or("Missing vector strokes")?;
            if strokes.is_empty() || strokes.iter().map(Vec::len).sum::<usize>() > 512 {
                return Err("Vector patterns need 1 to 512 vertices");
            }
            for stroke in strokes {
                if stroke.len() < 2
                    || stroke
                        .iter()
                        .all(|v| (v.x, v.y) == (stroke[0].x, stroke[0].y))
                {
                    return Err("Each stroke requires two distinct positions");
                }
                if stroke.iter().any(|v| {
                    !(-1.0..=1.0).contains(&v.x) || !(-1.0..=1.0).contains(&v.y) || v.rgb > 0xffffff
                }) {
                    return Err("Invalid vector coordinates or RGB color");
                }
            }
        } else if self.strokes.is_some()
            || !matches!(
                self.shape.as_str(),
                "fan" | "line" | "wave" | "circle" | "tunnel" | "disconnected"
            )
        {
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

impl LaserLayer {
    /// Validate layer-local controls after loading or applying desk assertions.
    fn validate(&self) -> Result<(), &'static str> {
        if !(0.0..=359.0).contains(&self.phase)
            || !(-60.0..=60.0).contains(&self.speed)
            || !(0.0..=100.0).contains(&self.intensity)
        {
            return Err("Laser layer phase, speed or intensity out of range");
        }
        Ok(())
    }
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
            layer.validate()?;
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
    use std::time::Duration;

    use playback::{LayerAssertion, LayerControl, LayerTrack, LayerValue};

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

    /// Persist the drawing, scanner timing and stroke colors as a single shared asset.
    #[test]
    fn vector_roundtrip_preserves_boundaries_and_rejects_invalid_inputs() {
        let mut path = rig().patterns.remove(0);
        path.shape = "vector".into();
        let a = LaserVertex {
            x: -0.2,
            y: 0.,
            rgb: 0xff0000,
        };
        let b = LaserVertex {
            x: 0.2,
            y: 0.,
            rgb: 0x00ff00,
        };
        path.strokes = Some(vec![vec![a, b], vec![b, a]]);
        path.timing = Some(LaserTiming {
            blank_before: 2,
            blank_after: 3,
            corner_dwell: true,
        });
        assert!(path.validate().is_ok());
        let wire = serde_json::to_value(&path).unwrap();
        assert_eq!(wire["timing"]["cornerDwell"], true);
        assert_eq!(serde_json::from_value::<LaserPattern>(wire).unwrap(), path);
        for invalid in [
            vec![a],
            vec![a, a],
            vec![a, LaserVertex { x: 1.1, ..b }],
            vec![
                a,
                LaserVertex {
                    rgb: 0x1000000,
                    ..b
                },
            ],
            vec![a, b].repeat(257),
        ] {
            path.strokes = Some(vec![invalid]);
            assert!(path.validate().is_err());
        }
    }

    /// Reuse the same local layer IDs on two fixtures to catch cross-projector leakage.
    fn rig() -> LaserLibrary {
        LaserLibrary {
            patterns: [(3, "fan"), (4, "circle")]
                .map(|(id, shape)| LaserPattern {
                    id: PatternId(Uuid::from_u128(id)),
                    name: shape.into(),
                    shape: shape.into(),
                    strokes: None,
                    timing: None,
                    scale: 100.0,
                    rotation: 0.0,
                })
                .to_vec(),
            projectors: [5, 6]
                .map(|id| LaserProjector {
                    fixture_uid: Uuid::from_u128(id),
                    layers: LayerStack::try_from(pair().to_vec()).unwrap(),
                })
                .to_vec(),
        }
    }

    /// Bind an assertion to the first fixture without relying on layer position.
    fn assertion(layer: LaserLayer, value: LayerValue) -> LayerAssertion {
        LayerAssertion {
            fixture_uid: Uuid::from_u128(5),
            layer_id: layer.id,
            value,
        }
    }

    /// Reorder, save, seek and release across two independently controlled shared instances.
    #[test]
    fn tracked_values_follow_identity_through_reordering_and_seek() {
        let [a, b] = pair();
        let mut library = rig();
        let circle = library.patterns[1].id;
        let cues = [
            assertion(a, LayerValue::Intensity(40.0)),
            assertion(b, LayerValue::Speed(-10.0)),
        ];
        let mut sequence = LayerTrack::default();
        sequence.apply(&library, &cues[..1]).unwrap();
        sequence.apply(&library, &cues[1..]).unwrap();
        let mut fx = LayerTrack::default();
        fx.apply(&library, &[assertion(b, LayerValue::Phase(30.0))])
            .unwrap();
        let mut programmer = LayerTrack::default();
        programmer
            .apply(
                &library,
                &[
                    assertion(a, LayerValue::Pattern(circle)),
                    assertion(a, LayerValue::Intensity(90.0)),
                ],
            )
            .unwrap();
        library.projectors[0].layers.move_layer(a.id, 1).unwrap();
        let active = library
            .resolve_layers(&[&sequence, &fx, &programmer])
            .unwrap();
        let layers = active.projectors[0].layers.layers();
        assert_eq!(layers[0].id, b.id);
        assert_eq!(layers[0].phase_at(Duration::from_millis(1500)), 300.0);
        assert_eq!(layers[1].pattern_id, circle);
        assert_eq!(layers[1].intensity, 90.0);
        assert_eq!(active.projectors[1].layers.layers(), pair());
        programmer
            .apply(
                &library,
                &[assertion(a, LayerValue::Release(LayerControl::Pattern))],
            )
            .unwrap();
        let release = library
            .resolve_layers(&[&sequence, &fx, &programmer])
            .unwrap();
        let released = release.projectors[0].layers.layers()[1];
        assert_eq!(released.pattern_id, a.pattern_id);
        assert_eq!(released.intensity, 90.0);
        let saved = serde_json::to_string(&(&library, cues)).unwrap();
        let (loaded, instructions): (LaserLibrary, Vec<LayerAssertion>) =
            serde_json::from_str(&saved).unwrap();
        let mut seek = LayerTrack::default();
        seek.apply(&loaded, &instructions).unwrap();
        let replay = loaded.resolve_layers(&[&seek, &fx]).unwrap();
        assert_eq!(replay, library.resolve_layers(&[&sequence, &fx]).unwrap());
        assert_eq!(replay.projectors[0].layers.layers()[1].intensity, 40.0);
        assert_eq!(
            replay.projectors[0].layers.layers()[0].phase_at(Duration::from_millis(1500)),
            300.0
        );
    }

    /// Do not partially install invalid edits or silently retarget deleted assets.
    #[test]
    fn invalid_assertions_leave_the_previous_track_intact() {
        let [a, b] = pair();
        let mut library = rig();
        let mut cue = LayerTrack::default();
        cue.apply(
            &library,
            &[assertion(a, LayerValue::Pattern(library.patterns[1].id))],
        )
        .unwrap();
        let previous = library.resolve_layers(&[&cue]).unwrap();
        for invalid in [
            LayerValue::Phase(f32::NAN),
            LayerValue::Speed(61.0),
            LayerValue::Intensity(-1.0),
            LayerValue::Pattern(PatternId(Uuid::nil())),
        ] {
            assert!(
                cue.apply(
                    &library,
                    &[
                        assertion(a, LayerValue::Intensity(0.0)),
                        assertion(b, invalid)
                    ]
                )
                .is_err()
            );
            assert_eq!(library.resolve_layers(&[&cue]).unwrap(), previous);
        }
        library.patterns.pop();
        assert!(library.resolve_layers(&[&cue]).is_err());
        cue.apply(
            &library,
            &[assertion(a, LayerValue::Release(LayerControl::Pattern))],
        )
        .unwrap();
        assert_eq!(library.resolve_layers(&[&cue]).unwrap(), library);
        cue.apply(&library, &[assertion(a, LayerValue::Phase(40.0))])
            .unwrap();
        library.projectors.remove(0);
        assert!(library.resolve_layers(&[&cue]).is_err());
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
