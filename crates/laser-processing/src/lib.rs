// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Reference scans for virtual projectors. These examples omit scanner dynamics,
//! calibration, color timing and safety validation. Never send them to a device.

pub mod freshness;
#[cfg(not(target_arch = "wasm32"))]
pub mod lasercube;
pub mod optimizer;
#[cfg(not(target_arch = "wasm32"))]
pub mod transport;
pub mod virtual_dac;
pub mod zoning;

#[cfg(not(target_arch = "wasm32"))]
use nightfall_workspace_hack as _;

/// One virtual sample at time `sample_index / points_per_second` seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// Centered coordinates in [-1, 1], right and up looking along projection.
    pub position: [f32; 2],
    /// Draw a segment only when both of its endpoint samples are unblanked.
    pub blanked: bool,
}

/// Fixed inputs for comparing native and browser processing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferencePattern {
    /// A horizontal sheet, scanned left to right.
    Fan,
    /// A vertical sheet from bottom to top.
    Line,
    /// Two complete sine periods traced from left to right.
    Wave,
    /// A unit circle starting on positive X and traveling counterclockwise.
    Circle,
    /// A square tunnel starting in the bottom-left corner.
    Tunnel,
    /// Two horizontal strokes separated by a gap from -0.25 to +0.25.
    Disconnected,
}

/// The complete scan, including blanked moves, cannot fit the requested budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetExceeded {
    /// Number of samples needed to preserve every move.
    pub required: usize,
}

/// Sample an inclusive horizontal move at intervals of 1/16 of a unit.
fn horizontal(from: i32, to: i32, blanked: bool) -> impl Iterator<Item = Sample> {
    let direction = (to - from).signum();
    (0..=(to - from).abs()).map(move |step| Sample {
        position: [(from + step * direction) as f32 / 16.0, 0.0],
        blanked,
    })
}

