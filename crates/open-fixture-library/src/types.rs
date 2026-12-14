// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The `type` of OFL capabilities and wheel slots, such as `ShutterStrobe` or `Gobo`
//!
//! See: https://github.com/OpenLightingProject/open-fixture-library/blob/master/docs/capability-types.md

use serde::{Deserialize, Serialize};

/// What an OFL capability does, from its `type` property.
///
/// The variants are the types in OFL's `schemas/capability.json`. A type this crate
/// does not know yet loads as [`OflCapabilityType::Unknown`] so newer fixtures still
/// import. Converting to a string gives the type's OFL name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, strum::Display)]
pub enum OflCapabilityType {
    /// A range that does nothing.
    NoFunction,
    /// Opens, closes or strobes the shutter.
    ShutterStrobe,
    /// Sets the speed of a strobe chosen on another channel.
    StrobeSpeed,
    /// Sets the flash length of a strobe chosen on another channel.
    StrobeDuration,
    /// Dims the whole fixture.
    Intensity,
    /// Dims one emitter color.
    ColorIntensity,
    /// Picks a preset color.
    ColorPreset,
    /// Sets the color temperature.
    ColorTemperature,
    /// Moves to a pan angle.
    Pan,
    /// Pans continuously.
    PanContinuous,
    /// Moves to a tilt angle.
    Tilt,
    /// Tilts continuously.
    TiltContinuous,
    /// Sets the speed or time of pan and tilt moves.
    PanTiltSpeed,
    /// Selects a wheel slot.
    WheelSlot,
    /// Shakes the selected wheel slot.
    WheelShake,
    /// Rotates the selected wheel slot, such as a rotating gobo, in place.
    WheelSlotRotation,
    /// Rotates the whole wheel.
    WheelRotation,
    /// Runs a built-in effect.
    Effect,
    /// Sets the speed of the running effect.
    EffectSpeed,
    /// Sets the duration of the running effect.
    EffectDuration,
    /// Sets an effect-specific parameter.
    EffectParameter,
    /// Sets the sound sensitivity of sound-driven programs.
    SoundSensitivity,
    /// Sets the beam angle without a zoom lens, as on some LED fixtures.
    BeamAngle,
    /// Moves the beam without pan and tilt, as on some LED fixtures.
    BeamPosition,
    /// Sets the focus distance.
    Focus,
    /// Sets the zoom angle.
    Zoom,
    /// Opens or closes the iris.
    Iris,
    /// Runs an iris effect such as pulsing.
    IrisEffect,
    /// Inserts frost.
    Frost,
    /// Runs a frost effect such as pulsing.
    FrostEffect,
    /// Inserts or rotates a prism.
    Prism,
    /// Rotates the inserted prism.
    PrismRotation,
    /// Inserts a framing blade.
    BladeInsertion,
    /// Rotates a framing blade.
    BladeRotation,
    /// Rotates the whole framing system.
    BladeSystemRotation,
    /// Sets fog output and fog type together.
    Fog,
    /// Sets fog output.
    FogOutput,
    /// Picks the fog type, such as fog or haze.
    FogType,
    /// Rotates something not otherwise named, such as a fixture head.
    Rotation,
    /// Sets a speed not otherwise named.
    Speed,
    /// Sets a time not otherwise named.
    Time,
    /// Runs a maintenance command, such as a reset or lamp toggle.
    Maintenance,
    /// A function none of the other types fits.
    Generic,
    /// A type this crate does not know, with its name as written.
    #[serde(untagged)]
    #[strum(default)]
    Unknown(String),
}

impl OflCapabilityType {
    /// Returns the entity properties that carry this type's physical value, in the
    /// order to try them, such as `["speed", "duration"]` for a shutter strobe.
    ///
    /// Each name is a capability property as the schema spells it, read either as a
    /// fixed value or as its `Start`/`End` pair. Slot numbers are left out: they pick
    /// a wheel slot rather than state a physical value.
    pub fn entity_properties(&self) -> &'static [&'static str] {
        use OflCapabilityType::*;
        match self {
            Intensity | ColorIntensity => &["brightness"],
            ColorPreset | ColorTemperature => &["colorTemperature"],
            ShutterStrobe | PanTiltSpeed => &["speed", "duration"],
            StrobeSpeed | EffectSpeed | Speed | IrisEffect | FrostEffect | PanContinuous
            | TiltContinuous => &["speed"],
            StrobeDuration | EffectDuration => &["duration"],
            Pan | Tilt | Zoom | BeamAngle | BladeRotation | BladeSystemRotation => &["angle"],
            WheelShake => &["shakeSpeed", "shakeAngle"],
            WheelSlotRotation | WheelRotation | Prism | PrismRotation | Rotation => {
                &["speed", "angle"]
            }
            Effect => &["speed", "duration", "parameter"],
            EffectParameter | Maintenance => &["parameter"],
            SoundSensitivity => &["soundSensitivity"],
            BeamPosition => &["horizontalAngle", "verticalAngle"],
            Focus => &["distance"],
            Iris => &["openPercent"],
            Frost => &["frostIntensity"],
            BladeInsertion => &["insertion"],
            Fog | FogOutput => &["fogOutput"],
            Time => &["time"],
            NoFunction | WheelSlot | FogType | Generic | Unknown(_) => &[],
        }
    }
}

/// What a `ShutterStrobe` capability does to the shutter, from its `shutterEffect`
/// property.
///
/// The variants are the effects in OFL's `schemas/capability.json`. An unknown effect
/// loads as [`OflShutterEffect::Unknown`], and converting to a string gives the
/// effect's OFL name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, strum::Display)]
pub enum OflShutterEffect {
    /// Holds the shutter open.
    Open,
    /// Holds the shutter closed.
    Closed,
    /// Flashes the shutter.
    Strobe,
    /// Flashes with soft fades in and out.
    Pulse,
    /// Flashes that fade in and cut out.
    RampUp,
    /// Flashes that cut in and fade out.
    RampDown,
    /// Flashes that fade in and out.
    RampUpDown,
    /// Flashes in an irregular lightning pattern.
    Lightning,
    /// Flashes in short spikes.
    Spikes,
    /// Flashes in bursts.
    Burst,
    /// An effect this crate does not know, with its name as written.
    #[serde(untagged)]
    #[strum(default)]
    Unknown(String),
}

/// What an OFL wheel slot holds, from its `type` property.
///
/// The variants are the types in OFL's `schemas/wheel-slot.json`. An unknown type
/// loads as [`OflWheelSlotType::Unknown`], and converting to a string gives the
/// type's OFL name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, strum::Display)]
pub enum OflWheelSlotType {
    /// An empty slot that lets the beam through.
    Open,
    /// A slot that blocks the beam.
    Closed,
    /// A color filter.
    Color,
    /// A gobo.
    Gobo,
    /// A prism.
    Prism,
    /// A fixed iris aperture.
    Iris,
    /// A frost filter.
    Frost,
    /// The first slot of an animation wheel's continuous image.
    AnimationGoboStart,
    /// The last slot of an animation wheel's continuous image.
    AnimationGoboEnd,
    /// A type this crate does not know, with its name as written.
    #[serde(untagged)]
    #[strum(default)]
    Unknown(String),
}

#[cfg(test)]
mod tests;
