// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Pushes snapshots to the dashboard page over Server-Sent Events, only when
//! the state changes. While a page is connected the dashboard checks every
//! second, so a service started or stopped outside the dashboard shows up
//! within about a second. With no page connected it doesn't check at all.

use std::convert::Infallible;
use std::future::Future;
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
        let retry =
            futures_util::stream::once(async { Event::default().retry(Duration::from_secs(2)) });
        let snapshots = self.snapshots().map(|json| snapshot_event(&json));
        Sse::new(retry.chain(snapshots).map(Ok)).keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(25))
                .text("keep-alive"),
        )
    }

    /// Returns one page's snapshot JSON: the latest snapshot, when one was
    /// sent, then every changed one. Subscribing wakes the check loop.
    fn snapshots(&self) -> impl Stream<Item = Arc<str>> + use<> {
        let updates = BroadcastStream::new(self.frames.subscribe());
        let latest = self
            .last
            .lock()
            .unwrap()
            .as_ref()
            .map(|sent| Arc::clone(&sent.json));
        self.wake.notify_one();
        futures_util::stream::iter(latest)
            .chain(updates.filter_map(|frame| async move { frame.ok() }))
    }

    /// Runs the check loop for the life of the dashboard: idle while no page is
    /// connected, otherwise collecting every second and soon after each change.
    pub async fn run(self: Arc<Self>, dashboard: Arc<Dashboard>) {
        self.run_with(move || {
            let dashboard = Arc::clone(&dashboard);
            async move { dashboard.snapshot().await.map(|snapshot| frame(&snapshot)) }
        })
        .await;
    }

    /// Runs the check loop over `collect`, which returns a snapshot's state key
    /// (compared to skip unchanged snapshots) and its JSON.
    async fn run_with<F, Fut>(self: Arc<Self>, collect: F)
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<(String, String), String>>,
    {
        loop {
            if self.frames.receiver_count() == 0 {
                *self.last.lock().unwrap() = None;
                self.wake.notified().await;
                continue;
            }
            match collect().await {
                Ok((key, json)) => self.publish(key, json),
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

    /// Sends a snapshot to every page unless its state key matches the last one sent.
    fn publish(&self, key: String, json: String) {
        let mut last = self.last.lock().unwrap();
        if last.as_ref().is_some_and(|sent| sent.key == key) {
            return;
        }
        let json: Arc<str> = json.into();
        *last = Some(Sent {
            key,
            json: Arc::clone(&json),
        });
        let _ = self.frames.send(json);
    }
}

/// Returns a snapshot's state key, its worktrees without the timestamp, and its JSON.
fn frame(snapshot: &Snapshot) -> (String, String) {
    (
        serde_json::to_string(&snapshot.worktrees).unwrap_or_default(),
        serde_json::to_string(snapshot).unwrap_or_default(),
    )
}

/// Wraps snapshot JSON in a `snapshot` event.
fn snapshot_event(json: &str) -> Event {
    Event::default().event("snapshot").data(json)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::Value;

    use super::*;

    /// A stream over a fake state whose snapshots carry a changing timestamp,
    /// counting how often the state is collected.
    struct Fixture {
        stream: Arc<StateStream>,
        value: Arc<Mutex<u32>>,
        collections: Arc<AtomicUsize>,
    }

    impl Fixture {
        /// Starts the check loop over a state whose value starts at 1.
        fn start() -> Self {
            let stream = StateStream::new();
            let value = Arc::new(Mutex::new(1));
            let collections = Arc::new(AtomicUsize::new(0));
            let (state, count) = (Arc::clone(&value), Arc::clone(&collections));
            tokio::spawn(Arc::clone(&stream).run_with(move || {
                let checked = count.fetch_add(1, Ordering::SeqCst);
                let value = *state.lock().unwrap();
                async move {
                    let key = value.to_string();
                    let json = serde_json::json!({ "generatedAt": checked, "value": value });
                    Ok((key, json.to_string()))
                }
            }));
            Self {
                stream,
                value,
                collections,
            }
        }

        /// Sets the value the next snapshot reports.
        fn set(&self, value: u32) {
            *self.value.lock().unwrap() = value;
        }

        /// How many times the state has been collected.
        fn collections(&self) -> usize {
            self.collections.load(Ordering::SeqCst)
        }
    }

    /// Returns the next snapshot's value, or `None` when none arrives within `wait`.
    async fn next_value(
        snapshots: &mut (impl Stream<Item = Arc<str>> + Unpin),
        wait: Duration,
    ) -> Option<u64> {
        let json = tokio::time::timeout(wait, snapshots.next()).await.ok()??;
        serde_json::from_str::<Value>(&json).unwrap()["value"].as_u64()
    }

    /// Checks that a page gets the current snapshot as soon as it connects.
    #[tokio::test(start_paused = true)]
    async fn sends_the_current_snapshot_on_connect() {
        let fixture = Fixture::start();
        let mut snapshots = Box::pin(fixture.stream.snapshots());
        assert_eq!(next_value(&mut snapshots, DEBOUNCE).await, Some(1));
    }

    /// Checks that only changed snapshots go out, ignoring the timestamp.
    #[tokio::test(start_paused = true)]
    async fn sends_only_changed_snapshots() {
        let fixture = Fixture::start();
        let mut snapshots = Box::pin(fixture.stream.snapshots());
        assert_eq!(next_value(&mut snapshots, DEBOUNCE).await, Some(1));

        assert_eq!(next_value(&mut snapshots, CHECK_INTERVAL * 3).await, None);
        assert!(fixture.collections() >= 3);

        fixture.set(2);
        assert_eq!(
            next_value(&mut snapshots, CHECK_INTERVAL * 2).await,
            Some(2)
        );
    }

    /// Checks that a burst of change notifications becomes one collection
    /// after the debounce, ahead of the next timed check.
    #[tokio::test(start_paused = true)]
    async fn coalesces_notifications() {
        let fixture = Fixture::start();
        let mut snapshots = Box::pin(fixture.stream.snapshots());
        next_value(&mut snapshots, DEBOUNCE).await;
        let before = fixture.collections();

        fixture.set(2);
        for _ in 0..5 {
            fixture.stream.notify();
        }
        assert_eq!(next_value(&mut snapshots, DEBOUNCE * 2).await, Some(2));
        assert_eq!(fixture.collections(), before + 1);
    }

    /// Checks that the loop stops collecting once the last page disconnects.
    #[tokio::test(start_paused = true)]
    async fn stops_checking_without_clients() {
        let fixture = Fixture::start();
        let mut snapshots = Box::pin(fixture.stream.snapshots());
        next_value(&mut snapshots, DEBOUNCE).await;
        drop(snapshots);
        tokio::time::sleep(CHECK_INTERVAL * 2).await;
        let idle = fixture.collections();

        tokio::time::sleep(CHECK_INTERVAL * 10).await;
        assert_eq!(fixture.collections(), idle);
    }

    /// Checks that a page reconnecting after every page left gets the state
    /// again, even though it hasn't changed since the last snapshot sent.
    #[tokio::test(start_paused = true)]
    async fn catches_up_a_reconnecting_client() {
        let fixture = Fixture::start();
        let mut first = Box::pin(fixture.stream.snapshots());
        assert_eq!(next_value(&mut first, DEBOUNCE).await, Some(1));
        drop(first);
        tokio::time::sleep(CHECK_INTERVAL * 2).await;

        let mut again = Box::pin(fixture.stream.snapshots());
        assert_eq!(next_value(&mut again, CHECK_INTERVAL).await, Some(1));
    }

    /// Checks that a second page starts from the newest snapshot without
    /// waiting for a check.
    #[tokio::test(start_paused = true)]
    async fn primes_a_second_client_from_the_newest_snapshot() {
        let fixture = Fixture::start();
        let mut first = Box::pin(fixture.stream.snapshots());
        next_value(&mut first, DEBOUNCE).await;
        fixture.set(2);
        assert_eq!(next_value(&mut first, CHECK_INTERVAL * 2).await, Some(2));

        let mut second = Box::pin(fixture.stream.snapshots());
        assert_eq!(next_value(&mut second, Duration::ZERO).await, Some(2));
    }
}
