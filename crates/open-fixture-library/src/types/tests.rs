// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use super::*;

/// Parses a capability type from its JSON string.
fn parse(name: &str) -> OflCapabilityType {
    serde_json::from_value(serde_json::Value::String(name.to_string())).unwrap()
}

/// Known types load as their variants and print their OFL names.
#[test]
fn known_types_round_trip_by_name() {
    assert_eq!(parse("WheelSlot"), OflCapabilityType::WheelSlot);
    assert_eq!(parse("ShutterStrobe").to_string(), "ShutterStrobe");
    assert_eq!(
        serde_json::to_value(OflCapabilityType::PanTiltSpeed).unwrap(),
        "PanTiltSpeed"
    );
}

/// A type added to OFL after this crate keeps its name instead of failing the import.
#[test]
fn unknown_types_keep_their_name() {
    let unknown = parse("LaserScan");
    assert_eq!(unknown, OflCapabilityType::Unknown("LaserScan".to_string()));
    assert_eq!(unknown.to_string(), "LaserScan");
    assert_eq!(serde_json::to_value(&unknown).unwrap(), "LaserScan");
    assert!(unknown.entity_properties().is_empty());
}

/// Wheel slot types and shutter effects load by name and keep unknown names.
#[test]
fn slot_types_and_shutter_effects_load_by_name() {
    let slot: OflWheelSlotType = serde_json::from_value("AnimationGoboEnd".into()).unwrap();
    assert_eq!(slot, OflWheelSlotType::AnimationGoboEnd);
    let effect: OflShutterEffect = serde_json::from_value("RampUpDown".into()).unwrap();
    assert_eq!(effect, OflShutterEffect::RampUpDown);
    assert_eq!(effect.to_string(), "RampUpDown");
    let unknown: OflShutterEffect = serde_json::from_value("Flicker".into()).unwrap();
    assert_eq!(unknown.to_string(), "Flicker");
}

/// Entity properties follow the capability schema, in the order the importer tries them.
#[test]
fn entity_properties_follow_the_schema() {
    assert_eq!(
        OflCapabilityType::ShutterStrobe.entity_properties(),
        ["speed", "duration"]
    );
    assert_eq!(
        OflCapabilityType::BeamPosition.entity_properties(),
        ["horizontalAngle", "verticalAngle"]
    );
    assert!(OflCapabilityType::WheelSlot.entity_properties().is_empty());
}
