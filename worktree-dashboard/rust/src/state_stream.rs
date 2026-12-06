// SPDX-License-Identifier: MPL-2.0

//! Pushes snapshots to the dashboard page over Server-Sent Events, only when
//! the state changes, and checks for changes made outside the dashboard on a
//! timer that runs only while a page is connected.

use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::{Stream, StreamExt as _};
use tokio::sync::{Notify, broadcast};
use tokio::time::Instant;
use tokio_stream::wrappers::BroadcastStream;

use crate::dashboard::{Dashboard, Snapshot};
use crate::services::Service;

/// Check interval while something is starting or just changed.
const FAST_INTERVAL: Duration = Duration::from_secs(1);
/// Check interval otherwise, to catch services started or stopped by hand.
const SLOW_INTERVAL: Duration = Duration::from_secs(10);
/// How long a change keeps checks fast.
const BOOST: Duration = Duration::from_secs(15);
/// Coalesces bursts of change notifications into one snapshot.
const DEBOUNCE: Duration = Duration::from_millis(100);

/// The last snapshot sent: its state key (without the timestamp) and its JSON.
struct Sent {
    key: String,
    json: Arc<str>,
}

/// Broadcasts snapshots to connected pages.
pub struct StateStream {
    frames: broadcast::Sender<Arc<str>>,
    last: Mutex<Option<Sent>>,
    wake: Notify,
    boost_until: Mutex<Instant>,
}

impl StateStream {
    /// Creates a stream with no clients.
    pub fn new() -> Arc<Self> {
        let (frames, _) = broadcast::channel(16);
        Arc::new(Self {
            frames,
            last: Mutex::new(None),
            wake: Notify::new(),
            boost_until: Mutex::new(Instant::now()),
        })
    }

    /// Reports that something changed: checks run fast for a while and a new
    /// snapshot goes out shortly if it differs.
    pub fn notify(&self) {
        *self.boost_until.lock().unwrap() = Instant::now() + BOOST;
        self.wake.notify_one();
    }

    /// Opens an event stream for one page: a retry hint, the latest snapshot,
    /// then every changed snapshot, with comment keep-alives in between.
    pub fn subscribe(&self) -> Sse<impl Stream<Item = Result<Event, Infallible>> + use<>> {
        let updates = BroadcastStream::new(self.frames.subscribe());
        let latest = self
            .last
            .lock()
            .unwrap()
            .as_ref()
            .map(|sent| Arc::clone(&sent.json));
        self.wake.notify_one();
        let first = futures_util::stream::iter(
            std::iter::once(Event::default().retry(Duration::from_secs(2)))
                .chain(latest.map(|json| snapshot_event(&json))),
        );
        let rest =
            updates.filter_map(|frame| async move { frame.ok().map(|json| snapshot_event(&json)) });
        Sse::new(first.chain(rest).map(Ok)).keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(25))
                .text("keep-alive"),
        )
    }

    /// Runs the check loop for the life of the dashboard: idle while no page is
    /// connected, otherwise collecting on change notifications and on the timer.
    pub async fn run(self: Arc<Self>, dashboard: Arc<Dashboard>) {
        loop {
            if self.frames.receiver_count() == 0 {
                *self.last.lock().unwrap() = None;
                self.wake.notified().await;
                continue;
            }
            let fast = match dashboard.snapshot().await {
                Ok(snapshot) => {
                    let fast = needs_fast_checks(&snapshot);
                    self.publish(&snapshot);
                    fast
                }
                Err(error) => {
                    tracing::error!("failed to refresh the dashboard event stream: {error}");
                    false
                }
            };
            let boosted = Instant::now() < *self.boost_until.lock().unwrap();
            let interval = if fast || boosted {
                FAST_INTERVAL
            } else {
                SLOW_INTERVAL
            };
            tokio::select! {
                () = tokio::time::sleep(interval) => {}
                () = self.wake.notified() => tokio::time::sleep(DEBOUNCE).await,
            }
        }
    }

    /// Sends a snapshot to every page unless its state matches the last one sent.
    fn publish(&self, snapshot: &Snapshot) {
        let key = serde_json::to_string(&snapshot.worktrees).unwrap_or_default();
        let mut last = self.last.lock().unwrap();
        if last.as_ref().is_some_and(|sent| sent.key == key) {
            return;
        }
        let json: Arc<str> = serde_json::to_string(snapshot).unwrap_or_default().into();
        *last = Some(Sent {
            key,
            json: Arc::clone(&json),
        });
        let _ = self.frames.send(json);
    }
}

/// Wraps snapshot JSON in a `snapshot` event.
fn snapshot_event(json: &str) -> Event {
    Event::default().event("snapshot").data(json)
}

/// Whether a managed port service runs but doesn't answer yet, i.e. is starting.
fn needs_fast_checks(snapshot: &Snapshot) -> bool {
    snapshot.worktrees.iter().any(|worktree| {
        Service::ALL
            .into_iter()
            .filter(|service| service.port_offset().is_some())
            .any(|service| {
                worktree.managed.get(service).running && !worktree.observed_live(service)
            })
    })
}
