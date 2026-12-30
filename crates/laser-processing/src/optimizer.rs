// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Single-color virtual scan processing. Step sizes and dwell limits are
//! simulation parameters, with no physical scanner or exposure guarantees.

use std::fmt;

use crate::Sample;

/// Intervals per normalized unit, with faster travel while blanked.
const DRAW_DENSITY: f64 = 64.0;
const TRAVEL_DENSITY: f64 = 16.0;
/// Allow one deliberate duplicate, e.g. compensation at a corner.
const MAX_DWELL: usize = 2;

/// Accounting for a complete candidate cycle, even if it missed the target.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScanDiagnostics {
    /// Total samples including blanking and the return to the start.
    pub required: usize,
    /// Whole samples available at the requested refresh.
    pub budget: usize,
    /// Samples with explicit blanking, included in the total.
    pub blanked: usize,
    /// Longest run of consecutive lit samples at identical coordinates.
    pub max_dwell: usize,
    /// Theoretical cycle time without transport overhead.
    pub duration_ms: f64,
    /// Theoretical repeat rate, or zero for a blank scan.
    pub refresh_hz: f64,
}

/// A complete virtual cycle or a request for blanking.
#[derive(Debug, PartialEq)]
pub struct OptimizedScan {
    /// Empty for empty artwork or when the complete cycle exceeds the budget.
    pub samples: Vec<Sample>,
    /// Costs of the proposed cycle before budget rejection.
    pub diagnostics: ScanDiagnostics,
}

/// Invalid artwork or configuration. Callers must discard earlier scans too.
#[derive(Debug, PartialEq, Eq)]
pub enum ScanError {
    /// A rate of zero cannot describe a cycle.
    InvalidRate,
    /// Index in the source artwork of a non-finite or out-of-range position.
    InvalidPosition(usize),
    /// Source index of the first sample in a stroke with no motion.
    StationaryStroke(usize),
    /// Index in the resampled cycle where the virtual dwell limit was exceeded.
    ExcessiveDwell(usize),
    /// Optimized input lacks a blank boundary or moves too far in one interval.
    InvalidStep(usize),
}

impl fmt::Display for ScanError {
    /// Identify the coordinate space of each index for the inspector.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRate => write!(f, "Point rate and target refresh must be positive"),
            Self::InvalidPosition(i) => write!(f, "Invalid position at source point {i}"),
            Self::StationaryStroke(i) => write!(f, "Stationary stroke at source point {i}"),
            Self::ExcessiveDwell(i) => write!(f, "Excessive dwell at scan sample {i}"),
            Self::InvalidStep(i) => write!(f, "Invalid timing edge at scan sample {i}"),
        }
    }
}

impl std::error::Error for ScanError {}

/// Remove only a redundant point on a straight, forward run. Preserve
/// reversals, intentional dwell, blanking edges and the original draw order.
fn push_anchor(anchors: &mut Vec<Sample>, next: Sample) {
    if let [.., a, b] = anchors.as_slice()
        && a.blanked == b.blanked
        && b.blanked == next.blanked
    {
        let [ax, ay] = a.position.map(f64::from);
        let [bx, by] = b.position.map(f64::from);
        let [cx, cy] = next.position.map(f64::from);
        let (u, v) = (bx - ax, by - ay);
        let (s, t) = (cx - bx, cy - by);
        if u * t == v * s && u * s + v * t > 0.0 {
            anchors.pop();
        }
    }
    anchors.push(next);
}

/// Add coincident blanking edges at stroke boundaries, retaining any
/// explicit travel waypoints. Return to the original start with light off.
fn closed_path(source: &[Sample]) -> Result<Vec<Sample>, ScanError> {
    let mut anchors = Vec::new();
    let mut start = 0;
    for (i, &point) in source.iter().enumerate() {
        if !point.position.iter().all(|v| (-1.0..=1.0).contains(v)) {
            return Err(ScanError::InvalidPosition(i));
        }
        if !point.blanked && (i == 0 || source[i - 1].blanked) {
            start = i;
            let off = Sample {
                blanked: true,
                ..point
            };
            if anchors.last() != Some(&off) {
                push_anchor(&mut anchors, off);
            }
        }
        push_anchor(&mut anchors, point);
        if !point.blanked && source.get(i + 1).is_none_or(|next| next.blanked) {
            if source[start..=i]
                .iter()
                .all(|p| p.position == point.position)
            {
                return Err(ScanError::StationaryStroke(start));
            }
            let off = Sample {
                blanked: true,
                ..point
            };
            if source.get(i + 1) != Some(&off) {
                push_anchor(&mut anchors, off);
            }
        }
    }
    if anchors.iter().all(|p| p.blanked) {
        anchors.clear();
    } else if anchors.first() != anchors.last() {
        let first = anchors[0];
        push_anchor(&mut anchors, first);
    }
    Ok(anchors)
}

