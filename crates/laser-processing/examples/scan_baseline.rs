// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Isolate virtual scan construction from rendering and transport work.

use std::hint::black_box;
use std::time::{Duration, Instant};

use nightfall_laser_processing::ReferencePattern;
use nightfall_laser_processing::virtual_dac::{Publication, VirtualDac};
use nightfall_laser_processing::zoning::ExclusionRect;

const BATCHES: u32 = 10_000;

/// Measure whole batches and report the peak sample payload for the given scene.
fn measure(pattern: ReferencePattern, projectors: usize) {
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

/// Exercise two layers, an exclusion, resampling, deadline checks and consumption
/// on a synthetic clock. No sleeping, rendering or device I/O enters the timings.
fn measure_playback(projectors: usize) {
    let mut sinks: Vec<_> = (0..projectors)
        .map(|_| {
            VirtualDac::new(
                Duration::ZERO,
                Duration::from_millis(100),
                30_000,
                30,
                vec![ExclusionRect {
                    min: [-0.15, -0.15],
                    max: [0.15, 0.15],
                }],
            )
        })
        .collect();
    let mut elapsed = Vec::with_capacity(BATCHES as usize);
    let mut frames = Vec::with_capacity(projectors);
    let mut peak_bytes = 0;
    for batch in 1..=BATCHES {
        let now = Duration::from_nanos(u64::from(batch) * 1_000_000_000 / 30);
        let start = Instant::now();
        frames.clear();
        for (i, sink) in sinks.iter_mut().enumerate() {
            let mut source = ReferencePattern::Wave.scan(1000).unwrap();
            source.extend(ReferencePattern::Circle.scan(1000).unwrap());
            let (sin, cos) = (batch as f32 * 0.02 + i as f32).sin_cos();
            for sample in &mut source {
                let [x, y] = sample.position;
                sample.position = [0.8 * (x * cos - y * sin), 0.8 * (x * sin + y * cos)];
            }
            let publication = Publication {
                published_at: now,
                deadline: now + Duration::from_millis(34),
                source: &source,
            };
            let stats = sink.submit(now, publication).expect("valid virtual cycle");
            let frame = sink.play(now);
            assert!(!frame.is_empty());
            assert_eq!(frame.len(), stats.required);
            frames.push(frame);
        }
        black_box(&frames);
        elapsed.push(start.elapsed());
        let bytes: usize = frames.iter().map(|f| size_of_val(f.as_slice())).sum();
        peak_bytes = peak_bytes.max(bytes);
    }
    elapsed.sort_unstable();
    let mean = elapsed.iter().sum::<Duration>() / BATCHES;
    let p95 = elapsed[elapsed.len() * 95 / 100 - 1];
    println!("Playback x {projectors}: mean {mean:?}, p95 {p95:?}, peak {peak_bytes} sample bytes");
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
    for projectors in [1, 4] {
        measure_playback(projectors);
    }
}
