// SPDX-License-Identifier: MPL-2.0

//! Pushes snapshots to the dashboard page over Server-Sent Events, only when
//! the state changes. While a page is connected the dashboard checks every
//! second, so a service started or stopped outside the dashboard shows up
//! within about a second. With no page connected it doesn't check at all.

use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::{Stream, StreamExt as _};
use tokio::sync::{Notify, broadcast};
use tokio_stream::wrappers::BroadcastStream;

use crate::dashboard::{Dashboard, Snapshot};

/// How often the state is checked while a page is connected. One check probes
/// every service port and scans the OS socket tables once, which takes a few
/// milliseconds, so it can run this often.
const CHECK_INTERVAL: Duration = Duration::from_secs(1);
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
}

impl StateStream {
    /// Creates a stream with no clients.
    pub fn new() -> Arc<Self> {
        let (frames, _) = broadcast::channel(16);
        Arc::new(Self {
            frames,
            last: Mutex::new(None),
            wake: Notify::new(),
        })
    }

    /// Reports that something changed, so a new snapshot goes out shortly
    /// instead of at the next timed check.
    pub fn notify(&self) {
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
    /// connected, otherwise collecting every second and soon after each change.
    pub async fn run(self: Arc<Self>, dashboard: Arc<Dashboard>) {
        loop {
            if self.frames.receiver_count() == 0 {
                *self.last.lock().unwrap() = None;
                self.wake.notified().await;
                continue;
            }
            match dashboard.snapshot().await {
                Ok(snapshot) => self.publish(&snapshot),
                Err(error) => {
                    tracing::error!("failed to refresh the dashboard event stream: {error}");
                }
            }
            tokio::select! {
                () = tokio::time::sleep(CHECK_INTERVAL) => {}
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
