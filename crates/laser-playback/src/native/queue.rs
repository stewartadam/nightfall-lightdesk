// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Whole-cycle Ether Dream rehearsal. Encoded data never leaves this module.
//! Each accepted cycle owns its publication time. No retries or implicit repetition.

use std::{borrow::Cow, time::Duration};

use laser_dac::{
    LaserPoint,
    protocols::ether_dream::protocol::{DacPoint, ReadFromBytes, WriteToBytes, command::Data},
};
use nightfall_laser_processing::{
    Sample,
    freshness::PublicationWindow,
    optimizer::validate_cycle,
    zoning::{ExclusionRect, apply_exclusions},
};

pub(super) const MAX_AGE: Duration = Duration::from_millis(500);
pub(super) const RATE: u32 = 30_000;
pub(super) const HZ: u32 = 30;
pub(super) const MAX_POINTS: usize = (RATE / HZ) as usize;
// Synthetic reservation for testing only. Hardware stop latency is unknown.
const STOP: Duration = Duration::from_millis(5);

/// Immutable result owned by the publication which produced the scan.
pub(super) struct Cycle {
    pub(super) source: Duration,
    points: Vec<DacPoint>,
}

impl Cycle {
    /// Check the projected and reconstructed grids. Reject entire masked strokes
    /// rather than changing authored color or inserting unvalidated cut points.
    pub(super) fn prepare(
        source: Duration,
        samples: &[(Sample, [u8; 3])],
        masks: &[ExclusionRect],
    ) -> Result<Self, &'static str> {
        if samples.is_empty() || samples.len() > MAX_POINTS {
            return Err("invalid scan budget");
        }
        let original: Vec<_> = samples.iter().map(|p| p.0).collect();
        verify(&original, masks)?;
        let points: Vec<_> = samples
            .iter()
            .map(|(p, rgb)| {
                let [x, y] = p.position;
                if p.blanked || *rgb == [0; 3] {
                    DacPoint::from(&LaserPoint::blanked(x, y))
                } else {
                    let [r, g, b] = rgb.map(|v| u16::from(v) * 257);
                    DacPoint::from(&LaserPoint::new(x, y, r, g, b, u16::MAX))
                }
            })
            .collect();
        // The library inverts both axes on the wire.
        let decoded: Vec<_> = points
            .iter()
            .map(|p| Sample {
                position: [p.x, p.y].map(|v| -f32::from(v) / 32767.),
                blanked: p.i == 0,
            })
            .collect();
        verify(&decoded, masks)?;
        Ok(Self { source, points })
    }
}

/// Motion and exclusion checks run after transforms and once more after quantization.
fn verify(points: &[Sample], masks: &[ExclusionRect]) -> Result<(), &'static str> {
    if apply_exclusions(points, masks).map_err(|_| "invalid zone or coordinate")? != points {
        return Err("scan intersects exclusion");
    }
    let scan = validate_cycle(points, RATE, HZ).map_err(|_| "invalid scanner motion")?;
    if scan.samples.is_empty() {
        return Err("empty or over-budget scan");
    }
    Ok(())
}

/// A pending packet does not reserve space until the final source and deadline check.
pub(super) struct Packet {
    source: Duration,
    last: DacPoint,
    count: usize,
    bytes: Vec<u8>,
}

/// One independent simulated route. Only accepted cycles advance the tail.
#[derive(Default)]
pub(super) struct Queue {
    until: Duration,
    waiting_until: Duration,
    previous: Option<DacPoint>,
    source: Option<Duration>,
    last_now: Duration,
}

impl Queue {
    /// A second update can wait behind the active cycle. Coalesce faster publications.
    pub(super) fn busy(&self, now: Duration) -> bool {
        self.waiting_until > now
    }

