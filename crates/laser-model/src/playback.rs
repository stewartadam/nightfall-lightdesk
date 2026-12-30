// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Portable cue tracking for virtual laser layers. No renderer, device or wall clock.

use std::{collections::HashMap, time::Duration};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{LaserLayer, LaserLibrary, LayerId, PatternId, deserialize_id};

/// A release affects just this control in the originating source.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub enum LayerControl {
    /// Shared pattern reference.
    Pattern,
    /// Phase offset in degrees.
    Phase,
    /// Signed revolutions per minute.
    Speed,
    /// Gain in percent.
    Intensity,
}

/// Typed values keep a pattern choice distinct from numeric controls during fades.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", deny_unknown_fields)]
#[typeshare::typeshare]
pub enum LayerValue {
    /// Select a named shared asset by stable identity.
    Pattern(#[typeshare(serialized_as = "String")] PatternId),
    /// Override the phase offset in degrees.
    Phase(f32),
    /// Override the signed rate in revolutions per minute.
    Speed(f32),
    /// Override the layer gain before the projector master.
    Intensity(f32),
    /// Remove a single override and expose the lower priority value.
    Release(LayerControl),
}

impl LayerValue {
    /// Identify the slot overwritten by this assertion, including releases.
    pub fn control(self) -> LayerControl {
        match self {
            Self::Pattern(_) => LayerControl::Pattern,
            Self::Phase(_) => LayerControl::Phase,
            Self::Speed(_) => LayerControl::Speed,
            Self::Intensity(_) => LayerControl::Intensity,
            Self::Release(control) => control,
        }
    }
}

/// A sparse instruction, stored in drawing-order-independent form.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[typeshare::typeshare]
pub struct LayerAssertion {
    /// Projector owning the layer.
    #[serde(
        serialize_with = "uuid::serde::simple::serialize",
        deserialize_with = "deserialize_id"
    )]
    #[typeshare(serialized_as = "String")]
    pub fixture_uid: Uuid,
    /// Instance identity local to this projector.
    #[typeshare(serialized_as = "String")]
    pub layer_id: LayerId,
    /// The sole control this instruction modifies.
    pub value: LayerValue,
}

impl LayerAssertion {
    /// Validate against the current library even if a higher-priority source masks this value.
    fn evaluate(self, library: &LaserLibrary) -> Result<(usize, usize, LaserLayer), &'static str> {
        let projector = library
            .projectors
            .iter()
            .position(|p| p.fixture_uid == self.fixture_uid)
            .ok_or("Unknown laser projector")?;
        let layers = library.projectors[projector].layers.layers();
        let index = layers
            .iter()
            .position(|layer| layer.id == self.layer_id)
            .ok_or("Unknown laser layer target")?;
        let mut layer = layers[index];
        match self.value {
            LayerValue::Pattern(id) => {
                if !library.patterns.iter().any(|pattern| pattern.id == id) {
                    return Err("Missing laser pattern override");
                }
                layer.pattern_id = id;
            }
            LayerValue::Phase(value) => layer.phase = value,
            LayerValue::Speed(value) => layer.speed = value,
            LayerValue::Intensity(value) => layer.intensity = value,
            LayerValue::Release(_) => {}
        }
        layer.validate()?;
        Ok((projector, index, layer))
    }
}

/// Last assertion per target and control for one playback source. Rebuild on seek.
#[derive(Clone, Debug, Default)]
pub struct LayerTrack(HashMap<(Uuid, LayerId, LayerControl), LayerAssertion>);

impl LayerTrack {
    /// Apply an ordered batch atomically. Omitted controls continue tracking.
    pub fn apply(
        &mut self,
        library: &LaserLibrary,
        batch: &[LayerAssertion],
    ) -> Result<(), &'static str> {
        for assertion in batch {
            assertion.evaluate(library)?;
        }
        for assertion in batch {
            let key = (
                assertion.fixture_uid,
                assertion.layer_id,
                assertion.value.control(),
            );
            if matches!(assertion.value, LayerValue::Release(_)) {
                self.0.remove(&key);
            } else {
                self.0.insert(key, *assertion);
            }
        }
        Ok(())
    }
}

impl LaserLibrary {
    /// Resolve active sources from lowest to highest desk priority into an independent revision.
    pub fn resolve_layers(&self, sources: &[&LayerTrack]) -> Result<Self, &'static str> {
        self.validate()?;
        let mut resolved = self.clone();
        for source in sources {
            for assertion in source.0.values() {
                let (projector, index, layer) = assertion.evaluate(&resolved)?;
                resolved.projectors[projector].layers.0[index] = layer;
            }
        }
        Ok(resolved)
    }
}

impl LaserLayer {
    /// Evaluate a constant-rate segment at a show-time offset from its phase anchor.
    pub fn phase_at(&self, elapsed: Duration) -> f32 {
        let angle = f64::from(self.phase) + elapsed.as_secs_f64() * f64::from(self.speed) * 6.0;
        (angle.rem_euclid(360.0) as f32) % 360.0
    }
}
