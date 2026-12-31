// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Single-publication experiment. Each session owns exactly one immutable cycle.
//! A replacement revokes the session rather than extending a cached slice's lease.

use std::sync::atomic::AtomicBool;

use super::*;

// Synthetic test limits, not measured device performance.
const CHUNK: usize = 300;
const STOP: Duration = Duration::from_millis(5);

struct Guarded {
    sink: MemoryDac,
    clock: Arc<AtomicU64>,
    revoked: Arc<AtomicBool>,
    cycle: Vec<LaserPoint>,
    window: PublicationWindow,
    deadline: Duration,
    last_check: Duration,
    queued: usize,
    stopped: bool,
}

impl Guarded {
    /// Bind untagged slices to this cycle, advancing only on successful writes.
    fn matches_cycle(&self, points: &[LaserPoint]) -> bool {
        !self.cycle.is_empty()
            && points.iter().eq(self
                .cycle
                .iter()
                .cycle()
                .skip(self.queued % self.cycle.len())
                .take(points.len()))
    }

    /// Count all accepted points as outstanding until stop. The mock supplies no drain evidence.
    fn permits(&mut self, count: usize) -> bool {
        let now = Duration::from_millis(self.clock.load(Ordering::SeqCst));
        if self.stopped || now < self.last_check || self.revoked.load(Ordering::SeqCst) {
            return false;
        }
        self.last_check = now;
        let Some(points) = self.queued.checked_add(count) else {
            return false;
        };
        let Some(nanos) = (points as u64).checked_mul(1_000_000_000) else {
            return false;
        };
        let playback = Duration::from_nanos(nanos.div_ceil(u64::from(RATE)));
        now.checked_add(playback)
            .and_then(|end| end.checked_add(STOP))
            .is_some_and(|end| self.window.covers(Duration::ZERO, now, end, self.deadline))
    }

    /// Request cancellation before ending the session. A stop request is not a dark confirmation.
    fn reject(&mut self) -> Result<WriteOutcome> {
        self.stop()?;
        Err(Error::disconnected("publication no longer covers playback"))
    }
}

impl DacBackend for Guarded {
    /// Keep the simulated DAC's scheduling policy.
    fn dac_type(&self) -> DacType {
        self.sink.dac_type()
    }
    /// Retain the simulated DAC's advertised point limits.
    fn caps(&self) -> &DacCapabilities {
        self.sink.caps()
    }
    /// Never reuse a stopped session after reconnect.
    fn connect(&mut self) -> Result<()> {
        if self.stopped {
            return Err(Error::disconnected("session retired"));
        }
        self.sink.connect()
    }
    /// Retire this publication permanently on link loss.
    fn disconnect(&mut self) -> Result<()> {
        let stop = self.stop();
        stop.and(self.sink.disconnect())
    }
    /// Latch even a failed cancellation so no further write is admitted.
    fn stop(&mut self) -> Result<()> {
        if self.stopped {
            return Ok(());
        }
        self.stopped = true;
        // A disconnected scheduler can exit without calling set_shutter(false).
        // Attempt both operations even when the stop request fails.
        let stop = self.sink.stop();
        stop.and(self.sink.set_shutter(false))
    }
    /// Forward connection reporting independently of the guard latch.
    fn is_connected(&self) -> bool {
        self.sink.is_connected()
    }
    /// Explicitly stop on a falling edge because Ether Dream has no shutter operation.
    fn set_shutter(&mut self, open: bool) -> Result<()> {
        if open && !self.permits(0) {
            return Err(Error::disconnected("invalid session"));
        }
        if !open && self.sink.open {
            return self.stop();
        }
        self.sink.set_shutter(open)
    }
}

impl FifoBackend for Guarded {
    /// The scheduler sees the same empty FIFO as in the control experiment.
    fn estimator(&self) -> &dyn BufferEstimator {
        self.sink.estimator()
    }
    /// Limit individual submissions to ten milliseconds at the fixed test rate.
    fn target_buffer_ceiling(&self) -> Option<usize> {
        Some(CHUNK)
    }
    /// Check each attempt, including cached retries. Recheck after a delayed acceptance.
    fn try_write_points(&mut self, pps: u32, points: &[LaserPoint]) -> Result<WriteOutcome> {
        if !self.sink.open && dark(points) {
            // A disarmed scheduler may generate idle blanks. Never forward them after stop.
            return Ok(WriteOutcome::WouldBlock);
        }
        if !self.sink.open
            || pps != RATE
            || points.is_empty()
            || points.len() > CHUNK
            || !self.matches_cycle(points)
            || !self.permits(points.len())
        {
            return self.reject();
        }
        match self.sink.try_write_points(pps, points) {
            Ok(WriteOutcome::Written) => {
                self.queued += points.len();
                if !self.permits(0) {
                    return self.reject();
                }
                Ok(WriteOutcome::Written)
            }
            Ok(WriteOutcome::WouldBlock) => Ok(WriteOutcome::WouldBlock),
            Err(error) => {
                self.stop()?;
                Err(error)
            }
        }
    }
}

