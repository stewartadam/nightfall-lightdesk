// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Ordered RGB virtual scan processing. Step sizes and dwell limits are
//! simulation parameters, with no physical scanner or exposure guarantees.

use std::fmt;

use crate::Sample;

/// Intervals per normalized unit, with faster travel while blanked.
const DRAW_DENSITY: f64 = 64.0;
const TRAVEL_DENSITY: f64 = 16.0;
/// Allow one deliberate duplicate, e.g. compensation at a corner.
const MAX_DWELL: usize = 2;

/// Extra intervals for a simulated scanner profile. At 30 kpps an interval lasts
/// 33.3 µs. These delays add blank settling time, never shifted light in a gap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimingProfile {
    /// Extra dark samples at a stroke's first coordinate, before lighting.
    pub blank_before: u32,
    /// Extra dark samples at a stroke's final coordinate, after blanking.
    pub blank_after: u32,
    /// Hold an uncompensated bend of at least 45 degrees for one extra interval.
    pub corner_dwell: bool,
}

/// The optimizer keeps RGB attached to geometry until the final budget check.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Vertex {
    sample: Sample,
    rgb: [u8; 3],
}

impl Vertex {
    /// Blank at the same position and ensure no channel remains energized.
    fn off(self) -> Self {
        Self {
            sample: Sample {
                blanked: true,
                ..self.sample
            },
            rgb: [0; 3],
        }
    }
}

