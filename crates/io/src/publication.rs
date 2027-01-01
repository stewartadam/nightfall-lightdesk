// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! A process worker can outlive many shows. Only the committed world may feed it.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

/// One tick's snapshot. Check ownership again before each send, outside the mailbox lock.
#[derive(Clone)]
pub struct OutputBatch<T> {
    live: Arc<AtomicBool>,
    /// Frames for this tick, shared without copying channel data.
    pub frames: Arc<Vec<T>>,
}

impl<T> OutputBatch<T> {
    /// A cutover revokes even a batch the worker has already taken.
    pub fn is_live(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }
}

/// A world-specific handle to the network worker's latest batch.
#[derive(Clone)]
pub struct OutputPublisher<T> {
    owner: Arc<AtomicBool>,
    current: Arc<Mutex<OutputBatch<T>>>,
}

impl<T> Default for OutputPublisher<T> {
    /// Standalone services start with an empty batch and no pending handoff.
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
    /// Allocate a publisher without disturbing a running show.
    pub fn for_world(&self) -> Self {
        Self {
            owner: Arc::new(AtomicBool::new(false)),
            current: self.current.clone(),
        }
    }

    /// Transfer the mailbox even when closing a show skips all future renders.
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

    /// Reject writes from candidates and retired worlds under the same lock as transfer.
    pub fn publish(&self, frames: Vec<T>) {
        let mut batch = self.current.lock().unwrap();
        if Arc::ptr_eq(&batch.live, &self.owner) {
            batch.frames = Arc::new(frames);
        }
    }

    /// Discard queued data before starting a worker on a different binding.
    pub fn clear(&self) {
        self.current.lock().unwrap().frames = Arc::default();
    }

    /// Take a snapshot without holding the lock during socket I/O.
    pub fn latest(&self) -> OutputBatch<T> {
        self.current.lock().unwrap().clone()
    }
}

/// A worker paused after snapshotting and a late producer both lose access at close.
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
