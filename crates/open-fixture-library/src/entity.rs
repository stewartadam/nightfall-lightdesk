// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Entity values of OFL capabilities, such as `"10Hz"`, `"540deg"`, `"50%"` or `"slow"`
//!
//! See: https://github.com/OpenLightingProject/open-fixture-library/blob/master/docs/capability-types.md

use crate::schema::OflCapability;

/// The unit an OFL entity value is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OflUnit {
    /// A plain number, such as a slot number or an effect parameter.
    None,
    /// Percent of the entity's range; keywords resolve to this unit.
    Percent,
    /// Hertz (`Hz`).
    Hertz,
    /// Beats per minute (`bpm`).
    BeatsPerMinute,
    /// Rounds per minute (`rpm`); positive turns clockwise.
    RoundsPerMinute,
    /// Degrees (`deg`).
    Degrees,
    /// Metres (`m`).
    Meters,
    /// Kelvin (`K`).
    Kelvin,
    /// Lumens (`lm`).
    Lumens,
    /// Seconds (`s`).
    Seconds,
    /// Milliseconds (`ms`).
    Milliseconds,
    /// Cubic metres per minute (`m^3/min`).
    CubicMetersPerMinute,
}

/// Unit suffixes, longest first so `ms` is tried before `s` and `m^3/min` before `m`.
const UNIT_SUFFIXES: [(&str, OflUnit); 11] = [
    ("m^3/min", OflUnit::CubicMetersPerMinute),
    ("bpm", OflUnit::BeatsPerMinute),
    ("rpm", OflUnit::RoundsPerMinute),
    ("deg", OflUnit::Degrees),
    ("Hz", OflUnit::Hertz),
    ("lm", OflUnit::Lumens),
    ("ms", OflUnit::Milliseconds),
    ("%", OflUnit::Percent),
    ("m", OflUnit::Meters),
    ("K", OflUnit::Kelvin),
    ("s", OflUnit::Seconds),
];

/// Keywords and the percentage each stands for, from OFL's capability type docs.
///
/// No keyword means different things in different entities, so one table serves them all.
const KEYWORD_PERCENTS: [(&str, f32); 39] = [
    ("fast reverse", -100.0),
    ("slow reverse", -1.0),
    ("fast CCW", -100.0),
    ("slow CCW", -1.0),
    ("slow CW", 1.0),
    ("fast CW", 100.0),
    ("stop", 0.0),
    ("slow", 1.0),
    ("fast", 100.0),
    ("instant", 0.0),
    ("short", 1.0),
    ("long", 100.0),
    ("near", 1.0),
    ("far", 100.0),
    ("off", 0.0),
    ("dark", 1.0),
    ("bright", 100.0),
    ("warm", -100.0),
    ("CTO", -100.0),
    ("default", 0.0),
    ("cold", 100.0),
    ("CTB", 100.0),
    ("weak", 1.0),
    ("strong", 100.0),
    ("closed", 0.0),
    ("narrow", 1.0),
    ("wide", 100.0),
    ("left", -100.0),
    ("center", 0.0),
    ("right", 100.0),
    ("top", -100.0),
    ("bottom", 100.0),
    ("low", 1.0),
    ("high", 100.0),
    ("small", 1.0),
    ("big", 100.0),
    ("out", 0.0),
    ("in", 100.0),
    ("open", 100.0),
];

/// One entity value: a number and the unit it is written in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OflEntity {
    /// The number, with keywords resolved to their percentage.
    pub value: f32,
    /// The unit of `value`.
    pub unit: OflUnit,
    /// Whether the value was written as a keyword such as `"slow"`.
    pub keyword: bool,
}

impl OflEntity {
    /// Parses an entity string such as `"10Hz"`, `"-90deg"`, `"50%"`, `"1.5"` or `"slow"`.
    ///
    /// Returns `None` for text that is neither a number with a known unit nor a known keyword.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if let Some((_, percent)) = KEYWORD_PERCENTS
            .iter()
            .find(|(keyword, _)| *keyword == text)
        {
            return Some(Self {
                value: *percent,
                unit: OflUnit::Percent,
                keyword: true,
            });
        }
        let (number, unit) = UNIT_SUFFIXES
            .iter()
            .find_map(|(suffix, unit)| Some((text.strip_suffix(suffix)?, *unit)))
            .unwrap_or((text, OflUnit::None));
        let value: f32 = number.trim().parse().ok()?;
        value.is_finite().then_some(Self {
            value,
            unit,
            keyword: false,
        })
    }

    /// Reads an entity from a JSON value: a string as [`OflEntity::parse`] reads it, or a
    /// bare number as a unitless value.
    fn from_json(value: &serde_json::Value) -> Option<Self> {
        match value {
            serde_json::Value::String(text) => Self::parse(text),
            serde_json::Value::Number(number) => {
                let value = number.as_f64()? as f32;
                value.is_finite().then_some(Self {
                    value,
                    unit: OflUnit::None,
                    keyword: false,
                })
            }
            _ => None,
        }
    }
}

impl OflCapability {
    /// Returns an entity property's values at the start and end of the DMX range.
    ///
    /// `property` is the base name, such as `"speed"` or `"angle"`. A capability writes
    /// either the fixed `property` (returned for both ends) or `propertyStart` and
    /// `propertyEnd`. Returns `None` when the property is absent or does not parse.
    pub fn entity_range(&self, property: &str) -> Option<(OflEntity, OflEntity)> {
        let entity = |name: &str| OflEntity::from_json(self.extra.get(name)?);
        if let Some(fixed) = self.extra.get(property) {
            let fixed = OflEntity::from_json(fixed)?;
            return Some((fixed, fixed));
        }
        let start = entity(&format!("{property}Start"))?;
        let end = entity(&format!("{property}End"))?;
        Some((start, end))
    }
}

#[cfg(test)]
mod tests;
