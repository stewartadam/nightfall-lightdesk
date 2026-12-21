// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Converting MVR world transforms into Nightfall fixture placements.
//!
//! MVR is right-handed with Z up, in millimetres. Nightfall places fixtures in the
//! visualizer's space: right-handed with Y up, in metres, with +X to the audience's right
//! and +Z towards the audience. The axes map as `x = X`, `y = Z`, `z = -Y`.
//!
//! The visualizer builds a GDTF fixture in its own Z-up space and turns it upright with a
//! fixed -90 degree rotation about X, which is the same axis change. So a fixture whose
//! MVR rotation is `R` gets the placement rotation `C R Cᵀ`, where `C` is the axis change,
//! written as XYZ Euler angles in degrees.

use nightfall_fixtures::placement::{FixturePlacement, PlacementPosition, PlacementRotation};
use nightfall_mvr::prelude::Transform;

/// Matrix taking an MVR vector to Nightfall axes, row by row.
const AXIS_CHANGE: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]];

/// How far an axis length may stray from 1 before the transform counts as scaled.
const SCALE_TOLERANCE: f64 = 1e-3;

/// Maps Nightfall XYZ Euler degrees and metres to MVR's column axes and millimetres.
pub fn export_transform(position: [f32; 3], rotation: [f32; 3]) -> Transform {
    let [x, y, z] = rotation.map(|angle| f64::from(angle).to_radians());
    let (sx, cx) = x.sin_cos();
    let (sy, cy) = y.sin_cos();
    let (sz, cz) = z.sin_cos();
    let rx = [[1., 0., 0.], [0., cx, -sx], [0., sx, cx]];
    let ry = [[cy, 0., sy], [0., 1., 0.], [-sy, 0., cy]];
    let rz = [[cz, -sz, 0.], [sz, cz, 0.], [0., 0., 1.]];
    let local = multiply(&multiply(&rx, &ry), &rz);
    let world = multiply(&multiply(&transpose(&AXIS_CHANGE), &local), &AXIS_CHANGE);
    let [x, y, z] = position.map(|n| f64::from(n) * 1000.);
    Transform {
        axes: transpose(&world),
        origin: [x, -z, y],
    }
}

/// A converted placement and whether the source transform had to be adjusted.
#[derive(Debug, Clone, PartialEq)]
pub struct ConvertedPlacement {
    /// Position and rotation in Nightfall space.
    pub placement: FixturePlacement,
    /// Why the rotation is only an approximation of the source transform, if it is.
    pub warning: Option<String>,
}

/// Converts an object's MVR world transform into a Nightfall placement.
///
/// Scale is removed from the rotation because fixtures are drawn at their real size. A
/// scaled or mirrored transform still yields the nearest rotation, with a warning.
pub fn convert_transform(world: &Transform) -> ConvertedPlacement {
    let (rotation, problems) = rigid_rotation(world);
    ConvertedPlacement {
        placement: nightfall_placement(world.origin, &rotation),
        warning: (!problems.is_empty()).then(|| problems.join(", and ")),
    }
}

/// Splits an object's MVR world transform into the rigid placement Nightfall stores and
/// the rest, expressed in the object's own space.
///
/// The rest holds whatever the placement cannot: scale, and mirroring. Geometry mapped by
/// it and then placed by the placement lands exactly where `world` puts it, so a scaled
/// truss keeps its size when its model is baked with the rest.
pub fn split_transform(world: &Transform) -> (FixturePlacement, Transform) {
    let (rotation, _) = rigid_rotation(world);
    // The rotation's rows are the columns of its inverse (its transpose), which is how a
    // `Transform` lists its axes.
    let unrotate = Transform {
        axes: rotation,
        origin: [0.0; 3],
    };
    let inverse = Transform {
        axes: rotation,
        origin: unrotate.apply_vector(world.origin).map(|value| -value),
    };
    (
        nightfall_placement(world.origin, &rotation),
        inverse.then(world),
    )
}

/// Returns the nearest rotation to a world transform, as a matrix whose columns are the
/// object's unit axes, with why it differs from the transform: scale is taken out, and a
/// mirrored transform has its local X axis flipped back.
fn rigid_rotation(world: &Transform) -> ([[f64; 3]; 3], Vec<String>) {
    let scale = world.scale();
    let mut problems = Vec::new();
    if scale
        .iter()
        .any(|length| (length - 1.0).abs() > SCALE_TOLERANCE)
    {
        problems.push(format!(
            "scaled by {:.3} x {:.3} x {:.3}; the scale was ignored",
            scale[0], scale[1], scale[2]
        ));
    }
    let mut rotation = column_matrix(world, scale);
    if determinant(&rotation) < 0.0 {
        problems.push("mirrored; placed without the mirroring".to_string());
        for row in &mut rotation {
            row[0] = -row[0];
        }
    }
    (rotation, problems)
}