/// Source-aware diagnostics and optional RGB for the timed path. A virtual DAC
/// consumes the geometry directly and cannot infer these costs after sampling.
#[derive(Debug, PartialEq)]
pub struct PathScan {
    /// Geometry and full budget accounting, including settling time.
    pub scan: OptimizedScan,
    /// RGB per output point if input colors were supplied. Blank samples are black.
    pub colors: Vec<[u8; 3]>,
    /// Number of distinct lit runs.
    pub strokes: usize,
    /// Bends eligible for an extra sample, excluding existing repeated vertices.
    pub corners: usize,
    /// Additional samples actually requested by the timing profile.
    pub compensation: usize,
}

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
    /// Settling time exceeds the virtual scanner's supported range.
    InvalidTiming,
    /// Geometry and colors must describe the same set of source vertices.
    InvalidColors,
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
            Self::InvalidTiming => write!(f, "Blank settling must be between 0 and 32 samples"),
            Self::InvalidColors => write!(f, "Supply one RGB color per source point"),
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
fn push_anchor(anchors: &mut Vec<Vertex>, next: Vertex) {
    if let [.., a, b] = anchors.as_slice()
        && a.sample.blanked == b.sample.blanked
        && b.sample.blanked == next.sample.blanked
        && a.rgb == b.rgb
        && b.rgb == next.rgb
    {
        let [ax, ay] = a.sample.position.map(f64::from);
        let [bx, by] = b.sample.position.map(f64::from);
        let [cx, cy] = next.sample.position.map(f64::from);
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
fn closed_path(source: &[Sample], colors: Option<&[[u8; 3]]>) -> Result<Vec<Vertex>, ScanError> {
    if colors.is_some_and(|rgb| rgb.len() != source.len()) {
        return Err(ScanError::InvalidColors);
    }
    let mut anchors = Vec::new();
    let mut start = 0;
    for (i, &point) in source.iter().enumerate() {
        if !point.position.iter().all(|v| (-1.0..=1.0).contains(v)) {
            return Err(ScanError::InvalidPosition(i));
        }
        let vertex = Vertex {
            sample: point,
            rgb: if point.blanked {
                [0; 3]
            } else {
                colors.map_or([255; 3], |rgb| rgb[i])
            },
        };
        if !point.blanked && (i == 0 || source[i - 1].blanked) {
            start = i;
            let off = vertex.off();
            if anchors.last() != Some(&off) {
                push_anchor(&mut anchors, off);
            }
        }
        push_anchor(&mut anchors, vertex);
        if !point.blanked && source.get(i + 1).is_none_or(|next| next.blanked) {
            if source[start..=i]
                .iter()
                .all(|p| p.position == point.position)
            {
                return Err(ScanError::StationaryStroke(start));
            }
            let off = vertex.off();
            if source.get(i + 1) != Some(&off.sample) {
                push_anchor(&mut anchors, off);
            }
        }
    }
    if anchors.iter().all(|p| p.sample.blanked) {
        anchors.clear();
    } else if anchors.first() != anchors.last() {
        let first = anchors[0];
        push_anchor(&mut anchors, first);
    }
    Ok(anchors)
}

/// Emit the destination exactly once, including for a zero-length timing edge.
/// The preceding vertex owns the interval up to the exact next color boundary.
fn intervals(from: Vertex, to: Vertex) -> impl Iterator<Item = Vertex> {
    let [x, y] = from.sample.position.map(f64::from);
    let [u, v] = to.sample.position.map(f64::from);
    let density = if to.sample.blanked {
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
        Vertex {
            sample: Sample {
                position: [
                    (x + fraction * (u - x)) as f32,
                    (y + fraction * (v - y)) as f32,
                ],
                ..from.sample
            },
            ..from
        }
    })
}

/// Use a squared cosine test to distinguish bends from the short, smooth
/// segments on a curve. A repeated point already specifies its own dwell.
fn is_corner(a: Sample, b: Sample, c: Sample) -> bool {
    if a.blanked || b.blanked || c.blanked {
        return false;
    }
    let [ax, ay] = a.position.map(f64::from);
    let [bx, by] = b.position.map(f64::from);
    let [cx, cy] = c.position.map(f64::from);
    let (u, v) = (bx - ax, by - ay);
    let (s, t) = (cx - bx, cy - by);
    let dot = u * s + v * t;
    let product = (u * u + v * v) * (s * s + t * t);
    product > 0.0 && (dot <= 0.0 || 2.0 * dot * dot <= product)
}

/// Compile an ordered path with optional RGB per vertex. A vertex owns the
/// color of its outgoing segment. Blank vertices override all RGB channels.
/// Count compensation and return travel before releasing any samples.
pub fn optimize_path(
    samples: &[Sample],
    colors: Option<&[[u8; 3]]>,
    points_per_second: u32,
    target_hz: u32,
    timing: TimingProfile,
) -> Result<PathScan, ScanError> {
    if points_per_second == 0 || target_hz == 0 {
        return Err(ScanError::InvalidRate);
    }
    if timing.blank_before > 32 || timing.blank_after > 32 {
        return Err(ScanError::InvalidTiming);
    }
    let anchors = closed_path(samples, colors)?;
    let mut strokes = 0;
    let mut corners = 0;
    let mut compensation = 0;
    let cycle =
        anchors
            .first()
            .copied()
            .into_iter()
            .chain(anchors.windows(2).enumerate().flat_map(|(i, pair)| {
                let (a, b) = (pair[0], pair[1]);
                let before = a.sample.blanked && !b.sample.blanked;
                let after = !a.sample.blanked && b.sample.blanked;
                let turn = anchors
                    .get(i + 2)
                    .is_some_and(|c| is_corner(a.sample, b.sample, c.sample));
                strokes += usize::from(before);
                corners += usize::from(turn);
                let lead = if before {
                    timing.blank_before as usize
                } else {
                    0
                };
                let tail = if after {
                    timing.blank_after as usize
                } else {
                    usize::from(turn && timing.corner_dwell)
                };
                compensation += lead + tail;
                std::iter::repeat_n(a, lead)
                    .chain(intervals(a, b))
                    .chain(std::iter::repeat_n(b, tail))
            }));
    let mut rgb = Vec::new();
    let budget = (points_per_second / target_hz) as usize;
    let geometry = cycle.map(|vertex| {
        if colors.is_some() && rgb.len() < budget {
            rgb.push(vertex.rgb);
        }
        vertex.sample
    });
    let scan = account(geometry, points_per_second, target_hz)?;
    rgb.truncate(scan.samples.len());
    Ok(PathScan {
        scan,
        colors: rgb,
        strokes,
        corners,
        compensation,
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
    Ok(optimize_path(
        samples,
        None,
        points_per_second,
        target_hz,
        TimingProfile::default(),
    )?
    .scan)
}

/// Check a complete, already sampled cycle without changing its ordering or timing.
/// Include the wrap interval, which may be the last blank step between layers.
pub fn validate_cycle(samples: &[Sample], rate: u32, hz: u32) -> Result<OptimizedScan, ScanError> {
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
            if !point.position.iter().all(|v| (-1.0..=1.0).contains(v)) {
                return Err(ScanError::InvalidPosition(index));
            }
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

    /// The public cycle check also covers blank travel supplied outside the optimizer.
    #[test]
    fn sampled_cycle_rejects_invalid_dark_coordinates() {
        for x in [f32::NAN, f32::INFINITY, 1.1, -1.1] {
            let point = Sample {
                position: [x, 0.],
                blanked: true,
            };
            assert_eq!(
                validate_cycle(&[point], 30_000, 30),
                Err(ScanError::InvalidPosition(0))
            );
        }
    }

    /// A collinear hue change, reversal and second stroke must survive in
    /// source order. No RGB value may spill into a gap or the return sweep.
    #[test]
    fn color_and_order_survive_simplification_and_settling() {
        let left = lit(-1., 0.);
        let switch = lit(-0.45, 0.);
        let right = lit(0.5, 0.);
        let off = Sample {
            blanked: true,
            ..left
        };
        let source = [left, switch, right, left, off, lit(1., 1.), lit(-1., 1.)];
        let red = [255, 0, 0];
        let green = [0, 255, 0];
        let blue = [0, 0, 255];
        let colors = [red, green, blue, blue, red, green, green];
        let timing = TimingProfile {
            blank_before: 3,
            blank_after: 2,
            corner_dwell: true,
        };
        let path = optimize_path(&source, Some(&colors), 30_000, 30, timing).unwrap();
        assert_eq!((path.strokes, path.corners, path.compensation), (2, 1, 11));
        let points = &path.scan.samples;
        assert_eq!(points.len(), path.colors.len());
        assert_eq!(path.scan.diagnostics.max_dwell, 2);
        assert_eq!(validate_cycle(points, 30_000, 30).unwrap(), path.scan);
        let mut changes = Vec::new();
        for (i, (&point, &color)) in points.iter().zip(&path.colors).enumerate() {
            if point.blanked {
                assert_eq!(color, [0; 3]);
                continue;
            }
            if color != path.colors[i - 1] {
                changes.push((point, color));
            }
            if points[i - 1].blanked {
                assert!(
                    points[i - 4..i]
                        .iter()
                        .all(|p| p.blanked && p.position == point.position)
                );
            }
            if points[i + 1].blanked {
                assert!(
                    points[i + 1..i + 4]
                        .iter()
                        .all(|p| p.blanked && p.position == point.position)
                );
            }
        }
        assert_eq!(
            changes,
            [
                (left, red),
                (switch, green),
                (right, blue),
                (lit(1., 1.), green)
            ]
        );
    }

    /// The profile affects the accepted rate. Neither motion nor color may
    /// escape if only the uncompensated samples fit.
    #[test]
    fn settling_and_corner_samples_share_the_budget() {
        let source = ReferencePattern::Tunnel.scan(200).unwrap();
        let colors = vec![[30, 60, 90]; source.len()];
        let base = optimize(&source, 30_000, 30).unwrap();
        let timing = TimingProfile {
            blank_before: 4,
            blank_after: 1,
            corner_dwell: true,
        };
        let total = base.diagnostics.required + 8;
        let rate = total as u32 * 30;
        let exact = optimize_path(&source, Some(&colors), rate, 30, timing).unwrap();
        assert_eq!((exact.corners, exact.compensation), (3, 8));
        assert_eq!(exact.scan.samples.len(), total);
        assert_eq!(exact.colors.len(), total);
        assert_eq!(exact.scan.diagnostics.blanked, base.diagnostics.blanked + 5);
        assert_eq!(exact.scan.diagnostics.refresh_hz, 30.);
        let rejected = optimize_path(&source, Some(&colors), rate - 1, 30, timing).unwrap();
        assert_eq!(rejected.scan.diagnostics.required, total);
        assert!(rejected.scan.samples.is_empty() && rejected.colors.is_empty());
    }

    /// Coincident colors cannot bypass the dwell limit, and a source-specified
    /// corner hold must not acquire another duplicate during compensation.
    #[test]
    fn explicit_dwell_and_invalid_profiles_are_checked() {
        let a = lit(-0.5, 0.);
        let b = lit(0., 0.);
        let c = lit(0., 0.5);
        let timing = TimingProfile {
            corner_dwell: true,
            ..Default::default()
        };
        let scan = optimize_path(&[a, b, b, c], None, 30_000, 30, timing).unwrap();
        assert_eq!(scan.compensation, 0);
        assert_eq!(scan.scan.diagnostics.max_dwell, 2);
        let rgb = [[1; 3], [2; 3], [3; 3], [4; 3]];
        assert!(matches!(
            optimize_path(&[a, b, b, b], Some(&rgb), 30_000, 30, timing),
            Err(ScanError::ExcessiveDwell(_))
        ));
        assert_eq!(
            optimize_path(&[a, b], Some(&rgb), 30_000, 30, timing),
            Err(ScanError::InvalidColors)
        );
        assert_eq!(
            optimize_path(
                &[a, b],
                None,
                30_000,
                30,
                TimingProfile {
                    blank_before: 33,
                    ..timing
                }
            ),
            Err(ScanError::InvalidTiming)
        );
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
