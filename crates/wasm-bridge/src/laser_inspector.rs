// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use nightfall_laser_processing::optimizer::optimize;
use nightfall_laser_processing::zoning::{apply_exclusions, ExclusionRect};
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
    /// Time needed at the requested virtual point rate.
    pub duration_ms: f64,
    /// Maximum theoretical repeats per second.
    pub refresh_hz: f64,
    samples: Vec<f32>,
}

#[wasm_bindgen]
impl LaserInspection {
    /// Move packed X, Y, blanking triples across the bridge once.
    pub fn take_samples(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.samples)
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
    let scan = optimize(&source, points_per_second, target_hz)
        .map_err(|error| JsError::new(&error.to_string()))?;
    let cost = scan.diagnostics;
    Ok(LaserInspection {
        required: cost.required,
        budget: cost.budget,
        blanked: cost.blanked,
        max_dwell: cost.max_dwell,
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
