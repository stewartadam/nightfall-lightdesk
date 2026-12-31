// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use nightfall_laser_processing::optimizer::{optimize_path, TimingProfile};
use nightfall_laser_processing::zoning::{apply_exclusions, ExclusionRect};
use nightfall_laser_processing::Sample;
use wasm_bindgen::prelude::*;

/// A complete virtual cycle and its cost, including blanked return travel.
#[wasm_bindgen]
pub struct LaserInspection {
    /// Samples needed even if the requested refresh cannot be met.
    pub required: usize,
    /// Whole points available per cycle.
    pub budget: usize,
    /// Samples with the beam off.
    pub blanked: usize,
    /// Longest run of consecutive identical lit positions.
    pub max_dwell: usize,
    /// Number of lit runs separated by blanking.
    pub strokes: usize,
    /// Number of uncompensated direction changes of at least 45 degrees.
    pub corners: usize,
    /// Additional dark samples plus any requested corner dwell.
    pub compensation: usize,
    /// Time needed at the requested virtual point rate.
    pub duration_ms: f64,
    /// Maximum theoretical repeats per second.
    pub refresh_hz: f64,
    samples: Vec<f32>,
    colors: Vec<u8>,
}

#[wasm_bindgen]
impl LaserInspection {
    /// Move packed X, Y, blanking triples across the bridge once.
    pub fn take_samples(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.samples)
    }

    /// Move the processed interleaved RGB values once. Monochrome paths
    /// without explicit input colors use the projector color and return no RGB.
    pub fn take_colors(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.colors)
    }
}

/// Evaluate a virtual pattern with the native optimizer. An over-budget
/// cycle retains its cost but has no samples available for playback.
#[wasm_bindgen]
pub fn inspect_laser_scan(
    pattern: &str,
    points_per_second: u32,
    target_hz: u32,
    preview_exclusion: bool,
) -> Result<LaserInspection, JsError> {
    inspect_laser_scan_timed(
        pattern,
        points_per_second,
        target_hz,
        preview_exclusion,
        0,
        0,
        false,
    )
}

/// Inspect a procedural path with simulated settling intervals and corner dwell.
#[wasm_bindgen]
pub fn inspect_laser_scan_timed(
    pattern: &str,
    points_per_second: u32,
    target_hz: u32,
    preview_exclusion: bool,
    blank_before: u32,
    blank_after: u32,
    corner_dwell: bool,
) -> Result<LaserInspection, JsError> {
    let source = super::reference_pattern(pattern)?
        .scan(usize::MAX)
        .map_err(|_| JsError::new("Cannot build reference scan"))?;
    let source = if preview_exclusion {
        let strip = ExclusionRect {
            min: [-0.2, -1.0],
            max: [0.2, 1.0],
        };
        apply_exclusions(&source, &[strip]).map_err(|error| JsError::new(&error.to_string()))?
    } else {
        source
    };
    inspect(
        &source,
        None,
        points_per_second,
        target_hz,
        TimingProfile {
            blank_before,
            blank_after,
            corner_dwell,
        },
    )
}

/// Compile a bounded draft of [x, y, blanking] triples with optional [r, g, b]
/// triples. Consecutive lit points form a stroke and the processor adds the return.
#[wasm_bindgen]
pub fn inspect_laser_path(
    samples: &[f32],
    points_per_second: u32,
    target_hz: u32,
    blank_before: u32,
    blank_after: u32,
    corner_dwell: bool,
    colors: Option<Vec<u8>>,
) -> Result<LaserInspection, JsError> {
    let source = unpack_path(samples).map_err(JsError::new)?;
    let colors = match colors.as_deref() {
        Some(rgb) if rgb.len() == samples.len() => Some(rgb.as_chunks::<3>().0),
        Some(_) => return Err(JsError::new("Supply one RGB triple per vertex")),
        None => None,
    };
    inspect(
        &source,
        colors,
        points_per_second,
        target_hz,
        TimingProfile {
            blank_before,
            blank_after,
            corner_dwell,
        },
    )
}

/// Require complete triples and precise blanking flags before interpreting geometry.
fn unpack_path(samples: &[f32]) -> Result<Vec<Sample>, &'static str> {
    let (triples, remainder) = samples.as_chunks::<3>();
    if !remainder.is_empty() || triples.len() > 8192 {
        return Err("Expected at most 8192 complete [x, y, blanking] triples");
    }
    triples
        .iter()
        .map(|&[x, y, blanking]| {
            let blanked = match blanking {
                0.0 => false,
                1.0 => true,
                _ => return Err("Blanking must be zero or one"),
            };
            Ok(Sample {
                position: [x, y],
                blanked,
            })
        })
        .collect()
}

/// Apply identical color, timing and whole-cycle checks to every path source.
fn inspect(
    source: &[Sample],
    colors: Option<&[[u8; 3]]>,
    points_per_second: u32,
    target_hz: u32,
    timing: TimingProfile,
) -> Result<LaserInspection, JsError> {
    let path = optimize_path(source, colors, points_per_second, target_hz, timing)
        .map_err(|error| JsError::new(&error.to_string()))?;
    let scan = path.scan;
    let cost = scan.diagnostics;
    Ok(LaserInspection {
        required: cost.required,
        budget: cost.budget,
        blanked: cost.blanked,
        max_dwell: cost.max_dwell,
        strokes: path.strokes,
        corners: path.corners,
        compensation: path.compensation,
        colors: path.colors.into_flattened(),
        duration_ms: cost.duration_ms,
        refresh_hz: cost.refresh_hz,
        samples: scan
            .samples
            .into_iter()
            .flat_map(|sample| {
                let [x, y] = sample.position;
                [x, y, f32::from(sample.blanked)]
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A vector with an internal color change must cross the bridge in
    /// sync with geometry, including the final blank return.
    #[test]
    fn vector_rgb_channels_match_processed_motion() {
        let mut path = inspect_laser_path(
            &[-1., 0., 0., 0., 0., 0., 1., 0., 0.],
            30_000,
            30,
            3,
            1,
            true,
            Some(vec![255, 0, 0, 0, 255, 0, 0, 255, 0]),
        )
        .unwrap();
        assert_eq!((path.strokes, path.corners, path.compensation), (1, 0, 4));
        assert_eq!(path.required, 167);
        let samples = path.take_samples();
        let rgb = path.take_colors();
        assert_eq!(samples.len(), path.required * 3);
        assert_eq!(samples.len(), rgb.len());
        for (sample, color) in samples.chunks_exact(3).zip(rgb.chunks_exact(3)) {
            let expected = if sample[2] == 1. {
                [0; 3]
            } else if sample[0] < 0. {
                [255, 0, 0]
            } else {
                [0, 255, 0]
            };
            assert_eq!(color, expected);
        }
        assert!(path.take_colors().is_empty() && path.take_samples().is_empty());
    }

    /// Reject malformed or pathologically large source buffers before tessellation.
    #[test]
    fn packed_input_requires_bounded_complete_vertices() {
        assert!(unpack_path(&[0., 1.]).is_err());
        assert!(unpack_path(&[0., 1., 0.5]).is_err());
        assert!(unpack_path(&vec![0.; 3 * 8193]).is_err());
    }
}
