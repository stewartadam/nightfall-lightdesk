// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Schema 36 → 37: rotations of old built-in fixtures are given in X-Y-Z order.
//!
//! Built-in fixtures used to be drawn by dedicated renderers, which applied a placement's Euler
//! angles in Z-Y-X order. Fixtures drawn from GDTF geometry apply them in X-Y-Z order. A built-in
//! fixture from before built-ins had geometry is now drawn from the current type's geometry, so
//! its saved angles would tilt it wherever two or more axes are rotated. This step rewrites those
//! angles so that every such fixture keeps the orientation it was placed in.
//!
//! Fixtures from imported files, and built-ins patched since they had geometry, were placed in
//! X-Y-Z order and stay as they are. The sample show and store commands patch built-ins without
//! recording a version, so those are told apart by their channels.

use serde_json::{Map, Value};

/// Largest difference between two matrix entries that still counts as the same orientation.
const SAME_ORIENTATION: f64 = 1e-6;

/// Sine of the Y angle from which X and Z turn about the same axis and can't be told apart.
const GIMBAL_LOCK_SINE: f64 = 0.999_999_9;

/// A 3x3 rotation matrix, indexed by row and then column.
type Matrix = [[f64; 3]; 3];

/// A built-in type that was drawn by a dedicated renderer.
struct RenderedBuiltin {
    /// Model name, under the make "Generic".
    model: &'static str,
    /// Version string recorded by fixtures patched before the type had geometry.
    asset_etag: &'static str,
}

/// Built-in types that existed before built-ins had geometry, with the version they had then.
const RENDERED_BUILTINS: [RenderedBuiltin; 11] = [
    RenderedBuiltin {
        model: "100-segment LED Bar",
        asset_etag: "builtin:generic-100-segment-led-bar:v1",
    },
    RenderedBuiltin {
        model: "10-segment Rotating RGBW Bar",
        asset_etag: "builtin:generic-10-segment-rotating-rgbw-bar:v1",
    },
    RenderedBuiltin {
        model: "12-segment RGBW Bar",
        asset_etag: "builtin:generic-12-segment-rgbw-bar:v1",
    },
    RenderedBuiltin {
        model: "RGBPixelTape 180ch",
        asset_etag: "builtin:generic-rgb-pixeltape-180ch:v1",
    },
    RenderedBuiltin {
        model: "RGBPixelTape 120ch GRB",
        asset_etag: "builtin:generic-rgb-pixeltape-120ch-grb:v1",
    },
    RenderedBuiltin {
        model: "RGBPixelTape 120ch RGB",
        asset_etag: "builtin:generic-rgb-pixeltape-120ch-rgb:v1",
    },
    RenderedBuiltin {
        model: "Strobe Matrix",
        asset_etag: "builtin:generic-strobe-matrix:v1",
    },
    RenderedBuiltin {
        model: "RGB Strobe Bar 168ch",
        asset_etag: "builtin:generic-rgb-strobe-bar-168ch:v1",
    },
    RenderedBuiltin {
        model: "12-segment Rotating Wash Beam",
        asset_etag: "builtin:generic-12-segment-rotating-wash-beam:v1",
    },
    RenderedBuiltin {
        model: "Moving Head Spot 16ch",
        asset_etag: "builtin:generic-moving-head-spot-16ch:v1",
    },
    RenderedBuiltin {
        model: "Moving Head RGBW",
        asset_etag: "builtin:generic-moving-head-rgbw:v1",
    },
];

/// Rewrites the rotation of every fixture patched from an old built-in type from Z-Y-X to X-Y-Z
/// order, keeping its orientation.
///
/// A type counts as an old built-in when its make and model match one and it records the version
/// from before built-ins had geometry, or records none and its channels don't come from a GDTF
/// description. Angles that give the same orientation in both orders, such as a turn about one
/// axis, are kept as they were typed.
pub(super) fn migrate_v36_to_v37(showfile: &mut Value) -> Result<(), String> {
    let Some(fixtures) = showfile
        .get_mut("fixtures")
        .filter(|value| !value.is_null())
    else {
        return Ok(());
    };
    let old_builtins: Vec<bool> = match fixtures.get("types") {
        None => return Ok(()),
        Some(Value::Array(types)) => types.iter().map(is_old_builtin).collect(),
        Some(_) => return Err("showfile fixture types must be an array".to_string()),
    };
    let patch = match fixtures.get_mut("patch") {
        None => return Ok(()),
        Some(Value::Array(patch)) => patch,
        Some(_) => return Err("showfile fixture patch must be an array".to_string()),
    };

    let mut migrated = 0;
    for fixture in patch.iter_mut() {
        let is_old_builtin = fixture
            .get("type")
            .and_then(Value::as_u64)
            .and_then(|index| old_builtins.get(usize::try_from(index).ok()?))
            .is_some_and(|old_builtin| *old_builtin);
        if !is_old_builtin {
            continue;
        }
        let Some(rotation) = fixture
            .pointer_mut("/placement/rotation")
            .and_then(Value::as_object_mut)
        else {
            continue;
        };
        if let Some(converted) = zyx_to_xyz_degrees(read_angles(rotation)?) {
            for (axis, angle) in ["x", "y", "z"].into_iter().zip(converted) {
                rotation.insert(axis.to_string(), Value::from(angle));
            }
            migrated += 1;
        }
    }
    if migrated > 0 {
        tracing::info!(migrated, "Converted rotations of old built-in fixtures");
    }
    Ok(())
}

