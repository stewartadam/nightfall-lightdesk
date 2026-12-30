// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Single-cycle virtual sink for exercising queue limits and blackout with an
//! injected monotonic clock. This module has no transport or device authority.

use std::time::Duration;

use crate::{
    Sample,
    freshness::PublicationWindow,
    optimizer::{ScanDiagnostics, ScanError, optimize},
    zoning::{ExclusionRect, ZoneError, apply_exclusions},
};

/// Reason the simulated stream discarded its pending work.
#[derive(Debug, PartialEq)]
pub enum Inhibit {
    /// Explicit operator blackout, including a session change.
    Blackout,
    /// The producing engine missed its publication deadline.
    Stale,
    /// A queued cycle cannot finish before expiry.
    Deadline,
    /// A previous cycle was still queued when another was offered.
    QueueFull,
    /// No partial frame may be played.
    OverBudget(ScanDiagnostics),
    /// The submitted mapping or artwork could not be processed.
    Mapping(ZoneError),
    /// A commanded motion failed validation.
    Motion(ScanError),
}

/// Input for one immutable publication, in projector coordinates.
pub struct Publication<'a> {
    /// Source time, including any delivery delay.
    pub published_at: Duration,
    /// Absolute deadline for this cycle.
    pub deadline: Duration,
    /// Geometry before resampling.
    pub source: &'a [Sample],
}

/// One simulation session. Replacing the session discards all queued work.
pub struct VirtualDac {
    clock: PublicationWindow,
    rate: u32,
    target_hz: u32,
    masks: Vec<ExclusionRect>,
    busy_until: Duration,
    queued: Option<(Duration, Duration, Vec<Sample>)>,
    fault: Option<Inhibit>,
}

impl VirtualDac {
    /// Begin a blank simulation using fixed timing and exclusion settings.
    pub fn new(
        start: Duration,
        max_age: Duration,
        rate: u32,
        target_hz: u32,
        masks: Vec<ExclusionRect>,
    ) -> Self {
        Self {
            clock: PublicationWindow::new(start, max_age),
            rate,
            target_hz,
            masks,
            busy_until: start,
            queued: None,
            fault: None,
        }
    }

    /// Discard pending work immediately, retaining the first reason for inhibition.
    fn inhibit(&mut self, reason: Inhibit) {
        self.queued = None;
        self.busy_until = Duration::ZERO;
        self.fault.get_or_insert(reason);
    }

    /// Bypass queue capacity. No publication can clear this latch.
    pub fn blackout(&mut self) {
        self.inhibit(Inhibit::Blackout);
    }

    /// Reserve whole nanoseconds, including any remainder of the current cycle.
    fn finish(&self, now: Duration, count: usize) -> Option<Duration> {
        let nanos = (count as u64 * 1_000_000_000).div_ceil(u64::from(self.rate));
        now.max(self.busy_until)
            .checked_add(Duration::from_nanos(nanos))
    }

    /// Poll independently of publication, including during producer stalls.
    pub fn poll(&mut self, now: Duration) -> Option<&Inhibit> {
        if !self.clock.is_current(now) {
            self.inhibit(Inhibit::Stale);
        } else if let Some((source, deadline, points)) = &self.queued {
            if !self
                .finish(now, points.len())
                .is_some_and(|finish| self.clock.covers(*source, now, finish, *deadline))
            {
                self.inhibit(Inhibit::Deadline);
            }
        }
        self.fault.as_ref()
    }

    /// Accept a strictly newer publication after session start. Ignore duplicates
    /// without extending expiry. A blank publication always cancels queued work.
    pub fn submit(&mut self, now: Duration, frame: Publication<'_>) -> Option<ScanDiagnostics> {
        if self.poll(now).is_some() || !self.clock.publish(frame.published_at, now) {
            return None;
        }
        let path = match apply_exclusions(frame.source, &self.masks) {
            Ok(path) => path,
            Err(error) => {
                self.inhibit(Inhibit::Mapping(error));
                return None;
            }
        };
        let scan = match optimize(&path, self.rate, self.target_hz) {
            Ok(scan) => scan,
            Err(error) => {
                self.inhibit(Inhibit::Motion(error));
                return None;
            }
        };
        if scan.diagnostics.required > scan.diagnostics.budget {
            self.inhibit(Inhibit::OverBudget(scan.diagnostics));
            return None;
        }
        if scan.samples.is_empty() {
            self.queued = None;
            self.busy_until = now;
        } else if self.queued.is_some() {
            self.inhibit(Inhibit::QueueFull);
            return None;
        } else {
            self.queued = Some((frame.published_at, frame.deadline, scan.samples));
        }
        self.poll(now).is_none().then_some(scan.diagnostics)
    }