/// Attach a unique revocation flag to a single synthetic publication at time zero.
fn guarded(deadline_ms: u64) -> (Probe, Arc<AtomicBool>) {
    let revoked = Arc::new(AtomicBool::new(false));
    let cycle = cycle();
    let probe = Probe::start(cycle.clone(), |sink, clock| {
        Box::new(Guarded {
            sink,
            clock,
            cycle,
            revoked: revoked.clone(),
            window: PublicationWindow::new(Duration::ZERO, Duration::from_millis(AGE_MS)),
            deadline: Duration::from_millis(deadline_ms),
            last_check: Duration::ZERO,
            queued: 0,
            stopped: false,
        })
    });
    (probe, revoked)
}

/// Require stop before any other write and inspect every remaining event after worker exit.
fn check_stop(probe: Probe, accepted: usize) {
    assert!(matches!(
        probe.events.recv_timeout(WAIT).unwrap(),
        Event::Stopped
    ));
    assert_eq!(probe.session.join().unwrap(), SessionExit::Disconnected);
    let events: Vec<_> = probe.events.try_iter().collect();
    assert!(
        matches!(events.as_slice(), [Event::Closed { accepted_lit }] if *accepted_lit == accepted),
        "{events:?}"
    );
}

/// Reproduce the filter-only stale retry and prove that it never reaches the inner sink.
#[test]
fn rejects_expired_retry() {
    let (probe, _) = guarded(AGE_MS);
    assert!(!dark(&probe.write()));
    probe.expire();
    probe.reply(WriteOutcome::WouldBlock);
    check_stop(probe, 0);
}

/// A new session cannot refresh an earlier pending write even when time has not advanced.
#[test]
fn rejects_revoked_retry() {
    let (probe, revoked) = guarded(AGE_MS);
    assert!(!dark(&probe.write()));
    revoked.store(true, Ordering::SeqCst);
    probe.reply(WriteOutcome::WouldBlock);
    check_stop(probe, 0);
}

/// The scheduler can mix a new publication into the same chunk as the old cycle's tail.
#[test]
fn rejects_replacement_without_a_new_lease() {
    let (probe, _) = guarded(AGE_MS);
    assert_eq!(probe.write().len(), CHUNK);
    let mut replacement = cycle();
    for point in &mut replacement {
        std::mem::swap(&mut point.r, &mut point.b);
    }
    probe.session.send_frame(Frame::new(replacement));
    probe.reply(WriteOutcome::Written);
    check_stop(probe, 1);
}

/// Retries cost no extra queue space. Two ten-ms chunks plus stop hit the strict deadline.
#[test]
fn counts_accepted_points_and_stop_margin() {
    let (probe, _) = guarded(25);
    let first = probe.write();
    assert_eq!(first.len(), CHUNK);
    assert!(!dark(&first));
    probe.reply(WriteOutcome::WouldBlock);
    assert_eq!(probe.write(), first);
    probe.reply(WriteOutcome::Written);
    check_stop(probe, 1);
}

/// A write already in flight may succeed late. Only cancellation remains possible.
#[test]
fn requests_stop_after_late_acceptance() {
    let (probe, _) = guarded(AGE_MS);
    assert!(!dark(&probe.write()));
    probe.expire();
    probe.reply(WriteOutcome::Written);
    check_stop(probe, 1);
}

/// Verify that a retry with time remaining can still violate the playback deadline.
#[test]
fn retry_requires_room_to_play_and_stop() {
    let (probe, _) = guarded(AGE_MS);
    assert_eq!(probe.write().len(), CHUNK);
    probe.clock.store(AGE_MS - 15, Ordering::SeqCst);
    probe.reply(WriteOutcome::WouldBlock);
    check_stop(probe, 0);
}

/// Check exact sample continuity through a loop and retire the session on a transport error.
#[test]
fn preserves_fresh_points_until_disconnect() {
    let points = cycle();
    let (probe, _) = guarded(AGE_MS);
    let mut expected = points.iter().cycle();
    for _ in 0..3 {
        let chunk = probe.write();
        assert!(chunk.iter().eq(expected.by_ref().take(chunk.len())));
        probe.reply(WriteOutcome::Written);
    }
    assert!(!dark(&probe.write()));
    probe
        .responses
        .send(Err(Error::disconnected("synthetic link loss")))
        .unwrap();
    check_stop(probe, 3);
}

/// A user blackout must issue stop even when the source is fresh and the FIFO is busy.
#[test]
fn blackout_requests_stop_before_session_teardown() {
    let (probe, _) = guarded(AGE_MS);
    assert!(!dark(&probe.write()));
    let control = probe.session.control();
    control.disarm().unwrap();
    probe.reply(WriteOutcome::WouldBlock);
    assert!(matches!(
        probe.events.recv_timeout(WAIT).unwrap(),
        Event::Stopped
    ));
    assert!(matches!(
        probe.events.recv_timeout(WAIT).unwrap(),
        Event::Closed { accepted_lit: 0 }
    ));
    control.stop().unwrap();
    assert_eq!(probe.session.join().unwrap(), SessionExit::Stopped);
    assert!(probe.events.try_recv().is_err());
}
