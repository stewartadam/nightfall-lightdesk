// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Numbering objects during a single MVR import. Each kind has its own occupied IDs.

use std::collections::HashSet;

/// Allocates after the highest occupied ID, wrapping to 1 at the maximum.
pub(crate) fn after_highest(used: &HashSet<u32>) -> impl Iterator<Item = u32> {
    let start = used.iter().max().and_then(|id| id.checked_add(1));
    starting_at(used, start.unwrap_or(1))
}

/// Yields each free positive ID once, even when the requested start is occupied.
pub(crate) fn starting_at(used: &HashSet<u32>, start: u32) -> impl Iterator<Item = u32> {
    free_ids(used, start.max(1), u32::MAX)
}

/// Stops just before revisiting the first candidate. A small limit lets tests exhaust it.
fn free_ids(used: &HashSet<u32>, start: u32, limit: u32) -> impl Iterator<Item = u32> {
    (start..=limit)
        .chain(1..start)
        .filter(|id| !used.contains(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Neither a full range nor a second pass over the free IDs yields another number.
    #[test]
    fn stops_after_one_pass() {
        let used = HashSet::from([1, 3, 4]);
        assert_eq!(free_ids(&used, 3, 5).collect::<Vec<_>>(), [5, 2]);
        assert_eq!(free_ids(&used, 1, 1).next(), None);
        assert_eq!(starting_at(&used, 0).next(), Some(2));
    }
}