/// Builds a Nightfall placement from an MVR origin in millimetres and an MVR rotation.
fn nightfall_placement(origin: [f64; 3], rotation: &[[f64; 3]; 3]) -> FixturePlacement {
    let nightfall = multiply(&multiply(&AXIS_CHANGE, rotation), &transpose(&AXIS_CHANGE));
    let [x, y, z] = euler_xyz_degrees(&nightfall);
    FixturePlacement {
        position: PlacementPosition {
            x: (origin[0] / 1000.0) as f32,
            y: (origin[2] / 1000.0) as f32,
            z: (-origin[1] / 1000.0) as f32,
        },
        rotation: PlacementRotation {
            x: x as f32,
            y: y as f32,
            z: z as f32,
        },
    }
}

/// Returns the rotation part of a transform as a matrix whose columns are the unit-length
/// local axes. A zero-length axis keeps the identity column.
fn column_matrix(world: &Transform, scale: [f64; 3]) -> [[f64; 3]; 3] {
    let mut matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for (column, axis) in world.axes.iter().enumerate() {
        if scale[column] <= f64::EPSILON {
            continue;
        }
        for (row, value) in axis.iter().enumerate() {
            matrix[row][column] = value / scale[column];
        }
    }
    matrix
}

/// Multiplies two 3x3 matrices.
fn multiply(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| (0..3).map(|k| a[row][k] * b[k][column]).sum())
    })
}

/// Transposes a 3x3 matrix.
fn transpose(matrix: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    std::array::from_fn(|row| std::array::from_fn(|column| matrix[column][row]))
}

/// Returns the determinant of a 3x3 matrix.
fn determinant(m: &[[f64; 3]; 3]) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

/// Decomposes a rotation matrix into XYZ Euler angles in degrees, the order three.js uses
/// for `Euler(x, y, z, "XYZ")` (the matrix is `Rx · Ry · Rz`).
///
/// At gimbal lock (Y at ±90 degrees) the Z angle is set to 0 and X takes the whole
/// remaining rotation, as three.js does.
fn euler_xyz_degrees(m: &[[f64; 3]; 3]) -> [f64; 3] {
    let y = m[0][2].clamp(-1.0, 1.0).asin();
    let (x, z) = if m[0][2].abs() < 0.999_999_9 {
        ((-m[1][2]).atan2(m[2][2]), (-m[0][1]).atan2(m[0][0]))
    } else {
        (m[2][1].atan2(m[1][1]), 0.0)
    };
    [x, y, z].map(|angle| clean_degrees(angle.to_degrees()))
}