impl ReferencePattern {
    /// Generate a complete virtual cycle with blanked boundaries at the starting
    /// position. Reject over-budget cycles as a whole, including the return move.
    pub fn scan(self, point_budget: usize) -> Result<Vec<Sample>, BudgetExceeded> {
        let mut points = Vec::with_capacity(match self {
            Self::Wave => 99,
            Self::Tunnel => 131,
            _ => 69,
        });
        match self {
            Self::Fan | Self::Line | Self::Wave | Self::Disconnected => {
                points.extend(horizontal(-16, -16, true));
                if self == Self::Disconnected {
                    points.extend(horizontal(-16, -4, false));
                    points.extend(horizontal(-4, 4, true));
                    points.extend(horizontal(4, 16, false));
                } else if self == Self::Wave {
                    points.extend((-32..=32).map(|i| {
                        let x = i as f32 / 32.0;
                        // Pin zero crossings exactly, including both blanking boundaries.
                        let y = if i % 16 == 0 {
                            0.0
                        } else {
                            0.5 * (std::f32::consts::TAU * x).sin()
                        };
                        Sample {
                            position: [x, y],
                            blanked: false,
                        }
                    }));
                } else {
                    points.extend(horizontal(-16, 16, false));
                }
                points.extend(horizontal(16, -16, true));
                if self == Self::Line {
                    for sample in &mut points {
                        sample.position.swap(0, 1);
                    }
                }
            }
            Self::Tunnel | Self::Circle => {
                let tunnel = self == Self::Tunnel;
                let boundary = Sample {
                    position: if tunnel { [-1.0, -1.0] } else { [1.0, 0.0] },
                    blanked: true,
                };
                points.push(boundary);
                let count = if tunnel { 128 } else { 64 };
                for i in 0..count {
                    let position = if tunnel {
                        // Each corner belongs only to the next edge to avoid a dwell.
                        let t = (i % 32) as f32 / 16.0 - 1.0;
                        match i / 32 {
                            0 => [t, -1.0],
                            1 => [1.0, t],
                            2 => [-t, 1.0],
                            _ => [-1.0, -t],
                        }
                    } else {
                        let angle = std::f32::consts::TAU * i as f32 / count as f32;
                        let (y, x) = angle.sin_cos();
                        [x, y]
                    };
                    points.push(Sample {
                        position,
                        blanked: false,
                    });
                }
                // Close exactly, avoiding a rounding gap at two pi.
                points.push(Sample {
                    blanked: false,
                    ..boundary
                });
                points.push(boundary);
            }
        }
        if points.len() > point_budget {
            return Err(BudgetExceeded {
                required: points.len(),
            });
        }
        Ok(points)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The return stroke never contributes a second illuminated sweep.
    #[test]
    fn fan_sweeps_once_across_center() {
        let points = ReferencePattern::Fan.scan(67).unwrap();
        for (i, sample) in points[1..34].iter().enumerate() {
            assert_eq!(sample.position, [i as f32 / 16.0 - 1.0, 0.0]);
            assert!(!sample.blanked);
            let back = points[66 - i];
            assert_eq!(back.position, sample.position);
            assert!(back.blanked);
        }
    }

    /// The circle closes at its starting point, with positive angular steps.
    #[test]
    fn circle_has_counterclockwise_winding() {
        let points = ReferencePattern::Circle.scan(67).unwrap();
        assert_eq!(points[1].position, [1.0, 0.0]);
        assert_eq!(points[1], points[65]);
        for pair in points[1..66].windows(2) {
            let [x, y] = pair[0].position;
            let [u, v] = pair[1].position;
            assert!(!pair[0].blanked);
            assert!((x * x + y * y - 1.0).abs() < 1e-6);
            assert!(x * v - y * u > 0.0);
        }
    }

    /// Both ends of the gap have a blanked sample at the visible endpoint.
    #[test]
    fn disconnected_strokes_have_no_lit_bridge() {
        let points = ReferencePattern::Disconnected.scan(69).unwrap();
        let strokes: Vec<_> = points
            .split(|point| point.blanked)
            .filter(|stroke| !stroke.is_empty())
            .collect();
        assert_eq!(strokes.len(), 2);
        assert_eq!(strokes[0].last().unwrap().position, [-0.25, 0.0]);
        assert_eq!(strokes[1][0].position, [0.25, 0.0]);
        assert!(points[14..23].iter().all(|sample| sample.blanked));
        assert_eq!(points[14].position, points[13].position);
        assert_eq!(points[22].position, points[23].position);
    }

    /// Open paths return dark and keep both endpoints at their blanking positions.
    #[test]
    fn line_and_wave_preserve_their_blank_returns() {
        let line = ReferencePattern::Line.scan(67).unwrap();
        assert_eq!(line[1].position, [0.0, -1.0]);
        assert_eq!(line[33].position, [0.0, 1.0]);
        assert!(line[34..].iter().all(|p| p.blanked));
        let wave = ReferencePattern::Wave.scan(99).unwrap();
        assert_eq!(wave[0].position, wave[1].position);
        assert_eq!(wave[65].position, wave[66].position);
        assert!(wave[66..].iter().all(|p| p.blanked));
        for i in [9, 41] {
            assert_eq!(wave[i].position[1], 0.5);
            assert_eq!(wave[i + 16].position[1], -0.5);
        }
    }

    /// Verify the perimeter closes without duplicate samples at the corners.
    #[test]
    fn tunnel_traces_four_straight_sides() {
        let points = ReferencePattern::Tunnel.scan(131).unwrap();
        assert_eq!(points[1], points[129]);
        for pair in points[1..=129].windows(2) {
            let [x, y] = pair[0].position;
            let [u, v] = pair[1].position;
            assert!(!pair[0].blanked && !pair[1].blanked);
            assert_eq!(x.abs().max(y.abs()), 1.0);
            assert_eq!(x * v - y * u, 1.0 / 16.0);
        }
    }

    /// Repeated evaluations are stable and cannot drop a return move to fit.
    #[test]
    fn budget_counts_the_entire_cycle() {
        for (pattern, required) in [
            (ReferencePattern::Fan, 67),
            (ReferencePattern::Line, 67),
            (ReferencePattern::Wave, 99),
            (ReferencePattern::Circle, 67),
            (ReferencePattern::Tunnel, 131),
            (ReferencePattern::Disconnected, 69),
        ] {
            let samples = pattern.scan(required).unwrap();
            assert_eq!(samples.len(), required);
            assert_eq!(samples, pattern.scan(usize::MAX).unwrap());
            assert_eq!(samples[0], samples[required - 1]);
            assert!(samples[0].blanked);
            for budget in [0, required - 1] {
                assert_eq!(pattern.scan(budget), Err(BudgetExceeded { required }));
            }
        }
    }
}
