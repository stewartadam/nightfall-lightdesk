// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Probe the real laser-dac frame scheduler with a scripted memory-only FIFO.
//! No hardware features, discovery, network sockets or device handles.
#![cfg(not(target_arch = "wasm32"))]

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};

use laser_dac::{
    BackendKind, Dac, DacBackend, DacCapabilities, DacInfo, DacType, Error, FifoBackend, Frame,
    FrameSession, FrameSessionConfig, LaserPoint, OutputFilter, OutputFilterContext, Result,
    SessionExit, TransitionPlan, WriteOutcome, buffer_estimate::BufferEstimator, caps_for_dac_type,
};
use nightfall_laser_processing::{
    ReferencePattern, freshness::PublicationWindow, optimizer::optimize,
};

const RATE: u32 = 30_000;
const WAIT: Duration = Duration::from_secs(3);
const AGE_MS: u64 = 50;

#[path = "frame_api/guarded.rs"]
mod guarded;

/// The publication clock is independent of the crate's scheduler thread.
struct Deadline {
    clock: Arc<AtomicU64>,
    window: PublicationWindow,
}

impl OutputFilter for Deadline {
    /// Preserve scanner motion while extinguishing all channels once the publisher stalls.
    fn filter(&mut self, points: &mut [LaserPoint], _: &OutputFilterContext) {
        let now = Duration::from_millis(self.clock.load(Ordering::SeqCst));
        if !self.window.is_current(now) {
            for point in points {
                *point = LaserPoint::blanked(point.x, point.y);
            }
        }
    }
}

#[derive(Debug)]
enum Event {
    Write(Vec<LaserPoint>),
    Closed { accepted_lit: usize },
    Stopped,
}

struct MemoryDac {
    caps: DacCapabilities,
    events: Sender<Event>,
    responses: Receiver<Result<WriteOutcome>>,
    connected: bool,
    open: bool,
    accepted_lit: usize,
}

impl DacBackend for MemoryDac {
    /// Select the network FIFO scheduling policy without instantiating a network driver.
    fn dac_type(&self) -> DacType {
        DacType::EtherDream
    }
    /// Advertise the crate's standard Ether Dream capabilities.
    fn caps(&self) -> &DacCapabilities {
        &self.caps
    }
    /// Mark the memory sink available.
    fn connect(&mut self) -> Result<()> {
        self.connected = true;
        Ok(())
    }
    /// Simulate loss of the local sink.
    fn disconnect(&mut self) -> Result<()> {
        self.connected = false;
        Ok(())
    }
    /// Expose the simulated link state to the session.
    fn is_connected(&self) -> bool {
        self.connected
    }
    /// Distinguish a backend stop request from a shutter notification.
    fn stop(&mut self) -> Result<()> {
        let _ = self.events.send(Event::Stopped);
        Ok(())
    }
    /// Record only falling edges so initialization cannot satisfy a blackout assertion.
    fn set_shutter(&mut self, open: bool) -> Result<()> {
        if self.open && !open {
            let _ = self.events.send(Event::Closed {
                accepted_lit: self.accepted_lit,
            });
        }
        self.open = open;
        Ok(())
    }
}

impl BufferEstimator for MemoryDac {
    /// The test controls pacing by acknowledging individual writes.
    fn estimated_fullness(&self, _: Instant, _: u32) -> u64 {
        0
    }
}

impl FifoBackend for MemoryDac {
    /// Report an empty synthetic FIFO to request the next slice.
    fn estimator(&self) -> &dyn BufferEstimator {
        self
    }
    /// Pause at the backend boundary so expiry and blackout happen at known points.
    fn try_write_points(&mut self, pps: u32, points: &[LaserPoint]) -> Result<WriteOutcome> {
        assert_eq!(pps, RATE);
        if !self.open {
            assert!(dark(points));
            return Ok(WriteOutcome::Written);
        }
        self.events
            .send(Event::Write(points.to_vec()))
            .map_err(|_| Error::disconnected("test ended"))?;
        let outcome = self
            .responses
            .recv_timeout(WAIT)
            .map_err(|_| Error::disconnected("missing simulated DAC response"))??;
        if matches!(outcome, WriteOutcome::Written) && !dark(points) {
            self.accepted_lit += 1;
        }
        Ok(outcome)
    }
}

/// Test every colour and intensity channel, including blank travel.
fn dark(points: &[LaserPoint]) -> bool {
    points.iter().all(|p| p.r | p.g | p.b | p.intensity == 0)
}

struct Probe {
    events: Receiver<Event>,
    responses: Sender<Result<WriteOutcome>>,
    clock: Arc<AtomicU64>,
    session: FrameSession,
}

impl Probe {
    /// Present the supplied cycle verbatim with all seam planning owned by Nightfall.
    fn new(points: Vec<LaserPoint>) -> Self {
        Self::start(points, |sink, _| Box::new(sink))
    }