/// Rounds away floating-point noise so axis-aligned rigs read as whole degrees, and folds
/// -180 to 180.
fn clean_degrees(degrees: f64) -> f64 {
    let rounded = (degrees * 1e6).round() / 1e6;
    if rounded == -180.0 {
        180.0
    } else if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Re-import gives the same pose even when gimbal lock changes the reported Euler angles.
    #[test]
    fn export_round_trip() {
        for angles in [[12., -35., 89.], [180., 90., -22.], [0., 0., 0.]] {
            let matrix = export_transform([1., 2., 3.], angles);
            assert_eq!(matrix.origin, [1000., -3000., 2000.]);
            let p = convert_transform(&matrix).placement;
            let rebuilt = export_transform(
                [p.position.x, p.position.y, p.position.z],
                [p.rotation.x, p.rotation.y, p.rotation.z],
            );
            assert_eq!(matrix.origin, rebuilt.origin);
            for (a, b) in matrix
                .axes
                .iter()
                .flatten()
                .zip(rebuilt.axes.iter().flatten())
            {
                assert!((a - b).abs() < 1e-6);
            }
        }
    }

    /// Builds a transform from its local axes and origin in MVR notation.
    fn transform(axes: [[f64; 3]; 3], origin: [f64; 3]) -> Transform {
        Transform { axes, origin }
    }

    /// Rotates an MVR rotation matrix given as columns into Nightfall space and back into
    /// a three.js `Rx · Ry · Rz` matrix, checking the Euler angles reproduce it.
    fn assert_round_trip(axes: [[f64; 3]; 3]) {
        let converted = convert_transform(&transform(axes, [0.0; 3]));
        let rotation = converted.placement.rotation;
        let [x, y, z] = [rotation.x, rotation.y, rotation.z].map(|d| f64::from(d).to_radians());
        let rx = [
            [1.0, 0.0, 0.0],
            [0.0, x.cos(), -x.sin()],
            [0.0, x.sin(), x.cos()],
        ];
        let ry = [
            [y.cos(), 0.0, y.sin()],
            [0.0, 1.0, 0.0],
            [-y.sin(), 0.0, y.cos()],
        ];
        let rz = [
            [z.cos(), -z.sin(), 0.0],
            [z.sin(), z.cos(), 0.0],
            [0.0, 0.0, 1.0],
        ];
        let rebuilt = multiply(&multiply(&rx, &ry), &rz);
        let source = transpose(&axes);
        let expected = multiply(&multiply(&AXIS_CHANGE, &source), &transpose(&AXIS_CHANGE));
        for row in 0..3 {
            for column in 0..3 {
                assert!(
                    (rebuilt[row][column] - expected[row][column]).abs() < 1e-5,
                    "{rebuilt:?} != {expected:?}"
                );
            }
        }
    }

    /// Millimetres become metres with MVR's Z up as Nightfall's Y and MVR's +Y (away from
    /// the audience) as Nightfall's -Z.
    #[test]
    fn converts_position_axes_and_units() {
        let converted = convert_transform(&transform(
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [2000.0, 3000.0, 6500.0],
        ));
        assert_eq!(
            converted.placement.position,
            PlacementPosition {
                x: 2.0,
                y: 6.5,
                z: -3.0
            }
        );
        assert_eq!(converted.placement.rotation, PlacementRotation::default());
        assert_eq!(converted.warning, None);
    }

    /// A moving head hung upside down from a truss (turned 180 degrees about X in
    /// Vectorworks) is turned 180 degrees about X in Nightfall too, so its base points up.
    #[test]
    fn hung_fixture_is_upside_down() {
        let converted = convert_transform(&transform(
            [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]],
            [0.0, 0.0, 6000.0],
        ));
        assert_eq!(
            converted.placement.rotation,
            PlacementRotation {
                x: 180.0,
                y: 0.0,
                z: 0.0
            }
        );
    }

    /// A fixture turned 90 degrees in plan (about MVR's vertical Z axis) turns about
    /// Nightfall's vertical Y axis.
    #[test]
    fn plan_rotation_turns_about_vertical() {
        let converted = convert_transform(&transform(
            [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            [0.0; 3],
        ));
        assert_eq!(
            converted.placement.rotation,
            PlacementRotation {
                x: 0.0,
                y: 90.0,
                z: 0.0
            }
        );
    }

    /// Arbitrary and gimbal-locked rotations decompose into angles that rebuild the same
    /// orientation.
    #[test]
    fn euler_angles_rebuild_the_rotation() {
        let (s, c) = (0.5_f64, 0.75_f64.sqrt());
        assert_round_trip([[c, s, 0.0], [-s * c, c * c, s], [s * s, -s * c, c]]);
        assert_round_trip([[0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]]);
        assert_round_trip([[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]]);
    }

    /// Splitting a scaled, mirrored and turned transform leaves only the scale and the
    /// mirroring in the local part, and the two parts compose back into the original.
    #[test]
    fn split_keeps_scale_in_the_local_part() {
        let world = transform(
            [[0.0, -2.0, 0.0], [-3.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            [1000.0, 2000.0, 3000.0],
        );
        let (placement, local) = split_transform(&world);
        assert_eq!(placement.position.x, 1.0);
        assert_eq!(placement.position.z, -2.0);
        let (rotation, _) = rigid_rotation(&world);
        let rigid = Transform {
            axes: std::array::from_fn(|column| std::array::from_fn(|row| rotation[row][column])),
            origin: world.origin,
        };
        let rebuilt = rigid.then(&local);
        for point in [[0.0, 0.0, 0.0], [1.0, 2.0, 3.0], [-5.0, 0.5, 2.0]] {
            let expected = world.apply_point(point);
            let actual = rebuilt.apply_point(point);
            for axis in 0..3 {
                assert!(
                    (expected[axis] - actual[axis]).abs() < 1e-9,
                    "{actual:?} != {expected:?}"
                );
            }
        }
        let scale = local.scale();
        assert!((scale[0] - 2.0).abs() < 1e-9 && (scale[1] - 3.0).abs() < 1e-9);
        assert!(local.origin.iter().all(|value| value.abs() < 1e-9));
    }

    /// Scale is dropped from the rotation and reported.
    #[test]
    fn scaled_transform_warns() {
        let converted = convert_transform(&transform(
            [[2.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 2.0]],
            [0.0; 3],
        ));
        assert_eq!(converted.placement.rotation, PlacementRotation::default());
        assert!(converted.warning.is_some());
    }
}