/// Returns whether a saved fixture type is a built-in from before built-ins had geometry.
fn is_old_builtin(fixture_type: &Value) -> bool {
    if fixture_type["make"] != "Generic" {
        return false;
    }
    RENDERED_BUILTINS
        .iter()
        .find(|builtin| fixture_type["model"] == builtin.model)
        .is_some_and(|builtin| match &fixture_type["library_asset_etag"] {
            Value::Null => !is_from_gdtf(fixture_type),
            etag => etag == builtin.asset_etag,
        })
}

/// Returns whether a saved type was converted from a GDTF description.
///
/// The conversion records a resting DMX value on every channel, which built-ins from before
/// they had geometry never did. Virtual dimmers have one either way, so they don't count.
fn is_from_gdtf(fixture_type: &Value) -> bool {
    let elements = fixture_type["elements"].as_array();
    elements
        .into_iter()
        .flatten()
        .filter_map(|element| element["parameters"].as_array())
        .flatten()
        .any(|parameter| {
            parameter["dmx_slots"]["type"] != "Virtual" && !parameter["default_dmx"].is_null()
        })
}

/// Reads the X, Y and Z angles of a saved rotation, in degrees. Fails when one isn't a number.
fn read_angles(rotation: &Map<String, Value>) -> Result<[f64; 3], String> {
    let angle = |axis: &str| {
        rotation
            .get(axis)
            .and_then(Value::as_f64)
            .ok_or_else(|| format!("showfile fixture rotation has no numeric {axis} angle"))
    };
    Ok([angle("x")?, angle("y")?, angle("z")?])
}

/// Converts Euler angles in degrees applied in Z-Y-X order (the matrix `Rz · Ry · Rx`) to the
/// X-Y-Z angles (`Rx · Ry · Rz`) of the same orientation.
///
/// Returns `None` when the angles already give that orientation in X-Y-Z order.
fn zyx_to_xyz_degrees(angles: [f64; 3]) -> Option<[f64; 3]> {
    let [x, y, z] = axis_matrices(angles);
    let placed = multiply(&multiply(&z, &y), &x);
    let reread = multiply(&multiply(&x, &y), &z);
    let unchanged = placed
        .iter()
        .flatten()
        .zip(reread.iter().flatten())
        .all(|(placed, reread)| (placed - reread).abs() < SAME_ORIENTATION);
    (!unchanged).then(|| xyz_degrees(&placed))
}

/// Returns the rotation matrices about the X, Y and Z axes for angles in degrees.
fn axis_matrices(angles: [f64; 3]) -> [Matrix; 3] {
    let [(sx, cx), (sy, cy), (sz, cz)] = angles.map(|angle| angle.to_radians().sin_cos());
    [
        [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]],
        [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]],
        [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]],
    ]
}

/// Multiplies two 3x3 matrices.
fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| (0..3).map(|k| a[row][k] * b[k][column]).sum())
    })
}

/// Reads the X-Y-Z Euler angles of a rotation matrix, in degrees.
///
/// With Y at ±90 degrees, X and Z turn about the same axis, so Z is 0 and X holds the whole turn.
fn xyz_degrees(m: &Matrix) -> [f64; 3] {
    let y = m[0][2].clamp(-1.0, 1.0).asin();
    let (x, z) = if m[0][2].abs() < GIMBAL_LOCK_SINE {
        ((-m[1][2]).atan2(m[2][2]), (-m[0][1]).atan2(m[0][0]))
    } else {
        (m[2][1].atan2(m[1][1]), 0.0)
    };
    [x, y, z].map(|angle| tidy_degrees(angle.to_degrees()))
}

/// Rounds away floating-point noise so whole angles stay whole, and writes -180 as 180 and -0
/// as 0.
fn tidy_degrees(degrees: f64) -> f64 {
    let rounded = (degrees * 1e4).round() / 1e4;
    if rounded == -180.0 {
        180.0
    } else {
        rounded + 0.0
    }
}

#[cfg(test)]
mod tests {
    use nightfall_builtin_fixtures::create_builtin_fixture;
    use nightfall_fixtures::placement::PlacementRotation;
    use serde_json::json;

