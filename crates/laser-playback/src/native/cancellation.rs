// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Independent interruption of host-side TCP I/O for native transport experiments.
//! A local shutdown can leave bytes queued in the network or device. It cannot
//! acknowledge a DAC stop or establish that a projector is dark.

use std::{
    io,
    net::{Shutdown, TcpStream},
    sync::mpsc,
    thread::{self, JoinHandle},
    time::Instant,
};

/// One supervisor per connection with a non-renewable deadline. The supervisor
/// owns a separate socket handle and never needs the blocked writer's lock.
/// Dropping it revokes the entire connection, including all outstanding clones.
#[must_use = "dropping the watchdog interrupts the connection"]
pub struct TcpWatchdog {
    cancel: Option<mpsc::Sender<()>>,
    worker: Option<JoinHandle<io::Result<()>>>,
}

impl TcpWatchdog {
    /// Start supervision before handing the socket to a worker. The deadline
    /// must already account for transport, queue and cancellation allowances.
    /// Fail closed if the connection cannot be supervised.
    pub fn new(stream: &TcpStream, deadline: Instant) -> io::Result<Self> {
        let start = || {
            if deadline <= Instant::now() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "expired TCP session",
                ));
            }
            let interrupt = stream.try_clone()?;
            let (cancel, requests) = mpsc::channel();
            let worker = thread::Builder::new()
                .name("laser-tcp-watchdog".into())
                .spawn(move || {
                    // Compute the remaining time here so scheduler delay cannot
                    // extend the original deadline. Sender loss also cancels.
                    let _ =
                        requests.recv_timeout(deadline.saturating_duration_since(Instant::now()));
                    interrupt.shutdown(Shutdown::Both)
                })?;
            Ok(Self {
                cancel: Some(cancel),
                worker: Some(worker),
            })
        };
        start().inspect_err(|_| {
            let _ = stream.shutdown(Shutdown::Both);
        })
    }

    /// Revoke this session immediately and report the operating system's
    /// shutdown result, including a fault that occurred at deadline expiry.
    pub fn cancel(mut self) -> io::Result<()> {
        self.interrupt()
    }

    /// Disconnect the sender before joining so explicit cancellation and drop
    /// never wait for the original deadline.
    fn interrupt(&mut self) -> io::Result<()> {
        drop(self.cancel.take());
        match self.worker.take() {
            Some(worker) => worker
                .join()
                .map_err(|_| io::Error::other("TCP watchdog panicked"))?,
            None => Ok(()),
        }
    }
}

impl Drop for TcpWatchdog {
    /// Retire abandoned sessions even if the owner unwinds without calling cancel.
    fn drop(&mut self) {
        let _ = self.interrupt();
    }
}
