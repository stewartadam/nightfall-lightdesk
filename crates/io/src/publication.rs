// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Keep the network output thread running across show changes. Only the open show can send it frames.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

/// The frames the output thread plans to send next. Check `is_live` before each send
/// because the operator may have closed the show since the thread picked them up.
#[derive(Clone)]
pub struct OutputBatch<T> {
    live: Arc<AtomicBool>,
    /// Frames for this tick, shared without copying channel data.
    pub frames: Arc<Vec<T>>,
}

impl<T> OutputBatch<T> {
    /// Return whether the show that supplied these frames still controls output.
    pub fn is_live(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }
}

/// Lets one world supply the frames the network output thread sends.
#[derive(Clone)]
pub struct OutputPublisher<T> {
    owner: Arc<AtomicBool>,
    current: Arc<Mutex<OutputBatch<T>>>,
}

impl<T> Default for OutputPublisher<T> {
    /// Let a standalone output thread accept frames immediately.
    fn default() -> Self {
        let owner = Arc::new(AtomicBool::new(true));
        Self {
            current: Arc::new(Mutex::new(OutputBatch {
                live: owner.clone(),
                frames: Arc::default(),
            })),
            owner,
        }
    }
}

impl<T: Clone> OutputPublisher<T> {
    /// Give a new world access to this output thread. It cannot send frames until `activate`.
    pub fn for_world(&self) -> Self {
        Self {
            owner: Arc::new(AtomicBool::new(false)),
            current: self.current.clone(),
        }
    }

    /// Give this world control of output and discard the previous show's frames.
    /// Otherwise the output thread could keep sending them after the show closes.
    pub fn activate(&self) {
        let mut batch = self.current.lock().unwrap();
        if Arc::ptr_eq(&batch.live, &self.owner) {
            return;
        }
        batch.live.store(false, Ordering::Release);
        self.owner.store(true, Ordering::Release);
        *batch = OutputBatch {
            live: self.owner.clone(),
            frames: Arc::default(),
        };
    }

    /// Replace the frames to send on the next tick only if this world controls output.
    pub fn publish(&self, frames: Vec<T>) {
        let mut batch = self.current.lock().unwrap();
        if Arc::ptr_eq(&batch.live, &self.owner) {
            batch.frames = Arc::new(frames);
        }
    }

    /// Discard the old frames before sending on another network interface.
    pub fn clear(&self) {
        self.current.lock().unwrap().frames = Arc::default();
    }

    /// Return the latest frames so the output thread can send them without blocking the next update.
    pub fn latest(&self) -> OutputBatch<T> {
        self.current.lock().unwrap().clone()
    }
}

/// Closing a show invalidates frames already picked up for sending and prevents the old world from sending more.
#[test]
fn close_revokes_copied_frames_and_rejects_late_publication() {
    let live = OutputPublisher::default();
    live.publish(vec![255]);
    let closed = live.for_world();
    closed.publish(vec![42]);
    let tick = live.latest();
    assert_eq!(*tick.frames, [255]);
    assert!(tick.is_live());
    closed.activate();
    assert!(!tick.is_live());
    live.publish(vec![128]);
    assert!(live.latest().frames.is_empty());
    let next = live.for_world();
    next.activate();
    next.publish(vec![3]);
    live.publish(vec![255]);
    assert_eq!(*live.latest().frames, [3]);
}