    use super::*;
    use crate::ShowfileSnapshot;
    use crate::migrations::{demo_showfile, migrate_showfile_json, whole_fixtures};

    /// Builds a schema 36 document with one fixture of a type with the given identity.
    fn v36_showfile(make: &str, model: &str, etag: Value, rotation: [f64; 3]) -> Value {
        let [x, y, z] = rotation;
        json!({
            "fixtures": {
                "types": [{ "make": make, "model": model, "library_asset_etag": etag }],
                "patch": [{
                    "type": 0,
                    "placement": {
                        "position": { "x": 1.0, "y": 2.0, "z": 3.0 },
                        "rotation": { "x": x, "y": y, "z": z }
                    }
                }]
            }
        })
    }

    /// Reads the angles of a saved placement.
    fn saved_angles(fixture: &Value) -> [f64; 3] {
        read_angles(fixture["placement"]["rotation"].as_object().unwrap()).unwrap()
    }

    /// Migrates one spot placed at `rotation` and returns its new angles.
    fn migrated_angles(rotation: [f64; 3]) -> [f64; 3] {
        let mut showfile = v36_showfile("Generic", "Moving Head Spot 16ch", Value::Null, rotation);
        migrate_v36_to_v37(&mut showfile).unwrap();
        saved_angles(&showfile["fixtures"]["patch"][0])
    }

    /// Asserts that `after` in X-Y-Z order gives the orientation `before` gave in Z-Y-X order.
    fn assert_same_orientation(before: [f64; 3], after: [f64; 3]) {
        let [x, y, z] = axis_matrices(before);
        let placed = multiply(&multiply(&z, &y), &x);
        let [x, y, z] = axis_matrices(after);
        let drawn = multiply(&multiply(&x, &y), &z);
        for (placed, drawn) in placed.iter().flatten().zip(drawn.iter().flatten()) {
            assert!(
                (placed - drawn).abs() < 1e-5,
                "{before:?} became {after:?}, which points elsewhere"
            );
        }
    }

    /// Checks the angles written for turns about two and three axes, including one that ends
    /// with Y at 90 degrees, where X and Z can't be told apart.
    #[test]
    fn turns_about_several_axes_keep_their_orientation() {
        for (before, after) in [
            ([-90.0, 0.0, 180.0], [90.0, 0.0, 180.0]),
            ([-90.0, -45.0, 0.0], [-90.0, 0.0, -45.0]),
            ([-90.0, -90.0, 0.0], [-90.0, 0.0, -90.0]),
            ([-90.0, -45.0, 180.0], [90.0, 0.0, 135.0]),
            ([0.0, -45.0, 180.0], [0.0, 45.0, 180.0]),
            ([0.0, -90.0, 180.0], [180.0, 90.0, 0.0]),
        ] {
            assert_same_orientation(before, after);
            assert_eq!(migrated_angles(before), after, "from {before:?}");
        }
        for before in [
            [12.5, -35.0, 89.0],
            [90.0, 0.0, 90.0],
            [200.0, 100.0, -300.0],
        ] {
            assert_same_orientation(before, migrated_angles(before));
        }
    }

    /// Checks that angles which mean the same in both orders are kept exactly as typed, even
    /// where another set of angles would describe the same orientation.
    #[test]
    fn turns_that_read_the_same_in_both_orders_are_kept() {
        for angles in [
            [0.0, 0.0, 0.0],
            [-90.0, 0.0, 0.0],
            [0.0, 135.0, 0.0],
            [0.0, 0.0, -270.0],
            [180.0, 180.0, 0.0],
        ] {
            assert_eq!(migrated_angles(angles), angles);
        }
    }

    /// Checks that every old built-in type is converted, whether it records its old version, a
    /// null version or none at all.
    #[test]
    fn old_builtins_are_converted_with_or_without_a_recorded_version() {
        for builtin in &RENDERED_BUILTINS {
            for etag in [Value::Null, Value::from(builtin.asset_etag)] {
                let mut showfile =
                    v36_showfile("Generic", builtin.model, etag, [-90.0, -45.0, 0.0]);
                migrate_v36_to_v37(&mut showfile).unwrap();
                assert_eq!(
                    saved_angles(&showfile["fixtures"]["patch"][0]),
                    [-90.0, 0.0, -45.0],
                    "{}",
                    builtin.model
                );
            }
        }

        let mut showfile =
            v36_showfile("Generic", "Strobe Matrix", Value::Null, [-90.0, -45.0, 0.0]);
        showfile["fixtures"]["types"][0]
            .as_object_mut()
            .unwrap()
            .remove("library_asset_etag");
        migrate_v36_to_v37(&mut showfile).unwrap();
        assert_eq!(
            saved_angles(&showfile["fixtures"]["patch"][0]),
            [-90.0, 0.0, -45.0]
        );
    }