    /// Run the same scheduler and filter against either the original or guarded FIFO.
    fn start(
        points: Vec<LaserPoint>,
        backend: impl FnOnce(MemoryDac, Arc<AtomicU64>) -> Box<dyn FifoBackend>,
    ) -> Self {
        let (tx, events) = mpsc::channel();
        let (responses, rx) = mpsc::channel();
        let clock = Arc::new(AtomicU64::new(0));
        let caps = caps_for_dac_type(&DacType::EtherDream);
        let info = DacInfo::new("memory", "memory", DacType::EtherDream, caps.clone());
        let sink = MemoryDac {
            caps,
            events: tx,
            responses: rx,
            connected: false,
            open: false,
            accepted_lit: 0,
        };
        let dac = Dac::new(
            info,
            BackendKind::fifo(backend(sink, clock.clone())).unwrap(),
        );
        let config = FrameSessionConfig::new(RATE)
            .with_startup_blank(Duration::ZERO)
            .with_color_delay(Duration::ZERO)
            .with_transition_fn(Box::new(|_, _, _| TransitionPlan::Transition(Vec::new())))
            .with_output_filter(Box::new(Deadline {
                clock: clock.clone(),
                window: PublicationWindow::new(Duration::ZERO, Duration::from_millis(AGE_MS)),
            }));
        let (session, _) = dac.start_frame_session(config).unwrap();
        session.send_frame(Frame::new(points));
        session.control().arm().unwrap();
        Self {
            events,
            responses,
            clock,
            session,
        }
    }

    /// Require an actual attempted write from the session worker.
    fn write(&self) -> Vec<LaserPoint> {
        let Event::Write(points) = self.events.recv_timeout(WAIT).unwrap() else {
            panic!("unexpected shutter close")
        };
        assert!(!points.is_empty());
        points
    }

    /// Advance the scheduler past a successful or blocked write.
    fn reply(&self, result: WriteOutcome) {
        self.responses.send(Ok(result)).unwrap();
    }

    /// Simulate an engine that has stopped publishing at the exact freshness boundary.
    fn expire(&self) {
        self.clock.store(AGE_MS, Ordering::SeqCst);
    }
}

/// Convert an optimized virtual wave to full precision points with distinct colours.
fn cycle() -> Vec<LaserPoint> {
    optimize(&ReferencePattern::Wave.scan(1000).unwrap(), RATE, 30)
        .unwrap()
        .samples
        .into_iter()
        .map(|s| {
            let [x, y] = s.position;
            if s.blanked {
                LaserPoint::blanked(x, y)
            } else {
                LaserPoint::new(x, y, 100, 200, 300, 400)
            }
        })
        .collect()
}

/// Compare every sample across chunk and loop boundaries, then starve the publisher.
#[test]
fn preserves_cycles_and_blanks_new_chunks_at_expiry() {
    let points = cycle();
    let probe = Probe::new(points.clone());
    let mut expected = points.iter().cycle();
    let mut total = 0;
    while total < points.len() * 2 {
        let chunk = probe.write();
        assert!(chunk.iter().eq(expected.by_ref().take(chunk.len())));
        total += chunk.len();
        probe.reply(WriteOutcome::Written);
    }
    let in_flight = probe.write();
    assert!(!dark(&in_flight));
    probe.expire();
    probe.reply(WriteOutcome::Written);
    assert!(dark(&probe.write()));
    probe.session.control().stop().unwrap();
    probe.reply(WriteOutcome::WouldBlock);
    assert_eq!(probe.session.join().unwrap(), SessionExit::Stopped);
}

/// A colour change published during a write must start exactly at a complete scan boundary.
#[test]
fn switches_at_an_unmodified_seam() {
    let first = cycle();
    let mut second = first.clone();
    for p in &mut second {
        std::mem::swap(&mut p.r, &mut p.b);
    }
    let probe = Probe::new(first.clone());
    let mut output = probe.write();
    let boundary = output.len().next_multiple_of(first.len());
    probe.session.send_frame(Frame::new(second.clone()));
    while output.len() < boundary + second.len() {
        probe.reply(WriteOutcome::Written);
        output.extend(probe.write());
    }
    probe.session.control().stop().unwrap();
    probe.reply(WriteOutcome::WouldBlock);
    assert_eq!(probe.session.join().unwrap(), SessionExit::Stopped);
    let expected = first
        .iter()
        .cycle()
        .take(boundary)
        .chain(second.iter().cycle());
    assert!(output.iter().eq(expected.take(output.len())));
}

/// Characterize the unsafe retry explicitly. A filter alone cannot enforce expiry.
#[test]
fn blocked_retry_bypasses_deadline_filter() {
    let probe = Probe::new(cycle());
    let original = probe.write();
    assert!(!dark(&original));
    probe.expire();
    probe.reply(WriteOutcome::WouldBlock);
    assert_eq!(probe.write(), original);
    probe.reply(WriteOutcome::Written);
    assert!(dark(&probe.write()));
    probe
        .responses
        .send(Err(Error::disconnected("simulated link loss")))
        .unwrap();
    assert_eq!(probe.session.join().unwrap(), SessionExit::Disconnected);
}

/// An independent watchdog disarm must preempt a pending retry before another lit write.
#[test]
fn disarm_interrupts_backpressure() {
    let probe = Probe::new(cycle());
    assert!(!dark(&probe.write()));
    probe.reply(WriteOutcome::Written);
    assert!(!dark(&probe.write()));
    probe.expire();
    let control = probe.session.control();
    control.disarm().unwrap();
    probe.reply(WriteOutcome::WouldBlock);
    assert!(matches!(
        probe.events.recv_timeout(WAIT).unwrap(),
        Event::Closed { accepted_lit: 1 }
    ));
    assert!(!control.is_armed());
    control.stop().unwrap();
    assert_eq!(probe.session.join().unwrap(), SessionExit::Stopped);
    assert!(matches!(probe.events.try_recv(), Ok(Event::Stopped)));
}
