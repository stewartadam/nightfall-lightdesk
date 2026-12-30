// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Isolate virtual scan construction from rendering and transport work.

use std::hint::black_box;
use std::time::Instant;

use nightfall_laser_processing::ReferencePattern;

/// Measure whole batches and report the peak sample payload for the given scene.
fn measure(pattern: ReferencePattern, projectors: usize) {
    const BATCHES: u32 = 10_000;
    let mut frames = Vec::with_capacity(projectors);
    let start = Instant::now();
    for _ in 0..BATCHES {
        frames.clear();
        for _ in 0..projectors {
            frames.push(black_box(pattern).scan(1000).unwrap());
        }
        black_box(&frames);
    }
    let mean = start.elapsed() / BATCHES;
    let bytes: usize = frames
        .iter()
        .map(|scan| std::mem::size_of_val(scan.as_slice()))
        .sum();
    println!("{pattern:?} x {projectors}: {mean:?} per batch, {bytes} sample bytes");
}

/// Compare the cost of one virtual projector with the four-projector reference rig.
fn main() {
    for pattern in [
        ReferencePattern::Fan,
        ReferencePattern::Circle,
        ReferencePattern::Disconnected,
    ] {
        for projectors in [1, 4] {
            measure(pattern, projectors);
        }
    }
}
