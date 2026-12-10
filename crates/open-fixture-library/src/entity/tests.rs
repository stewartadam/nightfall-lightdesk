// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use super::*;

/// Builds the entity a number with a unit parses to.
fn number(value: f32, unit: OflUnit) -> OflEntity {
    OflEntity {
        value,
        unit,
        keyword: false,
    }
}

/// Builds the entity a keyword parses to.
fn keyword(value: f32) -> OflEntity {
    OflEntity {
        value,
        unit: OflUnit::Percent,
        keyword: true,
    }
}

/// Parses a capability object from JSON.
fn capability(json: serde_json::Value) -> OflCapability {
    serde_json::from_value(json).expect("capability JSON should parse")
}

/// Verifies every unit suffix parses, including the ones that end like a shorter
/// suffix (`ms` and `s`, `m^3/min` and `m`), and that a bare number is unitless.
#[test]
fn entities_parse_numbers_with_units() {
    let cases = [
        ("10Hz", number(10.0, OflUnit::Hertz)),
        ("120bpm", number(120.0, OflUnit::BeatsPerMinute)),
        ("-20rpm", number(-20.0, OflUnit::RoundsPerMinute)),
        ("540deg", number(540.0, OflUnit::Degrees)),
        ("-90.5deg", number(-90.5, OflUnit::Degrees)),
        ("2.5m", number(2.5, OflUnit::Meters)),
        ("3200K", number(3200.0, OflUnit::Kelvin)),
        ("8000lm", number(8000.0, OflUnit::Lumens)),
        ("2s", number(2.0, OflUnit::Seconds)),
        ("500ms", number(500.0, OflUnit::Milliseconds)),
        ("1.5m^3/min", number(1.5, OflUnit::CubicMetersPerMinute)),
        ("50%", number(50.0, OflUnit::Percent)),
        ("-3", number(-3.0, OflUnit::None)),
    ];
    for (text, expected) in cases {
        assert_eq!(OflEntity::parse(text), Some(expected), "{text}");
    }
}

/// Verifies keywords resolve to OFL's documented percentages, with reverse and
/// counter-clockwise speeds negative, and that unknown text gives nothing.
#[test]
fn entities_resolve_keywords_to_percentages() {
    let cases = [
        ("stop", keyword(0.0)),
        ("slow", keyword(1.0)),
        ("fast", keyword(100.0)),
        ("slow reverse", keyword(-1.0)),
        ("fast CCW", keyword(-100.0)),
        ("near", keyword(1.0)),
        ("warm", keyword(-100.0)),
        ("CTB", keyword(100.0)),
        ("closed", keyword(0.0)),
        ("open", keyword(100.0)),
    ];
    for (text, expected) in cases {
        assert_eq!(OflEntity::parse(text), Some(expected), "{text}");
    }
    assert_eq!(OflEntity::parse("sideways"), None);
    assert_eq!(OflEntity::parse("10furlongs"), None);
    assert_eq!(OflEntity::parse(""), None);
}

/// Verifies an entity range reads the fixed property for both ends, or the start and
/// end properties, mixing keywords and units as OFL allows, and that a bare JSON
/// number is read as a unitless value.
#[test]
fn entity_range_reads_fixed_or_start_and_end_values() {
    let fixed = capability(serde_json::json!({ "type": "Pan", "angle": "90deg" }));
    let ninety = number(90.0, OflUnit::Degrees);
    assert_eq!(fixed.entity_range("angle"), Some((ninety, ninety)));

    let mixed = capability(serde_json::json!({
        "type": "StrobeSpeed", "speedStart": "slow", "speedEnd": "20Hz"
    }));
    assert_eq!(
        mixed.entity_range("speed"),
        Some((keyword(1.0), number(20.0, OflUnit::Hertz)))
    );

    let parameter = capability(serde_json::json!({
        "type": "EffectParameter", "parameterStart": 1, "parameterEnd": 10
    }));
    assert_eq!(
        parameter.entity_range("parameter"),
        Some((number(1.0, OflUnit::None), number(10.0, OflUnit::None)))
    );

    assert_eq!(fixed.entity_range("speed"), None);
    let half = capability(serde_json::json!({ "type": "Zoom", "angleStart": "10deg" }));
    assert_eq!(half.entity_range("angle"), None);
}
