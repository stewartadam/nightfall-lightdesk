// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Deterministic host simulation. All events, including operator presence and
//! proof of exclusive ownership, are injected by a test harness. No network
//! message or client role may be treated as actual proof of those conditions.

use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use crate::{
    Sample,
    virtual_dac::{Publication, VirtualDac},
    zoning::ExclusionRect,
};

const MAX_AGE: Duration = Duration::from_millis(500);
const ACK_TIMEOUT: Duration = Duration::from_millis(50);

/// Opaque simulation revision. Never restore this from a show or backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session(u64);

/// Disjoint across projectors and replacement workers in the same harness.
fn new_session() -> Session {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    Session(
        NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .expect("simulation session numbers exhausted"),
    )
}

/// Identity and revision of the configuration approved by the simulated host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub projector: u64,
    pub device: u64,
    pub show: u64,
    pub calibration: u64,
}

/// Simulated ingress provenance, supplied by the harness only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    Local { host: u64, confirmed: bool },
    Phone,
    Web,
    Agent,
    RemoteApi,
    Midi,
    Osc,
    Macro,
    Schedule,
    Anonymous,
}

/// The first latched fault survives disconnect, replacement and promotion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    Blackout,
    OwnershipUnknown,
    Disconnect,
    Scanner,
    AcknowledgementTimeout,
    ClockRegression,
    InvalidPublication,
    Scan(String),
    GroupLost,
    DuplicateClaim,
}

/// Session and producer sequence echoed by a simulated acknowledgement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub session: Session,
    pub sequence: u64,
}

/// A single bounded reservation in the host queue or the simulated device.
#[derive(Clone, Copy, Debug)]
struct Reservation {
    ticket: Ticket,
    points: usize,
    deadline: Duration,
}

/// Snapshot of simulated state. An acknowledgement never proves beam termination.
#[derive(Debug)]
pub struct Status<'a> {
    pub binding: Binding,
    pub session: Session,
    pub host: Option<u64>,
    pub epoch: u64,
    pub connected: bool,
    pub scanner_healthy: bool,
    pub verified: bool,
    pub armed: bool,
    pub fault: Option<&'a Fault>,
    pub pending_points: usize,
    pub unacknowledged_points: usize,
    pub last_sequence: Option<u64>,
    pub source_age: Option<Duration>,
    pub stop_unconfirmed: bool,
}

/// One virtual projector with a one-cycle queue and a single outstanding write.
/// The supervisor outlives worker replacement. Call poll even without new data.
pub struct VirtualTransport {
    binding: Binding,
    session: Session,
    host: Option<u64>,
    epoch: u64,
    connected: bool,
    scanner_healthy: bool,
    masks: Option<Vec<ExclusionRect>>,
    dac: Option<VirtualDac>,
    pending: Option<Reservation>,
    sent: Option<Reservation>,
    last: Option<(u64, Duration)>,
    clock: Duration,
    fault: Option<Fault>,
    stop_unconfirmed: bool,
}

impl VirtualTransport {
    /// A new supervisor owns no claim and cannot consume queued frames.
    pub fn new(binding: Binding) -> Self {
        Self {
            binding,
            session: new_session(),
            host: None,
            epoch: 0,
            connected: true,
            scanner_healthy: true,
            masks: None,
            dac: None,
            pending: None,
            sent: None,
            last: None,
            clock: Duration::ZERO,
            fault: None,
            stop_unconfirmed: false,
        }
    }

