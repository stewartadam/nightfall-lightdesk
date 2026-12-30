// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Standalone adapter for the existing blocking transport services. The managed output
//! lifecycle replaces this module, including the cancelled stops and the rebind signal.

use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bevy_ecs::prelude::*;
use nightfall_engine::prelude::*;

/// A cancelled worker must finish before either restoring output or completing a newer quit.
static CANCELLED: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Result of polling an attempt. Only Closed acknowledges successful teardown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputStatus {
    Stopping,
    Stalled,
    Closed,
    Failed,
    Superseded,
}

/// One set of stop operations, never shared between concurrent decisions.
pub struct OutputQuit {
    stops: Vec<JoinHandle<()>>,
    committed: Option<Instant>,
    result: Option<OutputStatus>,
}

/// Clears each transport's cached frames before saving and lets its own shutdown method
/// wait for the worker off the engine thread.
pub fn begin_output_shutdown() -> OutputQuit {
    let stops = vec![
        #[cfg(feature = "artnet")]
        std::thread::spawn(nightfall_output_artnet::withdraw_output()),
        #[cfg(feature = "sacn")]
        std::thread::spawn(nightfall_output_sacn::withdraw_output()),
        #[cfg(feature = "usb")]
        std::thread::spawn(nightfall_output_usb::withdraw_output()),
    ];
    OutputQuit::new(stops)
}

impl OutputQuit {
    /// Returns a completed fake for testing failures without panicking a transport thread.
    #[cfg(test)]
    pub(crate) fn failed() -> Self {
        Self {
            result: Some(OutputStatus::Failed),
            ..Self::new(Vec::new())
        }
    }

    /// Owns the background stops until the host decides how to finish this attempt.
    pub(crate) fn new(mut stops: Vec<JoinHandle<()>>) -> Self {
        stops.append(&mut CANCELLED.lock().unwrap());
        Self {
            stops,
            committed: None,
            result: None,
        }
    }

    /// Invalidates this handle. The next frame or quit inherits any unfinished work.
    pub fn cancel(&mut self) {
        if self.committed.is_none() {
            CANCELLED.lock().unwrap().append(&mut self.stops);
            self.result = Some(OutputStatus::Superseded);
        }
    }

    /// Polls without blocking the engine. A stalled stop may still finish on a later tick.
    pub(crate) fn commit(&mut self) -> OutputStatus {
        if let Some(result) = self.result {
            return result;
        }
        let start = self.committed.get_or_insert_with(Instant::now);
        if !self.stops.iter().all(JoinHandle::is_finished) {
            return if start.elapsed() >= Duration::from_secs(10) {
                OutputStatus::Stalled
            } else {
                OutputStatus::Stopping
            };
        }
        let mut result = OutputStatus::Closed;
        for stop in self.stops.drain(..) {
            if stop.join().is_err() {
                result = OutputStatus::Failed;
            }
        }
        self.result = Some(result);
        result
    }
}

/// Reopens publication before binding systems run, never from a background completion.
pub(crate) fn resume_after_cancel(mut phase: ResMut<FinalSave>) {
    if *phase != FinalSave::Cancelling {
        return;
    }
    let mut stops = CANCELLED.lock().unwrap();
    if stops.iter().all(JoinHandle::is_finished) {
        for stop in stops.drain(..) {
            stop.join()
                .expect("output shutdown failed during cancellation");
        }
        *phase = FinalSave::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slow stop must stay pending for as many ticks as necessary and only close on join.
    #[test]
    fn stalled_stop_can_finish_without_a_deadline() {
        let _guard = crate::process_config_lock().lock().unwrap();
        let (release, block) = std::sync::mpsc::channel();
        let mut quit = OutputQuit::new(vec![std::thread::spawn(move || {
            let _ = block.recv();
        })]);
        assert_eq!(quit.commit(), OutputStatus::Stopping);
        quit.committed = Some(Instant::now() - Duration::from_secs(60));
        for _ in 0..3 {
            assert_eq!(quit.commit(), OutputStatus::Stalled);
        }
        release.send(()).unwrap();
        while quit.commit() == OutputStatus::Stalled {
            std::thread::yield_now();
        }
        assert_eq!(quit.commit(), OutputStatus::Closed);
    }

    /// A stale reference never confirms shutdown, even after all stops finish.
    #[test]
    fn cancelled_handle_cannot_commit() {
        let _guard = crate::process_config_lock().lock().unwrap();
        let mut quit = OutputQuit::new(Vec::new());
        quit.cancel();
        assert_eq!(quit.commit(), OutputStatus::Superseded);
    }
}
