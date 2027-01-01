// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Opt-in native output rehearsal. Device traffic is restricted to passive
//! discovery. This service cannot acquire physical authority or send points.

pub mod cancellation;
mod inventory;
mod queue;
mod scan;

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use bevy_ecs::prelude::Resource;
use inventory::Inventory;
use nightfall_laser_model::LaserLibrary;
use queue::{Cycle, MAX_AGE, Queue};

type Controls = BTreeMap<String, BTreeMap<String, f64>>;

/// Complete source snapshot. The worker never combines controls with a different library.
struct Snapshot {
    at: Instant,
    seq: u32,
    library: Arc<LaserLibrary>,
    projectors: Controls,
}

/// Projector-local dry-run result. No variant represents an armed projector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// No simulated playback is possible.
    Inhibited(&'static str),
    /// The desk requested no illuminated geometry.
    Dark,
    /// A complete cycle was serialized and discarded in memory.
    Rehearsed { points: usize, bytes: usize },
}

/// Host telemetry excludes network addresses and device IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub calibration_revision: u64,
    pub sequence: Option<u32>,
    pub state: State,
}

#[derive(Default)]
struct Shared {
    latest: Mutex<Option<Snapshot>>,
    reports: Mutex<BTreeMap<String, Report>>,
    blackout: AtomicBool,
    shutdown: AtomicBool,
}

struct Worker {
    shared: Arc<Shared>,
    epoch: Mutex<Option<u64>>,
    wake: SyncSender<()>,
    thread: Option<JoinHandle<()>>,
}

/// Native resource with no worker or sockets unless an installation is explicitly configured.
#[derive(Clone, Default, Resource)]
pub struct LaserOutput(Option<Arc<Worker>>);

impl LaserOutput {
    /// Read private configuration only on a native host with network input enabled.
    pub fn from_environment() -> Self {
        let Some(path) = std::env::var_os("NIGHTFALL_LASER_INVENTORY") else {
            return Self(None);
        };
        match Inventory::load(Path::new(&path)).and_then(Self::start) {
            Ok(output) => output,
            Err(reason) => {
                tracing::error!(%reason,"Laser rehearsal unavailable");
                Self(None)
            }
        }
    }

    /// Fence this process on a role change, even across replacement show worlds.
    pub fn observe_role(&self, following: bool, epoch: u64) {
        if let Some(worker) = &self.0 {
            let mut initial = worker.epoch.lock().expect("laser role");
            if following || *initial.get_or_insert(epoch) != epoch {
                self.blackout();
            }
        }
    }

    /// Run discovery, scan preparation and expiry outside the render schedule.
    fn start(mut inventory: Inventory) -> Result<Self, String> {
        let shared = Arc::new(Shared::default());
        let state = Arc::clone(&shared);
        let (wake, rx) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("laser-rehearsal".into())
            .spawn(move || {
                let mut engine = Engine::default();
                while !state.shutdown.load(Ordering::Acquire) {
                    inventory.poll();
                    let next = state.latest.lock().expect("laser mailbox").take();
                    engine.tick(&inventory, &state, next);
                    if matches!(
                        rx.recv_timeout(Duration::from_millis(20)),
                        Err(RecvTimeoutError::Disconnected)
                    ) {
                        break;
                    }
                }
            })
            .map_err(|_| "Cannot start laser rehearsal".to_string())?;
        Ok(Self(Some(Arc::new(Worker {
            shared,
            epoch: Mutex::default(),
            wake,
            thread: Some(thread),
        }))))
    }

    /// Replace pending work atomically. The mutex protects just the slot, never processing.
    pub(super) fn publish(
        &self,
        at: Instant,
        seq: u32,
        library: Arc<LaserLibrary>,
        projectors: Controls,
    ) {
        if let Some(worker) = &self.0 {
            let old = worker
                .shared
                .latest
                .lock()
                .expect("laser mailbox")
                .replace(Snapshot {
                    at,
                    seq,
                    library,
                    projectors,
                });
            drop(old);
            let _ = worker.wake.try_send(());
        }
    }

    /// Latch a host blackout for the lifetime of this rehearsal, bypassing the mailbox.
    pub fn blackout(&self) {
        if let Some(worker) = &self.0 {
            worker.shared.blackout.store(true, Ordering::Release);
            let _ = worker.wake.try_send(());
        }
    }