/// Emit the destination exactly once, including for a zero-length timing edge.
fn intervals(from: Sample, to: Sample) -> impl Iterator<Item = Sample> {
    let [x, y] = from.position.map(f64::from);
    let [u, v] = to.position.map(f64::from);
    let density = if to.blanked {
        TRAVEL_DENSITY
    } else {
        DRAW_DENSITY
    };
    let count = (((u - x).hypot(v - y) * density).ceil() as usize).max(1);
    (1..=count).map(move |step| {
        if step == count {
            return to;
        }
        let fraction = step as f64 / count as f64;
        Sample {
            position: [
                (x + fraction * (u - x)) as f32,
                (y + fraction * (v - y)) as f32,
            ],
            ..to
        }
    })
}

/// Simplify and resample one ordered monochrome path for a virtual projector.
/// Account for the entire cycle before accepting it. A rejected cycle retains
/// diagnostics but never supplies a partial stroke or an unblanked endpoint.
pub fn optimize(
    samples: &[Sample],
    points_per_second: u32,
    target_hz: u32,
) -> Result<OptimizedScan, ScanError> {
    if points_per_second == 0 || target_hz == 0 {
        return Err(ScanError::InvalidRate);
    }
    let anchors = closed_path(samples)?;
    let cycle = anchors.first().copied().into_iter().chain(
        anchors
            .windows(2)
            .flat_map(|pair| intervals(pair[0], pair[1])),
    );
    account(cycle, points_per_second, target_hz)
}

/// Check a complete, already sampled cycle without changing its ordering or timing.
/// Include the wrap interval, which may be the last blank step between layers.
pub(crate) fn validate_cycle(
    samples: &[Sample],
    rate: u32,
    hz: u32,
) -> Result<OptimizedScan, ScanError> {
    if rate == 0 || hz == 0 {
        return Err(ScanError::InvalidRate);
    }
    if let Some(last) = samples.last() {
        if !samples[0].blanked || !last.blanked {
            return Err(ScanError::InvalidStep(0));
        }
        let mut previous = last;
        let mut start = 0;
        for (index, point) in samples.iter().enumerate() {
            let [x, y] = point.position;
            let [u, v] = previous.position;
            let density = if point.blanked {
                TRAVEL_DENSITY
            } else {
                DRAW_DENSITY
            };
            // A transform can introduce a few units of f32 roundoff on each axis.
            let limit = density.recip() as f32 + 8.0 * f32::EPSILON;
            if (x - u).hypot(y - v) > limit {
                return Err(ScanError::InvalidStep(index));
            }
            if previous.blanked != point.blanked {
                if previous.position != point.position {
                    return Err(ScanError::InvalidStep(index));
                }
                if !point.blanked {
                    start = index;
                } else if samples[start..index]
                    .iter()
                    .all(|p| p.position == point.position)
                {
                    return Err(ScanError::StationaryStroke(start));
                }
            }
            previous = point;
        }
    }
    account(samples.iter().copied(), rate, hz)
}