    /// Serialize a complete update in memory, including dark travel from the previous
    /// cycle. A newer publication cannot refresh or retry an older prepared cycle.
    pub(super) fn encode(&self, cycle: &Cycle) -> Result<Packet, &'static str> {
        let mut points = Vec::with_capacity(cycle.points.len() + 48);
        if let Some(previous) = self.previous {
            let first = cycle.points[0];
            let dx = f64::from(first.x) - f64::from(previous.x);
            let dy = f64::from(first.y) - f64::from(previous.y);
            // Leave quantization headroom below the virtual 1/16 travel limit.
            let steps = (dx.hypot(dy) / 2046.).ceil() as usize;
            for index in 1..steps {
                let t = index as f64 / steps as f64;
                points.push(DacPoint {
                    x: (f64::from(previous.x) + dx * t).round() as i16,
                    y: (f64::from(previous.y) + dy * t).round() as i16,
                    ..first
                });
            }
        }
        points.extend_from_slice(&cycle.points);
        if points.len() > MAX_POINTS {
            return Err("transition exceeds cycle budget");
        }
        let mut bytes = Vec::with_capacity(3 + points.len() * 18);
        Data {
            points: Cow::Borrowed(&points),
        }
        .write_to_bytes(&mut bytes)
        .map_err(|_| "Ether Dream encoding failed")?;
        let mut input = bytes.as_slice();
        let decoded = Data::read_from_bytes(&mut input).map_err(|_| "Ether Dream decode failed")?;
        if decoded.points.as_ref() != points || !input.is_empty() {
            return Err("Ether Dream codec changed the scan");
        }
        Ok(Packet {
            source: cycle.source,
            last: *points.last().ok_or("empty scan")?,
            count: points.len(),
            bytes,
        })
    }

    /// Constant-time acceptance under the publication lock, using the clock after encoding.
    pub(super) fn accept(
        &mut self,
        packet: &Packet,
        latest: Duration,
        now: Duration,
        capacity: usize,
    ) -> Result<(usize, usize), &'static str> {
        if now < self.last_now
            || self.source.is_some_and(|s| packet.source <= s)
            || packet.source != latest
            || latest > now
        {
            return Err("superseded or reordered publication");
        }
        if self.busy(now) {
            return Err("queue saturated");
        }
        let waiting =
            (self.until.saturating_sub(now).as_nanos() * u128::from(RATE)).div_ceil(1_000_000_000);
        if waiting + packet.count as u128 > capacity as u128 {
            return Err("insufficient FIFO capacity");
        }
        let duration =
            Duration::from_nanos((packet.count as u64 * 1_000_000_000).div_ceil(u64::from(RATE)));
        let end = self
            .until
            .max(now)
            .checked_add(duration)
            .ok_or("clock overflow")?;
        let finish = end.checked_add(STOP).ok_or("clock overflow")?;
        if !PublicationWindow::new(latest, MAX_AGE).covers(
            packet.source,
            now,
            finish,
            Duration::MAX,
        ) {
            return Err("insufficient time to play and stop");
        }
        self.waiting_until = self.until;
        self.until = end;
        self.last_now = now;
        self.previous = Some(packet.last);
        self.source = Some(latest);
        Ok((packet.count, packet.bytes.len()))
    }

    /// Exercise a complete rehearsal update on a synthetic MK2.
    #[cfg(test)]
    fn submit(
        &mut self,
        cycle: &Cycle,
        latest: Duration,
        now: Duration,
    ) -> Result<usize, &'static str> {
        let packet = self.encode(cycle)?;
        self.accept(&packet, latest, now, 8000)
            .map(|(_, bytes)| bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Create a small closed stroke with distinct lit and blank coordinates.
    fn line(start: f32) -> Vec<(Sample, [u8; 3])> {
        [
            (0., true),
            (0., false),
            (0.01, false),
            (0.01, true),
            (0., true),
        ]
        .map(|(x, blanked)| {
            (
                Sample {
                    position: [start + x, 0.],
                    blanked,
                },
                [1, 2, 3],
            )
        })
        .to_vec()
    }

    /// Preserve source identity even for identical artwork, and budget inter-cycle travel.
    #[test]
    fn changing_frames() {
        let mut q = Queue::default();
        let ms = Duration::from_millis;
        let a = Cycle::prepare(ms(1), &line(-0.5), &[]).unwrap();
        let b = Cycle::prepare(ms(2), &line(0.5), &[]).unwrap();
        assert_eq!(q.submit(&a, ms(1), ms(1)), Ok(93));
        assert!(q.submit(&a, ms(2), ms(2)).is_err());
        assert!(q.submit(&b, ms(2), ms(2)).unwrap() > 93);
        assert!(q.submit(&b, ms(2), ms(3)).is_err());
        assert_eq!(b.points[0].i, 0);
        assert_eq!(b.points[1].g, 514);
    }

    /// A burst cannot extend the tail beyond one pending cycle, even for short scans.
    #[test]
    fn burst_keeps_the_accepted_tail() {
        let mut q = Queue::default();
        let us = Duration::from_micros;
        for i in 1..=2 {
            let cycle = Cycle::prepare(us(i), &line(0.), &[]).unwrap();
            q.submit(&cycle, us(i), us(i)).unwrap();
        }
        let tail = q.until;
        let cycle = Cycle::prepare(us(3), &line(0.), &[]).unwrap();
        assert_eq!(q.submit(&cycle, us(3), us(3)), Err("queue saturated"));
        assert_eq!(q.until, tail);
        assert!(!q.busy(us(168)));
    }

    /// Finish serialization before checking remaining FIFO capacity and publication age.
    #[test]
    fn reject_late_or_partial_packets_without_reserving_space() {
        let mut q = Queue::default();
        let us = Duration::from_micros;
        q.submit(
            &Cycle::prepare(us(0), &line(0.), &[]).unwrap(),
            us(0),
            us(0),
        )
        .unwrap();
        let packet = q
            .encode(&Cycle::prepare(us(1), &line(0.), &[]).unwrap())
            .unwrap();
        assert_eq!(
            q.accept(&packet, us(1), us(1), 9),
            Err("insufficient FIFO capacity")
        );
        assert!(q.accept(&packet, us(1), MAX_AGE, 8000).is_err());
        assert_eq!(q.source, Some(us(0)));
    }

    /// Exercise changing packets over a single local stream. The simulated receiver
    /// deliberately withholds the second acknowledgement until cancellation.
    #[test]
    fn loopback_cancel_during_second_packet() {
        use std::{
            io::{Read, Write},
            net::{Ipv4Addr, TcpListener, TcpStream},
            thread,
            time::Instant,
        };

        use laser_dac::ether_dream::protocol::DacResponse;

        use crate::native::cancellation::TcpWatchdog;

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut sender = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let limit = Duration::from_secs(3);
        peer.set_read_timeout(Some(limit)).unwrap();
        sender.set_read_timeout(Some(limit)).unwrap();
        let gate = TcpWatchdog::new(&sender, Instant::now() + limit).unwrap();
        let mut queue = Queue::default();
        let mut packets = Vec::new();
        for (index, x) in [-0.5, 0.5].into_iter().enumerate() {
            let at = Duration::from_millis(index as u64);
            let cycle = Cycle::prepare(at, &line(x), &[]).unwrap();
            let packet = queue.encode(&cycle).unwrap();
            queue.accept(&packet, at, at, 8000).unwrap();
            packets.push(packet.bytes);
        }
        sender.write_all(&packets[0]).unwrap();
        let first = Data::read_from_bytes(&mut peer).unwrap();
        assert_eq!(first.points.len(), 5);
        let mut ack = [0u8; 22];
        ack[..5].copy_from_slice(&[b'a', b'd', 2, 0, 2]);
        ack[12..14].copy_from_slice(&5u16.to_le_bytes());
        peer.write_all(&ack[..3]).unwrap();
        peer.write_all(&ack[3..]).unwrap();
        let response = DacResponse::read_from_bytes(&mut sender).unwrap();
        assert_eq!(response.response, DacResponse::ACK);
        assert_eq!(response.command, b'd');
        assert_eq!(response.dac_status.buffer_fullness, 5);
        sender.write_all(&packets[1]).unwrap();
        let blocked = thread::spawn(move || DacResponse::read_from_bytes(sender));
        let second = Data::read_from_bytes(&mut peer).unwrap();
        let travel = second.points.len() - first.points.len();
        assert!(travel > 0);
        assert!(
            second.points[..travel]
                .iter()
                .all(|p| (p.r, p.g, p.b, p.i) == (0, 0, 0, 0))
        );
        gate.cancel().unwrap();
        assert!(blocked.join().unwrap().is_err());
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }

    /// Mask crossings, late arrivals and nonfinite coordinates fail before acceptance.
    #[test]
    fn rejects_invalid_cycles() {
        let mut input = line(0.);
        let mask = ExclusionRect {
            min: [0.003, -1.],
            max: [0.005, 1.],
        };
        assert!(Cycle::prepare(Duration::ZERO, &input, &[mask]).is_err());
        let cycle = Cycle::prepare(Duration::ZERO, &input, &[]).unwrap();
        assert!(
            Queue::default()
                .submit(&cycle, Duration::ZERO, MAX_AGE - STOP)
                .is_err()
        );
        input[0].0.position[0] = f32::NAN;
        assert!(Cycle::prepare(Duration::ZERO, &input, &[]).is_err());
    }
}
