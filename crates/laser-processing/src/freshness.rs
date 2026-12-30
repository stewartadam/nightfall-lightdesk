// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Virtual playback timing only. The host supplies timestamps from one monotonic clock.

use std::time::Duration;

/// Tracks the last accepted publication independently of scan generation.
/// Poll even when the producer is stalled. Only a new session clears expiry.
#[derive(Debug)]
pub struct PublicationWindow {
    published_at: Duration,
    max_age: Duration,
    expired: bool,
}

impl PublicationWindow {
    /// Start with the source timestamp of the first snapshot, never its arrival time.
    pub fn new(published_at: Duration, max_age: Duration) -> Self {
        Self {
            published_at,
            max_age,
            expired: false,
        }
    }

    /// Reject future or reordered publications and never bridge a missed deadline.
    pub fn publish(&mut self, published_at: Duration, now: Duration) -> bool {
        if !self.is_current(now) || published_at <= self.published_at || published_at > now {
            return false;
        }
        self.published_at = published_at;
        true
    }

    /// Latch expiry at the source deadline, including on inconsistent clock input.
    pub fn is_current(&mut self, now: Duration) -> bool {
        self.expired |= now
            .checked_sub(self.published_at)
            .is_none_or(|age| age >= self.max_age);
        !self.expired
    }

    /// Include queued playback and stop latency in the projected finish time.
    /// A rejected future interval does not expire the current snapshot early.
    /// Reject work prepared from a superseded snapshot before queue submission.
    pub fn covers(
        &mut self,
        source: Duration,
        now: Duration,
        finish: Duration,
        scan_deadline: Duration,
    ) -> bool {
        self.is_current(now)
            && source == self.published_at
            && finish >= now
            && finish < scan_deadline
            && finish - self.published_at < self.max_age
    }
}

#[cfg(test)]
mod tests {
    use Duration as D;

    use super::*;

    /// New work, duplicates and late publications cannot revive stale inputs.
    #[test]
    fn expiry_is_latched_even_when_a_fresh_update_arrives() {
        let mut window = PublicationWindow::new(D::ZERO, D::from_millis(10));
        let last = D::from_millis(9);
        let end = D::from_millis(10);
        assert!(window.covers(D::ZERO, last, last, D::MAX));
        assert!(!window.covers(D::ZERO, last, end, D::MAX));
        assert!(!window.publish(D::ZERO, last));
        assert!(!window.publish(end, last));
        assert!(window.is_current(last));
        assert!(!window.publish(end, end));
        assert!(!window.is_current(end));
        assert!(!window.publish(D::from_millis(11), D::from_millis(11)));
    }

    /// Delivery delay consumes validity, and a shorter scan deadline still wins.
    #[test]
    fn deadlines_follow_publication_time() {
        let mut window = PublicationWindow::new(D::ZERO, D::from_secs(5));
        let now = D::from_secs(4);
        let source = D::from_secs(2);
        assert!(window.publish(source, now));
        assert!(!window.publish(D::from_secs(1), now));
        assert!(!window.covers(D::ZERO, now, D::from_secs(6), D::MAX));
        assert!(!window.covers(source, now, D::from_secs(6), D::from_secs(6)));
        assert!(window.covers(source, now, D::from_secs(6), D::MAX));
        assert!(!window.covers(source, now, D::from_secs(7), D::MAX));
        assert!(!window.is_current(D::from_secs(7)));
    }
}
