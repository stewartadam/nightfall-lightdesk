// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Rectangular masks for normalized virtual artwork, before resampling.
//! This does not model beam width, dynamics, or physical containment.

use std::fmt;

use crate::Sample;

/// Closed region in projector coordinates. Both axes require positive extent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExclusionRect {
    /// Lower left, inclusive.
    pub min: [f32; 2],
    /// Upper right, inclusive.
    pub max: [f32; 2],
}

/// Reject malformed input instead of silently dropping an exclusion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneError {
    /// Mask index of a non-finite, out-of-range, inverted or empty rectangle.
    InvalidMask(usize),
    /// Source sample index with a non-finite or out-of-range coordinate.
    InvalidPosition(usize),
}

impl fmt::Display for ZoneError {
    /// Locate the malformed input in the inspection snapshot.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMask(i) => write!(f, "Invalid exclusion rectangle {i}"),
            Self::InvalidPosition(i) => write!(f, "Invalid position at source point {i}"),
        }
    }
}

impl std::error::Error for ZoneError {}

/// Expand cuts by several normalized f32 rounding units. After conversion
/// back to samples, a lit cut endpoint must still be outside the closed mask.
/// This margin is only for numerical roundoff.
const ROUNDING_GUARD: f64 = 8.0 * f32::EPSILON as f64;

/// Intersection interval on the ordered segment, including exact tangencies.
/// A zero-length segment tests whether a vertex is inside the guarded box.
fn intersect(rect: &ExclusionRect, a: [f32; 2], b: [f32; 2]) -> Option<(f64, f64)> {
    let (mut enter, mut exit) = (0.0_f64, 1.0_f64);
    for axis in 0..2 {
        let min = f64::from(rect.min[axis]) - ROUNDING_GUARD;
        let max = f64::from(rect.max[axis]) + ROUNDING_GUARD;
        let origin = f64::from(a[axis]);
        let delta = f64::from(b[axis]) - origin;
        if delta == 0.0 {
            if origin < min || origin > max {
                return None;
            }
            continue;
        }
        let t1 = (min - origin) / delta;
        let t2 = (max - origin) / delta;
        enter = enter.max(t1.min(t2));
        exit = exit.min(t1.max(t2));
        if enter > exit {
            return None;
        }
    }
    Some((enter, exit))
}

/// Insert a coincident on/off pair at a cut without lighting the crossing.
fn cut(output: &mut Vec<Sample>, a: Sample, b: Sample, t: f64, entering: bool) {
    let position = std::array::from_fn(|i| {
        let origin = f64::from(a.position[i]);
        (origin + (f64::from(b.position[i]) - origin) * t) as f32
    });
    for blanked in [!entering, entering] {
        output.push(Sample { position, blanked });
    }
}

