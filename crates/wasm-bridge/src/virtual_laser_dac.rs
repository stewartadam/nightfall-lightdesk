// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! One virtual session per projector. No hardware transport or output authority.

use std::time::Duration;

use nightfall_laser_processing::{
    virtual_dac::{Publication, VirtualDac},
    Sample,
};
use wasm_bindgen::prelude::*;

const RATE: u32 = 30_000;
const REFRESH: u32 = 30;
/// Preview tolerance only. Physical output requires its own measured limits.
const MAX_AGE: Duration = Duration::from_millis(500);

/// Preserve sub-millisecond publication ordering, rejecting non-finite or negative times.
fn timestamp(ms: f64) -> Option<Duration> {
    Duration::try_from_secs_f64(ms / 1000.0).ok()
}

/// Decode complete [x, y, blanking] triples. Coordinates are checked in the DAC.
fn unpack(samples: &[f32]) -> Option<Vec<Sample>> {
    let (triples, trailing) = samples.as_chunks::<3>();
    if !trailing.is_empty() || triples.len() > (RATE / REFRESH) as usize {
        return None;
    }
    triples
        .iter()
        .map(|&[x, y, blanking]| {
            Some(Sample {
                position: [x, y],
                blanked: match blanking {
                    0.0 => false,
                    1.0 => true,
                    _ => return None,
                },
            })
        })
        .collect()
}

/// A bounded virtual sink for the default square zone, with one pending cycle.
#[wasm_bindgen]
pub struct VirtualLaserDac {
    dac: VirtualDac,
    last_now: Duration,
}

#[wasm_bindgen]
impl VirtualLaserDac {
    /// Start at the first publication time on the caller's monotonic clock.
    #[wasm_bindgen(constructor)]
    pub fn new(start_ms: f64) -> Self {
        let start = timestamp(start_ms);
        let last_now = start.unwrap_or_default();
        let mut dac = VirtualDac::new(last_now, MAX_AGE, RATE, REFRESH, vec![]);
        if start.is_none() {
            dac.blackout();
        }
        Self { dac, last_now }
    }

    /// Accept a full optimized cycle and return its sample count. A negative
    /// result rejects this submission. A fault requires a new simulation session.
    pub fn submit(&mut self, published_ms: f64, now_ms: f64, samples: &[f32]) -> i32 {
        let (Some(published_at), Some(points)) = (timestamp(published_ms), unpack(samples)) else {
            self.dac.blackout();
            return -1;
        };
        if !self.poll(now_ms) {
            return -1;
        }
        let now = self.last_now;
        let frame = Publication {
            published_at,
            deadline: published_at.saturating_add(MAX_AGE),
            source: &points,
        };
        if self.dac.submit_cycle(now, frame).is_none() {
            return -1;
        }
        self.dac.play(now);
        points.len() as i32
    }

    /// Discard every pending cycle without waiting for transport capacity.
    pub fn blackout(&mut self) {
        self.dac.blackout();
    }

    /// Report the first latched reason, including motion indices when available.
    pub fn fault_reason(&mut self) -> String {
        self.dac
            .poll(self.last_now)
            .map_or_else(String::new, |fault| format!("{fault:?}"))
    }

    /// Advance queued playback independently, latching stale or inconsistent time.
    pub fn poll(&mut self, now_ms: f64) -> bool {
        let Some(now) = timestamp(now_ms).filter(|now| *now >= self.last_now) else {
            self.dac.blackout();
            return false;
        };
        self.last_now = now;
        self.dac.play(now);
        self.dac.poll(now).is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::laser_inspector::inspect_laser_scan;

    /// Packed inspector output is accepted unchanged up to the simulation deadline.
    #[test]
    fn inspector_cycle_obeys_source_clock_and_never_renews_on_duplicates() {
        let mut dac = VirtualLaserDac::new(0.0);
        let samples = inspect_laser_scan("wave", RATE, REFRESH, false)
            .unwrap()
            .take_samples();
        assert_eq!(dac.submit(0.0, 1.0, &samples), (samples.len() / 3) as i32);
        assert_eq!(dac.submit(0.0, 100.0, &samples), -1);
        assert!(dac.poll(499.99));
        assert!(!dac.poll(500.0));
        assert_eq!(dac.submit(501.0, 501.0, &samples), -1);
    }

    /// Reject partial triples, ambiguous blanking and invalid clock inputs per session.
    #[test]
    fn malformed_input_is_isolated() {
        for input in [vec![0.0], vec![0.0, 0.0, 0.5], vec![1.0; 3003]] {
            let mut dac = VirtualLaserDac::new(0.0);
            assert_eq!(dac.submit(0.0, 0.0, &input), -1);
            assert!(!dac.poll(1.0));
        }
        let mut good = VirtualLaserDac::new(1.0);
        assert_eq!(good.submit(1.0, 1.1, &[]), 0);
        assert!(!good.poll(1.0));
        assert!(!VirtualLaserDac::new(f64::NAN).poll(1.0));
    }
}