    /// Checks that built-ins patched since they had geometry, imported files that share a
    /// built-in's name, and other fixtures keep their rotation.
    #[test]
    fn fixtures_placed_in_xyz_order_are_untouched() {
        for (make, model, etag) in [
            (
                "Generic",
                "Moving Head Spot 16ch",
                json!("builtin:generic-moving-head-spot-16ch:v2"),
            ),
            (
                "Generic",
                "Strobe Matrix",
                json!("builtin:generic-strobe-matrix:v3"),
            ),
            ("Generic", "Moving Head Spot 16ch", json!("sha256:0123")),
            ("Acme", "Moving Head Spot 16ch", Value::Null),
            ("Generic", "PAR", Value::Null),
        ] {
            let mut showfile = v36_showfile(make, model, etag, [-90.0, -45.0, 0.0]);
            let before = showfile.clone();
            migrate_v36_to_v37(&mut showfile).unwrap();
            assert_eq!(showfile, before, "{make} {model}");
        }
    }

    /// Checks that every current built-in type keeps its rotation when it records no version, as
    /// in a sample show or after a store command.
    #[test]
    fn current_builtins_without_a_recorded_version_are_untouched() {
        for builtin in &RENDERED_BUILTINS {
            let mut fixture = create_builtin_fixture(1, "Generic", builtin.model, "").unwrap();
            assert_eq!(fixture.library_asset_etag, None);
            fixture.placement.rotation = PlacementRotation {
                x: -90.0,
                y: -45.0,
                z: 0.0,
            };
            let mut showfile = serde_json::to_value(ShowfileSnapshot {
                fixtures: vec![fixture],
                ..Default::default()
            })
            .unwrap();
            let before = showfile.clone();
            migrate_v36_to_v37(&mut showfile).unwrap();
            assert_eq!(showfile, before, "{}", builtin.model);
        }
    }

    /// Checks that only the fixtures of an old built-in type change in a show that also uses
    /// other types, and that nothing but the rotation changes.
    #[test]
    fn only_rotations_of_old_builtins_change_in_a_mixed_show() {
        let mut showfile = v36_showfile(
            "Generic",
            "Strobe Matrix",
            json!("builtin:generic-strobe-matrix:v3"),
            [-90.0, -45.0, 0.0],
        );
        let types = showfile["fixtures"]["types"].as_array_mut().unwrap();
        types.push(json!({ "make": "Generic", "model": "Strobe Matrix" }));
        let patch = showfile["fixtures"]["patch"].as_array_mut().unwrap();
        let mut old = patch[0].clone();
        old["type"] = json!(1);
        patch.push(old);
        let mut expected = showfile.clone();
        expected["fixtures"]["patch"][1]["placement"]["rotation"] =
            json!({ "x": -90.0, "y": 0.0, "z": -45.0 });

        migrate_v36_to_v37(&mut showfile).unwrap();

        assert_eq!(showfile, expected);
    }

    /// Checks that the schema 19 demo show, whose fixtures are all old built-ins, keeps every
    /// fixture's orientation through the whole chain of migrations.
    #[test]
    fn old_demo_show_keeps_every_orientation() {
        let mut showfile = demo_showfile();
        let before = showfile["fixtures"].clone();
        migrate_showfile_json(&mut showfile, 19).unwrap();
        let after = whole_fixtures(&showfile);

        let (before, after) = (before.as_array().unwrap(), after.as_array().unwrap());
        assert_eq!(before.len(), after.len());
        let mut changed = 0;
        for (before, after) in before.iter().zip(after) {
            let (before, after) = (saved_angles(before), saved_angles(after));
            assert_same_orientation(before, after);
            changed += usize::from(before != after);
        }
        assert!(changed > 0, "the demo should have fixtures to convert");
    }

    /// Checks that shows without fixtures or placements migrate, and that fixture data of the
    /// wrong kind fails.
    #[test]
    fn missing_data_passes_and_malformed_data_fails() {
        for unchanged in [
            json!({}),
            json!({ "fixtures": null }),
            json!({ "fixtures": { "types": [], "patch": [] } }),
            json!({ "fixtures": {
                "types": [{ "make": "Generic", "model": "Strobe Matrix" }],
                "patch": [{ "type": 0 }]
            }}),
        ] {
            let mut showfile = unchanged.clone();
            migrate_v36_to_v37(&mut showfile).unwrap();
            assert_eq!(showfile, unchanged);
        }

        let mut showfile = v36_showfile("Generic", "Strobe Matrix", Value::Null, [0.0; 3]);
        showfile["fixtures"]["patch"][0]["placement"]["rotation"]["y"] = json!("left");
        assert!(migrate_v36_to_v37(&mut showfile).is_err());
        assert!(migrate_v36_to_v37(&mut json!({ "fixtures": { "types": {} } })).is_err());
    }
}