    /// An absent or exited worker must never leave a healthy-looking cached status.
    pub fn reports(&self) -> Option<BTreeMap<String, Report>> {
        let worker = self.0.as_ref()?;
        if worker.thread.as_ref()?.is_finished() {
            return None;
        }
        let mut result = worker.shared.reports.lock().ok()?.clone();
        if worker.shared.blackout.load(Ordering::Acquire) {
            for report in result.values_mut() {
                report.state = State::Inhibited("host blackout");
            }
        }
        Some(result)
    }
}

impl Drop for Worker {
    /// Revoke outstanding work and release the passive listener when the host exits.
    fn drop(&mut self) {
        self.shared.blackout.store(true, Ordering::Release);
        self.shared.shutdown.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
        if self
            .thread
            .take()
            .is_some_and(|thread| thread.join().is_err())
        {
            tracing::error!("Laser rehearsal worker failed");
        }
    }
}

#[derive(Default)]
struct Engine {
    origin: Option<Instant>,
    current: Option<Snapshot>,
    queues: BTreeMap<String, Queue>,
    stale: bool,
    valid: bool,
}

impl Engine {
    /// Prepare one route without blocking the publisher. A skipped update leaves its
    /// previous reservation intact. An invalid or dark update cancels the simulated tail.
    fn route(
        &mut self,
        uid: &str,
        inventory: &Inventory,
        shared: &Shared,
        changed: bool,
    ) -> Result<Option<State>, &'static str> {
        if shared.blackout.load(Ordering::Acquire) {
            return Err("host blackout");
        }
        if self.stale {
            return Err("stale publication");
        }
        let snapshot = self.current.as_ref().ok_or("awaiting publication")?;
        if !self.valid {
            return Err("invalid layer library");
        }
        let controls = snapshot.projectors.get(uid).ok_or("fixture absent")?;
        let masks = inventory.check(uid)?;
        if !changed {
            return Ok(None);
        }
        let points = scan::build(uid, controls, &snapshot.library)?;
        if points.is_empty() {
            return Ok(Some(State::Dark));
        }
        let origin = *self.origin.get_or_insert(snapshot.at);
        let source = snapshot.at.duration_since(origin);
        let cycle = Cycle::prepare(source, &points, masks)?;
        let queue = self.queues.entry(uid.to_owned()).or_default();
        if queue.busy(origin.elapsed()) {
            return Ok(None);
        }
        let packet = queue.encode(&cycle)?;
        inventory.check(uid)?;
        let capacity = inventory.capacity(uid);
        let pending = shared.latest.lock().expect("laser mailbox");
        if shared.blackout.load(Ordering::Acquire) {
            return Err("host blackout");
        }
        if pending.is_some() {
            return Ok(None);
        }
        let (points, bytes) = queue.accept(&packet, source, origin.elapsed(), capacity)?;
        drop(pending);
        Ok(Some(State::Rehearsed { points, bytes }))
    }

    /// Check for missed deadlines even when a new publication arrives after a pause.
    fn tick(&mut self, inventory: &Inventory, shared: &Shared, next: Option<Snapshot>) {
        let now = Instant::now();
        let changed = next.is_some();
        if let Some(old) = &self.current {
            self.stale |= now.saturating_duration_since(old.at) >= MAX_AGE
                || next.as_ref().is_some_and(|s| s.at <= old.at);
        }
        if let Some(snapshot) = next {
            self.stale |= snapshot.at > now || now.duration_since(snapshot.at) >= MAX_AGE;
            if self
                .current
                .as_ref()
                .is_none_or(|s| !Arc::ptr_eq(&s.library, &snapshot.library))
            {
                self.valid = snapshot.library.validate().is_ok();
            }
            self.current = Some(snapshot);
        }
        let mut updates = BTreeMap::new();
        for uid in inventory.fixtures() {
            let result = self.route(uid, inventory, shared, changed);
            let state = match result {
                Ok(None) => continue,
                Ok(Some(state)) => state,
                Err(reason) => State::Inhibited(reason),
            };
            if !matches!(state, State::Rehearsed { .. }) {
                self.queues.remove(uid);
            }
            updates.insert(
                uid.to_owned(),
                Report {
                    calibration_revision: inventory
                        .calibration_revision(uid)
                        .expect("configured fixture"),
                    sequence: self.current.as_ref().map(|s| s.seq),
                    state,
                },
            );
        }
        let mut reports = shared.reports.lock().expect("laser reports");
        for (uid, report) in updates {
            if reports.get(&uid).is_none_or(|previous| {
                std::mem::discriminant(&previous.state) != std::mem::discriminant(&report.state)
                    || matches!(report.state, State::Inhibited(_)) && previous.state != report.state
            }) {
                tracing::info!(fixture=%uid,?report,"Laser rehearsal status");
            }
            reports.insert(uid, report);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UID: &str = "11111111111111111111111111111111";

    /// Build a complete procedural wave as published by the fixture compositor.
    fn controls(intensity: f64) -> Controls {
        let channels = [
            ("Intensity", intensity),
            ("Red", 1.),
            ("Green", 0.5),
            ("Blue", 0.),
            ("Zoom", 1.),
            ("ScanX", 0.5),
            ("ScanY", 0.5),
            ("ScanRotation", 0.),
            ("Pattern", 0.4),
            ("LayerMode", 0.),
        ];
        BTreeMap::from([(
            UID.to_owned(),
            channels
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
        )])
    }

    /// Wait only for the requested sequence, failing on worker exit or a stuck mailbox.
    fn report(output: &LaserOutput, seq: u32) -> State {
        let end = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(report) = output.reports().unwrap().get(UID)
                && report.sequence == Some(seq)
            {
                return report.state.clone();
            }
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Exercise the actual worker, inventory, compositor controls and protocol encoder.
    #[test]
    fn worker_follows_controls_and_blackout_latches() {
        let output = LaserOutput::start(Inventory::simulated(&[UID])).unwrap();
        let library = Arc::new(LaserLibrary::default());
        output.publish(Instant::now(), 1, library.clone(), controls(1.));
        let first = report(&output, 1);
        assert!(
            matches!(first,State::Rehearsed{points,bytes} if bytes==points*18+3),
            "{first:?}"
        );
        output.publish(Instant::now(), 2, library.clone(), controls(0.));
        assert_eq!(report(&output, 2), State::Dark);
        output.publish(Instant::now(), 3, library.clone(), Controls::new());
        assert_eq!(report(&output, 3), State::Inhibited("fixture absent"));
        output.blackout();
        output.publish(Instant::now(), 4, library, controls(1.));
        assert_eq!(report(&output, 4), State::Inhibited("host blackout"));
    }

    /// Both a following host and an epoch change revoke all clones across a world swap.
    #[test]
    fn role_changes_latch_across_worlds() {
        for (following, epoch) in [(true, 2), (false, 3)] {
            let old = LaserOutput::start(Inventory::simulated(&[UID])).unwrap();
            old.observe_role(false, 2);
            let new = old.clone();
            drop(old);
            new.observe_role(following, epoch);
            new.observe_role(false, 2);
            new.publish(Instant::now(), 1, Arc::default(), controls(1.));
            assert_eq!(report(&new, 1), State::Inhibited("host blackout"));
        }
    }

    /// Independent routes share the clock and host latch, but never each other's scans.
    #[test]
    fn paired_routes_are_isolated_until_group_blackout() {
        const RIGHT: &str = "22222222222222222222222222222222";
        let output = LaserOutput::start(Inventory::simulated(&[UID, RIGHT])).unwrap();
        let mut pair = controls(1.);
        pair.insert(RIGHT.to_string(), pair[UID].clone());
        pair.get_mut(RIGHT).unwrap().remove("ScanX");
        output.publish(Instant::now(), 1, Arc::default(), pair.clone());
        assert!(matches!(report(&output, 1), State::Rehearsed { .. }));
        assert!(matches!(
            output.reports().unwrap()[RIGHT].state,
            State::Inhibited(_)
        ));
        pair.get_mut(RIGHT).unwrap().insert("ScanX".into(), 0.5);
        output.publish(Instant::now(), 2, Arc::default(), pair);
        report(&output, 2);
        assert!(
            output
                .reports()
                .unwrap()
                .values()
                .all(|r| matches!(r.state, State::Rehearsed { .. }))
        );
        output.blackout();
        assert!(
            output
                .reports()
                .unwrap()
                .values()
                .all(|r| r.state == State::Inhibited("host blackout"))
        );
    }

    /// A fresh snapshot after an engine stall cannot implicitly release the fault.
    #[test]
    fn worker_detects_gap_between_publications() {
        let inventory = Inventory::simulated(&[UID]);
        let shared = Shared::default();
        let mut worker = Engine::default();
        let library = Arc::new(LaserLibrary::default());
        for (seq, at) in [(1, Instant::now() - MAX_AGE), (2, Instant::now())] {
            worker.tick(
                &inventory,
                &shared,
                Some(Snapshot {
                    at,
                    seq,
                    library: library.clone(),
                    projectors: controls(1.),
                }),
            );
            assert!(matches!(
                shared.reports.lock().unwrap()[UID].state,
                State::Inhibited(_)
            ));
        }
        assert!(worker.stale);
    }
}