    /// Read the last polled state without extending either deadline.
    pub fn status(&self) -> Status<'_> {
        Status {
            binding: self.binding,
            session: self.session,
            host: self.host,
            epoch: self.epoch,
            connected: self.connected,
            scanner_healthy: self.scanner_healthy,
            verified: self.masks.is_some(),
            armed: self.dac.is_some(),
            fault: self.fault.as_ref(),
            pending_points: self.pending.map_or(0, |r| r.points),
            unacknowledged_points: self.sent.map_or(0, |r| r.points),
            last_sequence: self.last.map(|(seq, _)| seq),
            source_age: self.last.map(|(_, time)| self.clock.saturating_sub(time)),
            stop_unconfirmed: self.stop_unconfirmed,
        }
    }

    /// Cancel both slots synchronously. A failed link cannot confirm cancellation.
    fn revoke(&mut self) {
        self.session = new_session();
        if let Some(mut dac) = self.dac.take() {
            dac.blackout();
        }
        self.pending = None;
        self.sent = None;
        self.masks = None;
    }

    /// Retain the first diagnostic until an explicit local clear.
    fn inhibit(&mut self, fault: Fault) {
        self.fault.get_or_insert(fault);
        self.revoke();
    }

    /// Reject old elections. A newer term alone cannot establish device ownership.
    pub fn promote(&mut self, host: u64, epoch: u64, previous_fenced: bool) -> bool {
        if epoch <= self.epoch {
            return false;
        }
        self.epoch = epoch;
        if !previous_fenced {
            self.lose_authority();
            return false;
        }
        self.revoke();
        self.host = Some(host);
        true
    }

    /// Model demotion or partition, including loss of stop confirmation.
    pub fn lose_authority(&mut self) {
        self.host = None;
        self.stop_unconfirmed = true;
        self.inhibit(Fault::OwnershipUnknown);
    }

    /// Changing shows, devices or calibration and restarting workers invalidate
    /// all queued work even if a previous binding is eventually restored.
    pub fn replace(&mut self, binding: Binding) {
        self.revoke();
        self.binding = binding;
    }

    /// A lost connection latches uncertainty even after the link returns.
    pub fn set_connected(&mut self, connected: bool) {
        if self.connected == connected {
            return;
        }
        self.connected = connected;
        if connected {
            self.revoke();
        } else {
            self.stop_unconfirmed = true;
            self.inhibit(Fault::Disconnect);
        }
    }

    /// A healthy scanner report for this session permits clearing, never automatic recovery.
    pub fn report_scanner(&mut self, session: Session, healthy: bool) {
        if session != self.session || !self.connected {
            return;
        }
        self.scanner_healthy = healthy;
        if !healthy {
            self.inhibit(Fault::Scanner);
        }
    }

    /// An authenticated stop does not require an arm privilege or a queue slot.
    pub fn blackout(&mut self, client: Client) -> bool {
        if client == Client::Anonymous {
            return false;
        }
        self.inhibit(Fault::Blackout);
        true
    }

    /// Require fresh stop feedback for this session after a lost link or partition.
    pub fn confirm_stop(&mut self, session: Session) -> bool {
        if session != self.session || !self.connected || self.host.is_none() || self.dac.is_some() {
            return false;
        }
        self.stop_unconfirmed = false;
        true
    }

    /// Simulate a trusted confirmation bound to the current host and revision.
    fn authorized(&self, session: Session, client: Client) -> bool {
        session == self.session
            && self.connected
            && self.scanner_healthy
            && !self.stop_unconfirmed
            && matches!(client, Client::Local{host, confirmed:true} if Some(host) == self.host)
    }

    /// Clearing consumes the confirmation and always returns to unverified idle.
    pub fn clear(&mut self, session: Session, client: Client) -> bool {
        if self.fault.is_none() || !self.authorized(session, client) {
            return false;
        }
        self.fault = None;
        self.revoke();
        true
    }

    /// Model a fresh binding check with the actual candidate cycle and current masks.
    /// Preflight work is discarded and never carried over to the armed session.
    pub fn verify(
        &mut self,
        session: Session,
        binding: Binding,
        masks: Vec<ExclusionRect>,
        cycle: &[Sample],
    ) -> bool {
        if session != self.session
            || self.host.is_none()
            || !self.connected
            || self.fault.is_some()
            || self.dac.is_some()
            || self.stop_unconfirmed
        {
            return false;
        }
        self.revoke();
        if binding != self.binding || !cycle.iter().any(|p| !p.blanked) {
            return false;
        }
        let mut test = VirtualDac::new(Duration::ZERO, MAX_AGE, 30_000, 30, masks.clone());
        if test
            .submit_cycle(
                Duration::ZERO,
                Publication {
                    published_at: Duration::ZERO,
                    deadline: MAX_AGE,
                    source: cycle,
                },
            )
            .is_none()
        {
            self.inhibit(
                test.poll(Duration::ZERO)
                    .map_or(Fault::InvalidPublication, |reason| {
                        Fault::Scan(format!("{reason:?}"))
                    }),
            );
            return false;
        }
        self.masks = Some(masks);
        true
    }

    /// Issue a new data session only after a separate local confirmation.
    pub fn arm(&mut self, now: Duration, session: Session, client: Client) -> bool {
        if !self.authorized(session, client)
            || self.fault.is_some()
            || self.dac.is_some()
            || now < self.clock
        {
            return false;
        }
        let Some(masks) = self.masks.clone() else {
            return false;
        };
        self.clock = now;
        self.session = new_session();
        self.last = None;
        self.dac = Some(VirtualDac::new(now, MAX_AGE, 30_000, 30, masks));
        true
    }

    /// Advance both independent watchdogs. A late acknowledgement cannot clear expiry.
    pub fn poll(&mut self, now: Duration) {
        if now < self.clock {
            self.inhibit(Fault::ClockRegression);
            return;
        }
        self.clock = now;
        if self.sent.is_some_and(|r| now >= r.deadline) {
            self.stop_unconfirmed = true;
            self.inhibit(Fault::AcknowledgementTimeout);
        } else if let Some(reason) = self.dac.as_mut().and_then(|dac| dac.poll(now)) {
            let fault = Fault::Scan(format!("{reason:?}"));
            self.inhibit(fault);
        }
    }

    /// Reject delayed generations and duplicate sequences without renewing freshness.
    /// A second pending cycle saturates the DAC and cancels both reservations.
    pub fn submit(&mut self, now: Duration, ticket: Ticket, frame: Publication<'_>) -> bool {
        self.poll(now);
        if ticket.session != self.session
            || self.last.is_some_and(|(seq, _)| ticket.sequence <= seq)
        {
            return false;
        }
        let Some(dac) = self.dac.as_mut() else {
            return false;
        };
        let source = frame.published_at;
        let deadline = frame.deadline;
        let Some(scan) = dac.submit_cycle(now, frame) else {
            self.poll(now);
            if self.dac.is_some() {
                self.inhibit(Fault::InvalidPublication);
            }
            return false;
        };
        self.last = Some((ticket.sequence, source));
        self.pending = (scan.required > 0).then_some(Reservation {
            ticket,
            points: scan.required,
            deadline,
        });
        true
    }

    /// Simulate one complete write. The next cycle waits for a matching receipt.
    pub fn dispatch(&mut self, now: Duration) -> Option<(Ticket, Vec<Sample>)> {
        self.poll(now);
        if self.sent.is_some() {
            return None;
        }
        let mut reservation = self.pending?;
        let points = self.dac.as_mut()?.play(now);
        if points.is_empty() {
            return None;
        }
        reservation.deadline = reservation.deadline.min(now.saturating_add(ACK_TIMEOUT));
        self.pending = None;
        self.sent = Some(reservation);
        Some((reservation.ticket, points))
    }

    /// Ignore duplicate or superseded feedback without touching the outstanding write.
    pub fn acknowledge(&mut self, now: Duration, ticket: Ticket) -> bool {
        self.poll(now);
        if self.sent.is_some_and(|r| r.ticket == ticket) {
            self.sent = None;
            return true;
        }
        false
    }
}