/// Apply identical dwell, duration and whole-cycle budget checks to both input paths.
fn account(
    cycle: impl Iterator<Item = Sample>,
    points_per_second: u32,
    target_hz: u32,
) -> Result<OptimizedScan, ScanError> {
    let mut diagnostics = ScanDiagnostics {
        budget: (points_per_second / target_hz) as usize,
        ..Default::default()
    };
    let mut output = Vec::new();
    let mut last_lit = None;
    let mut dwell = 0;
    for point in cycle {
        if point.blanked {
            diagnostics.blanked += 1;
            last_lit = None;
        } else {
            dwell = if last_lit == Some(point.position) {
                dwell + 1
            } else {
                1
            };
            if dwell > MAX_DWELL {
                return Err(ScanError::ExcessiveDwell(diagnostics.required));
            }
            diagnostics.max_dwell = diagnostics.max_dwell.max(dwell);
            last_lit = Some(point.position);
        }
        diagnostics.required += 1;
        if diagnostics.required <= diagnostics.budget {
            output.push(point);
        }
    }
    if diagnostics.required > diagnostics.budget {
        output.clear();
    }
    if diagnostics.required > 0 {
        diagnostics.duration_ms =
            diagnostics.required as f64 * 1000.0 / f64::from(points_per_second);
        diagnostics.refresh_hz = f64::from(points_per_second) / diagnostics.required as f64;
    }
    Ok(OptimizedScan {
        samples: output,
        diagnostics,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ReferencePattern;

    /// Create an unblanked vertex for path examples.
    fn lit(x: f32, y: f32) -> Sample {
        Sample {
            position: [x, y],
            blanked: false,
        }
    }

    /// Count the blanked return and reject the whole cycle even one point over.
    #[test]
    fn capacity_is_measured_after_sampling() {
        for (pattern, required, blanked) in [
            (ReferencePattern::Fan, 163, 34),
            (ReferencePattern::Circle, 451, 2),
            (ReferencePattern::Disconnected, 141, 43),
        ] {
            let input = pattern.scan(100).unwrap();
            let rate = required * 30;
            let scan = optimize(&input, rate, 30).unwrap();
            let stats = scan.diagnostics;
            assert_eq!(scan.samples.len(), required as usize);
            assert_eq!(stats.required, stats.budget);
            assert_eq!(stats.blanked, blanked);
            assert_eq!(stats.max_dwell, 1);
            assert_eq!(stats.duration_ms, 1000.0 / 30.0);
            assert_eq!(stats.refresh_hz, 30.0);
            assert_eq!(scan.samples.first(), scan.samples.last());
            assert!(scan.samples[0].blanked);
            let rejected = optimize(&input, rate - 1, 30).unwrap();
            assert!(rejected.samples.is_empty());
            assert_eq!(rejected.diagnostics.required, stats.required);
            assert_eq!(rejected.diagnostics.budget, stats.required - 1);
            assert_eq!(rejected.diagnostics.blanked, blanked);
        }
    }

    /// Blank the entire distance between strokes and the return via the given waypoint.
    #[test]
    fn blanking_transitions_never_cross_a_gap() {
        let waypoint = Sample {
            blanked: true,
            position: [0.0, 1.0],
        };
        let input = [
            lit(-1.0, 0.0),
            lit(-0.5, 0.0),
            waypoint,
            lit(0.5, 0.0),
            lit(1.0, 0.0),
        ];
        let points = optimize(&input, 30_000, 30).unwrap().samples;
        assert!(points.contains(&waypoint));
        for pair in points.windows(2) {
            let [a, b] = [pair[0], pair[1]];
            if a.blanked != b.blanked {
                assert_eq!(a.position, b.position);
            }
            if !a.blanked {
                assert!(a.position[0].abs() >= 0.5);
            }
            let density = if a.blanked {
                TRAVEL_DENSITY
            } else {
                DRAW_DENSITY
            };
            let [x, y] = a.position;
            assert!((x - b.position[0]).hypot(y - b.position[1]) <= 1.0 / density as f32 + 1e-6);
        }
    }

    /// Subdividing a straight line does not add samples. A reversal and a
    /// single repeated corner remain intact.
    #[test]
    fn optimization_keeps_order_and_compensation() {
        let a = lit(0.0, 0.0);
        let b = lit(1.0, 1.0);
        let middle = lit(0.1, 0.1);
        let scan = optimize(&[a, middle, b, b, middle, a], 30_000, 30).unwrap();
        assert_eq!(scan, optimize(&[a, b, b, a], 30_000, 30).unwrap());
        assert_eq!(scan.diagnostics.max_dwell, 2);
        assert_eq!(scan.samples[1], a);
        assert_eq!(scan.samples[scan.samples.len() - 2], a);
        assert!(scan.samples.windows(2).any(|pair| pair == [b, b]));
        let off = Sample { blanked: true, ..b };
        let compensated = optimize(&[a, b, off, off, off], 30_000, 30).unwrap();
        assert!(compensated.samples.windows(3).any(|run| run == [off; 3]));
    }

    /// A missing drawing never emits a lit sample or produces an infinite rate.
    #[test]
    fn empty_and_blank_input_request_blackout() {
        let off = Sample {
            blanked: true,
            position: [0.0, 0.0],
        };
        for input in [&[][..], &[off, off]] {
            let scan = optimize(input, 30_000, 30).unwrap();
            assert!(scan.samples.is_empty());
            assert_eq!(
                scan.diagnostics,
                ScanDiagnostics {
                    budget: 1000,
                    ..Default::default()
                }
            );
        }
    }

    /// Even a zero-point budget must report the cost of all shared travel.
    #[test]
    fn highly_fragmented_paths_still_include_the_last_return() {
        let a = lit(-1.0, 0.0);
        let b = lit(1.0, 0.0);
        let input = [a, b, Sample { blanked: true, ..b }].repeat(1000);
        let scan = optimize(&input, 29, 30).unwrap();
        assert!(scan.samples.is_empty());
        assert_eq!(scan.diagnostics.budget, 0);
        assert_eq!(scan.diagnostics.required, 1 + 162 * 1000);
        assert_eq!(scan.diagnostics.blanked, 1 + 33 * 1000);
    }

    /// Reject bad timing and coordinates, isolated lit points and excessive dwell.
    #[test]
    fn invalid_scans_report_the_first_fault() {
        let a = lit(0.0, 0.0);
        let b = lit(1.0, 1.0);
        assert_eq!(optimize(&[], 0, 30), Err(ScanError::InvalidRate));
        assert_eq!(optimize(&[], 30_000, 0), Err(ScanError::InvalidRate));
        for x in [f32::NAN, f32::INFINITY, -1.01, 1.01] {
            assert_eq!(
                optimize(&[a, lit(x, 0.0)], 30_000, 30),
                Err(ScanError::InvalidPosition(1))
            );
        }
        for input in [&[a][..], &[a, a]] {
            assert_eq!(
                optimize(input, 30_000, 30),
                Err(ScanError::StationaryStroke(0))
            );
        }
        assert_eq!(
            optimize(&[a, a, a, b], 30_000, 30),
            Err(ScanError::ExcessiveDwell(3))
        );
    }
}