/// Split lit segments at the union of closed exclusions. Retain source
/// waypoints, including masked vertices and all original blanked moves.
/// Apply after geometry transforms and before virtual scan optimization.
pub fn apply_exclusions(
    samples: &[Sample],
    masks: &[ExclusionRect],
) -> Result<Vec<Sample>, ZoneError> {
    for (i, rect) in masks.iter().enumerate() {
        if !(0..2).all(|axis| {
            -1.0 <= rect.min[axis] && rect.min[axis] < rect.max[axis] && rect.max[axis] <= 1.0
        }) {
            return Err(ZoneError::InvalidMask(i));
        }
    }
    let mut output = Vec::with_capacity(samples.len());
    let mut intervals = Vec::with_capacity(masks.len());
    for (i, &point) in samples.iter().enumerate() {
        if !point.position.iter().all(|v| (-1.0..=1.0).contains(v)) {
            return Err(ZoneError::InvalidPosition(i));
        }
        if i > 0 && !point.blanked && !samples[i - 1].blanked {
            let previous = samples[i - 1];
            intervals.clear();
            intervals.extend(
                masks
                    .iter()
                    .filter_map(|rect| intersect(rect, previous.position, point.position)),
            );
            intervals.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            // Merge overlaps before adding cuts, avoiding a lit seam between masks.
            let mut spans = intervals.iter().copied().peekable();
            while let Some((enter, mut exit)) = spans.next() {
                while let Some((_, end)) = spans.next_if(|(start, _)| *start <= exit) {
                    exit = exit.max(end);
                }
                if enter > 0.0 {
                    cut(&mut output, previous, point, enter, true);
                }
                if exit < 1.0 {
                    cut(&mut output, previous, point, exit, false);
                }
            }
        }
        let blanked = point.blanked
            || masks
                .iter()
                .any(|rect| intersect(rect, point.position, point.position).is_some());
        output.push(Sample { blanked, ..point });
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optimizer::optimize;

    const CENTER: ExclusionRect = ExclusionRect {
        min: [-0.25, -0.25],
        max: [0.25, 0.25],
    };

    /// Build a visible path vertex.
    fn lit(x: f32, y: f32) -> Sample {
        Sample {
            position: [x, y],
            blanked: false,
        }
    }

    /// Check both vertices and continuous segments against the closed center box.
    /// Every lit edge in these axis-aligned cases must stay on one exterior side.
    fn check_outside(points: &[Sample]) {
        for sample in points.iter().filter(|point| !point.blanked) {
            assert!(sample.position.iter().any(|v| v.abs() > 0.25));
        }
        for pair in points
            .windows(2)
            .filter(|pair| !pair[0].blanked && !pair[1].blanked)
        {
            assert!((0..2).any(|i| {
                pair.iter().all(|p| p.position[i] < -0.25)
                    || pair.iter().all(|p| p.position[i] > 0.25)
            }));
        }
    }

    /// Both endpoints survive while the scanner crosses the middle in darkness.
    #[test]
    fn resampling_preserves_cuts_in_both_directions() {
        for (a, b) in [
            (lit(-1.0, 0.0), lit(1.0, 0.0)),
            (lit(0.0, 1.0), lit(0.0, -1.0)),
            (lit(1.0, 1.0), lit(-1.0, -1.0)),
        ] {
            let path = apply_exclusions(&[a, b], &[CENTER]).unwrap();
            assert_eq!(path.len(), 6);
            assert_eq!((path[0], path[5]), (a, b));
            assert_eq!(path[1].position, path[2].position);
            assert_eq!(path[3].position, path[4].position);
            assert!(path[2].blanked && path[3].blanked);
            check_outside(&path);
            let scan = optimize(&path, 30_000, 30).unwrap();
            assert!(!scan.samples.is_empty());
            check_outside(&scan.samples);
            assert!(
                scan.samples
                    .iter()
                    .any(|p| p.blanked && p.position[0].abs() < 0.1 && p.position[1].abs() < 0.1)
            );
        }
    }

    /// Parallel edges and exact corner tangencies require blanking too.
    #[test]
    fn grazing_the_boundary_cuts_the_stroke() {
        for source in [
            [lit(-1.0, 0.25), lit(1.0, 0.25)],
            [lit(-1.0, -0.5), lit(0.5, 1.0)],
        ] {
            let path = apply_exclusions(&source, &[CENTER]).unwrap();
            assert_eq!(path.len(), 6);
            check_outside(&path);
            check_outside(&optimize(&path, 30_000, 30).unwrap().samples);
        }
    }

    /// A path entering and leaving via a masked kink must keep that waypoint.
    #[test]
    fn interior_waypoints_and_existing_blanks_stay_dark() {
        let a = lit(-1.0, 0.0);
        let b = lit(0.0, 1.0);
        let kink = lit(0.0, 0.0);
        let off = Sample {
            blanked: true,
            ..kink
        };
        let path = apply_exclusions(&[a, kink, b], &[CENTER]).unwrap();
        assert_eq!(path[3], off);
        check_outside(&path);
        assert_eq!(
            apply_exclusions(&[a, off, b], &[CENTER]).unwrap(),
            [a, off, b]
        );
        let masked = apply_exclusions(&[kink, lit(0.25, 0.25)], &[CENTER]).unwrap();
        assert!(masked.iter().all(|p| p.blanked));
        assert!(optimize(&masked, 30_000, 30).unwrap().samples.is_empty());
    }

    /// Nested and overlapping masks produce only two cuts per contiguous span.
    #[test]
    fn mask_order_does_not_create_lit_seams() {
        let source = [lit(-1.0, 0.0), lit(1.0, 0.0)];
        let left = ExclusionRect {
            min: [-0.5, -0.2],
            max: [0.0, 0.2],
        };
        let right = ExclusionRect {
            min: [0.5, -0.2],
            max: [0.75, 0.2],
        };
        let path = apply_exclusions(&source, &[CENTER, left, right, CENTER]).unwrap();
        assert_eq!(path.len(), 10);
        assert_eq!(
            path,
            apply_exclusions(&source, &[right, left, CENTER]).unwrap()
        );
        assert!(path[1].position[0] < -0.5 && path[4].position[0] > 0.25);
        assert!(path[5].position[0] < 0.5 && path[8].position[0] > 0.75);
        assert_eq!(source.as_slice(), apply_exclusions(&source, &[]).unwrap());
    }

    /// Malformed masks must fail even with an empty drawing and vice versa.
    #[test]
    fn invalid_geometry_is_rejected() {
        for x in [f32::NAN, 0.25, 0.5, -1.1, f32::NEG_INFINITY] {
            let rect = ExclusionRect {
                min: [x, -0.25],
                ..CENTER
            };
            assert_eq!(
                apply_exclusions(&[], &[CENTER, rect]),
                Err(ZoneError::InvalidMask(1))
            );
        }
        for y in [f32::NAN, f32::INFINITY, 1.1] {
            assert_eq!(
                apply_exclusions(&[lit(0.0, y)], &[]),
                Err(ZoneError::InvalidPosition(0))
            );
        }
    }
}