/// Check a synchronized set before dispatch. Keep independent streams outside this set.
pub fn poll_group(now: Duration, members: &mut [VirtualTransport]) -> bool {
    let mut devices = std::collections::HashSet::new();
    let mut duplicate = false;
    for member in &mut *members {
        member.poll(now);
        duplicate |= !devices.insert(member.binding.device);
    }
    if !duplicate
        && members.first().is_some_and(|first| {
            members.iter().all(|m| {
                m.dac.is_some()
                    && m.host == first.host
                    && m.epoch == first.epoch
                    && m.binding.show == first.binding.show
            })
        })
    {
        return true;
    }
    for member in members {
        if member.dac.is_some() {
            member.inhibit(if duplicate {
                Fault::DuplicateClaim
            } else {
                Fault::GroupLost
            });
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ReferencePattern, optimizer::optimize};

    const LOCAL: Client = Client::Local {
        host: 1,
        confirmed: true,
    };

    /// Express every injected event on the same monotonic millisecond scale.
    fn ms(t: u64) -> Duration {
        Duration::from_millis(t)
    }

    /// Build final sampled coordinates, including blanked start and return.
    fn cycle() -> Vec<Sample> {
        optimize(&ReferencePattern::Fan.scan(1000).unwrap(), 30_000, 30)
            .unwrap()
            .samples
    }

    /// Use the current session for fresh work and retain old tickets for replay tests.
    fn ticket(sink: &VirtualTransport, sequence: u64) -> Ticket {
        Ticket {
            session: sink.status().session,
            sequence,
        }
    }

    /// Construct the producer's lifetime independently of delivery time.
    fn frame(source: &[Sample], t: u64) -> Publication<'_> {
        Publication {
            published_at: ms(t),
            deadline: ms(t + 500),
            source,
        }
    }

    /// Acquire an exclusive simulated claim and check the exact configured binding.
    fn verified(device: u64) -> VirtualTransport {
        let binding = Binding {
            projector: device,
            device,
            calibration: 1,
            show: 1,
        };
        let mut sink = VirtualTransport::new(binding);
        assert!(!sink.arm(ms(0), sink.session, LOCAL));
        assert!(sink.promote(1, 1, true));
        assert!(!sink.arm(ms(0), sink.session, LOCAL));
        assert!(sink.verify(sink.session, binding, vec![], &cycle()));
        sink
    }

    /// Fill both slots without acknowledging the first dispatched write.
    fn saturated(device: u64) -> VirtualTransport {
        let mut sink = verified(device);
        assert!(sink.arm(ms(0), sink.session, LOCAL));
        let points = cycle();
        let first = ticket(&sink, 1);
        assert!(sink.submit(ms(1), first, frame(&points, 1)));
        assert_eq!(sink.dispatch(ms(1)), Some((first, points.clone())));
        assert!(sink.submit(ms(2), ticket(&sink, 2), frame(&points, 2)));
        assert_eq!(sink.status().pending_points, points.len());
        assert_eq!(sink.status().unacknowledged_points, points.len());
        sink
    }

    /// Authenticated controls can stop a full stream. Clearing never implies arming.
    #[test]
    fn client_policy_and_preemptive_blackout() {
        let mut sink = verified(1);
        let denied = [
            Client::Phone,
            Client::Web,
            Client::RemoteApi,
            Client::Midi,
            Client::Osc,
            Client::Agent,
            Client::Macro,
            Client::Schedule,
            Client::Anonymous,
            Client::Local {
                host: 2,
                confirmed: true,
            },
            Client::Local {
                host: 1,
                confirmed: false,
            },
        ];
        for client in denied {
            assert!(!sink.arm(ms(0), sink.session, client));
        }
        let mut group = [saturated(1), saturated(2)];
        assert!(poll_group(ms(2), &mut group));
        for sink in &mut group {
            assert!(!sink.blackout(Client::Anonymous));
            let old = ticket(sink, 1);
            assert!(sink.blackout(Client::Phone));
            assert_eq!(sink.status().fault, Some(&Fault::Blackout));
            assert_eq!(
                sink.status().pending_points + sink.status().unacknowledged_points,
                0
            );
            for client in denied {
                assert!(!sink.clear(sink.session, client));
            }
            assert!(!sink.clear(old.session, LOCAL));
            let clear = sink.session;
            assert!(sink.clear(clear, LOCAL));
            assert!(!sink.status().armed);
            assert!(sink.verify(sink.session, sink.binding, vec![], &cycle()));
            assert!(!sink.arm(ms(3), clear, LOCAL));
            assert!(sink.arm(ms(3), sink.session, LOCAL));
            assert!(!sink.acknowledge(ms(4), old));
            assert!(sink.dispatch(ms(4)).is_none());
        }
    }

    /// Failover revokes the old host. A partition cannot be resolved by increasing a term alone.
    #[test]
    fn takeover_preserves_blackout_and_requires_fencing() {
        let backup = Client::Local {
            host: 2,
            confirmed: true,
        };
        for blackout in [false, true] {
            let mut sink = saturated(1);
            let stale = ticket(&sink, 1);
            if blackout {
                sink.blackout(LOCAL);
            }
            assert!(sink.promote(2, 2, true));
            assert!(!sink.promote(1, 1, true));
            assert!(!sink.status().armed);
            if blackout {
                assert_eq!(sink.status().fault, Some(&Fault::Blackout));
                assert!(!sink.clear(sink.session, LOCAL));
                assert!(sink.clear(sink.session, backup));
            }
            assert!(sink.verify(sink.session, sink.binding, vec![], &cycle()));
            assert!(!sink.arm(ms(3), sink.session, LOCAL));
            assert!(sink.arm(ms(3), sink.session, backup));
            assert!(!sink.submit(ms(4), stale, frame(&cycle(), 4)));
            assert!(!sink.promote(3, 3, false));
            assert_eq!(sink.status().host, None);
            assert!(!sink.clear(sink.session, backup));
            assert!(sink.promote(2, 4, true));
            assert!(!sink.clear(sink.session, backup));
            assert!(sink.confirm_stop(sink.session));
            assert!(sink.clear(sink.session, backup));
            assert!(!sink.status().armed);
        }
    }

    /// Old acknowledgements, cycles and operator confirmations cannot cross a replacement.
    #[test]
    fn context_changes_discard_both_slots() {
        for event in ["show", "device", "calibration", "worker", "link"] {
            let mut sink = saturated(1);
            let stale = ticket(&sink, 1);
            let mut binding = sink.binding;
            match event {
                "show" => binding.show += 1,
                "device" => binding.device += 1,
                "calibration" => binding.calibration += 1,
                "worker" => (),
                "link" => {
                    sink.set_connected(false);
                    assert!(sink.status().stop_unconfirmed);
                    sink.set_connected(true);
                    assert!(!sink.clear(sink.session, LOCAL));
                    assert!(!sink.confirm_stop(stale.session));
                    assert!(sink.confirm_stop(sink.session));
                    assert!(sink.clear(sink.session, LOCAL));
                }
                _ => unreachable!(),
            }
            if event != "link" {
                sink.replace(binding);
            }
            assert!(!sink.status().armed);
            assert!(!sink.verify(stale.session, binding, vec![], &cycle()));
            assert!(sink.verify(sink.session, binding, vec![], &cycle()));
            assert!(!sink.arm(ms(3), stale.session, LOCAL));
            assert!(sink.arm(ms(3), sink.session, LOCAL));
            assert!(sink.dispatch(ms(4)).is_none());
            let current = ticket(&sink, 1);
            assert!(!sink.submit(ms(4), stale, frame(&cycle(), 4)));
            assert!(sink.submit(ms(4), current, frame(&cycle(), 4)));
            assert_eq!(sink.dispatch(ms(4)).unwrap().0, current);
            assert!(!sink.acknowledge(ms(5), stale));
            assert!(sink.acknowledge(ms(6), current));
        }
    }

    /// Inject producer expiry, delayed receipts, queue overflow and delayed consumption separately.
    #[test]
    fn independent_deadlines_and_backpressure() {
        let mut late = saturated(1);
        assert!(late.dispatch(ms(50)).is_none());
        assert!(!late.acknowledge(ms(51), ticket(&late, 1)));
        assert_eq!(late.status().fault, Some(&Fault::AcknowledgementTimeout));
        assert!(late.status().stop_unconfirmed);
        let mut full = saturated(1);
        assert!(!full.submit(ms(3), ticket(&full, 3), frame(&cycle(), 3)));
        assert_eq!(full.status().fault, Some(&Fault::Scan("QueueFull".into())));
        let mut stale = saturated(1);
        assert!(stale.acknowledge(ms(3), ticket(&stale, 1)));
        let (second, _) = stale.dispatch(ms(10)).unwrap();
        assert!(stale.acknowledge(ms(11), second));
        assert!(!stale.submit(ms(490), second, frame(&cycle(), 490)));
        assert!(!stale.submit(ms(502), ticket(&stale, 3), frame(&cycle(), 502)));
        assert_eq!(stale.status().fault, Some(&Fault::Scan("Stale".into())));
        let mut slow = saturated(1);
        assert!(slow.acknowledge(ms(3), ticket(&slow, 1)));
        assert!(slow.dispatch(ms(499)).is_none());
        assert_eq!(slow.status().fault, Some(&Fault::Scan("Deadline".into())));
    }

    /// Invalid motion cancels preceding queued work, even before a consumer sees the fault.
    #[test]
    fn malformed_motion_and_dwell_cancel_pending_cycles() {
        let mut bad = cycle();
        bad[2].position[0] = f32::NAN;
        let mut repeated = cycle();
        repeated.splice(2..2, [repeated[1]; 2]);
        let mut stationary = cycle();
        stationary.truncate(2);
        stationary.push(stationary[0]);
        for points in [bad, repeated, stationary] {
            let mut sink = saturated(1);
            assert!(!sink.submit(ms(3), ticket(&sink, 3), frame(&points, 3)));
            assert!(
                matches!(sink.status().fault, Some(Fault::Scan(reason)) if reason.contains("Motion") || reason.contains("Mapping"))
            );
            assert!(sink.dispatch(ms(4)).is_none());
        }
    }

    /// A fault propagates only inside its synchronized group. Duplicate simulated claims fail closed.
    #[test]
    fn dependent_projectors_stop_together() {
        let mut independent = saturated(3);
        let mut group = [saturated(1), saturated(2)];
        let previous = group[0].session;
        group[0].report_scanner(previous, false);
        assert!(!poll_group(ms(3), &mut group));
        assert_eq!(group[0].status().fault, Some(&Fault::Scanner));
        assert_eq!(group[1].status().fault, Some(&Fault::GroupLost));
        group[0].report_scanner(previous, true);
        assert!(!group[0].clear(group[0].session, LOCAL));
        group[0].report_scanner(group[0].session, true);
        assert!(group[0].clear(group[0].session, LOCAL));
        assert!(independent.acknowledge(ms(3), ticket(&independent, 1)));
        assert!(independent.dispatch(ms(10)).is_some());
        let mut duplicate = [saturated(1), saturated(1)];
        assert!(!poll_group(ms(3), &mut duplicate));
        assert!(
            duplicate
                .iter()
                .all(|s| s.status().fault == Some(&Fault::DuplicateClaim))
        );
    }
}