    /// Start a cycle only when idle. An early call leaves the next cycle queued.
    pub fn play(&mut self, now: Duration) -> Vec<Sample> {
        if self.poll(now).is_some() || now < self.busy_until {
            return Vec::new();
        }
        let Some((_, _, points)) = self.queued.take() else {
            return Vec::new();
        };
        self.busy_until = self
            .finish(now, points.len())
            .expect("finish validated by poll");
        points
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ReferencePattern;

    /// Use milliseconds on one simulated timeline.
    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    /// Start a new simulation with an unambiguous 50 ms expiry.
    fn sink() -> VirtualDac {
        VirtualDac::new(ms(0), ms(50), 30_000, 30, vec![])
    }

    /// Publish geometry with a relaxed scan deadline so expiry is decisive.
    fn frame(source: &[Sample], t: u64) -> Publication<'_> {
        Publication {
            source,
            published_at: ms(t),
            deadline: ms(200),
        }
    }

    /// A late publication or fresh geometry cannot revive expired work.
    #[test]
    fn stale_latches_even_with_a_new_publication() {
        let fan = ReferencePattern::Fan.scan(67).unwrap();
        let mut dac = sink();
        assert!(dac.submit(ms(3), frame(&fan, 1)).is_some());
        assert!(dac.submit(ms(45), frame(&fan, 1)).is_none());
        assert!(dac.submit(ms(51), frame(&fan, 51)).is_none());
        assert_eq!(dac.poll(ms(51)), Some(&Inhibit::Stale));
        assert!(dac.play(ms(52)).is_empty());
    }

    /// The whole cycle must still fit when it leaves the queue.
    #[test]
    fn delayed_consumer_cannot_cross_deadline() {
        let fan = ReferencePattern::Fan.scan(67).unwrap();
        let mut dac = sink();
        assert!(dac.submit(ms(1), frame(&fan, 1)).is_some());
        assert!(dac.play(ms(46)).is_empty());
        assert_eq!(dac.poll(ms(46)), Some(&Inhibit::Deadline));
    }

    /// An inhibit or saturation discards queued work without any drain interval.
    #[test]
    fn blackout_and_backpressure_clear_queue() {
        let fan = ReferencePattern::Fan.scan(67).unwrap();
        for fault in [Inhibit::Blackout, Inhibit::QueueFull] {
            let mut dac = sink();
            assert!(dac.submit(ms(1), frame(&fan, 1)).is_some());
            if fault == Inhibit::Blackout {
                dac.blackout();
            } else {
                assert!(dac.submit(ms(2), frame(&fan, 2)).is_none());
            }
            assert_eq!(dac.poll(ms(3)), Some(&fault));
            assert!(dac.play(ms(3)).is_empty());
        }
    }

    /// Deadline checking includes time occupied by an earlier cycle.
    #[test]
    fn cycles_cannot_overlap_to_fit_a_deadline() {
        let fan = ReferencePattern::Fan.scan(67).unwrap();
        for deadline in [9, 20] {
            let mut dac = sink();
            dac.submit(ms(1), frame(&fan, 1)).unwrap();
            assert!(!dac.play(ms(1)).is_empty());
            let next = Publication {
                deadline: ms(deadline),
                ..frame(&fan, 2)
            };
            let accepted = dac.submit(ms(2), next).is_some();
            assert!(dac.play(ms(2)).is_empty());
            if deadline == 9 {
                assert!(!accepted);
                assert_eq!(dac.poll(ms(3)), Some(&Inhibit::Deadline));
            } else {
                assert!(accepted);
                assert!(!dac.play(ms(7)).is_empty());
            }
        }
    }

    /// A new blank frame preempts an old scan and allows later valid playback.
    #[test]
    fn dark_frame_preempts_and_scans_never_repeat() {
        let fan = ReferencePattern::Fan.scan(67).unwrap();
        let mut dac = sink();
        dac.submit(ms(1), frame(&fan, 1)).unwrap();
        dac.submit(ms(2), frame(&[], 2)).unwrap();
        assert!(dac.play(ms(2)).is_empty());
        dac.submit(ms(3), frame(&fan, 3)).unwrap();
        assert!(!dac.play(ms(4)).is_empty());
        assert!(dac.play(ms(5)).is_empty());
    }
}
