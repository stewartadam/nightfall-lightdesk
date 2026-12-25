// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Releases the fixtures that leave a running sequence's look when a group shrinks.
//!
//! A group edit rebuilds the cues that select the group, so a fixture taken out of it is no
//! longer asserted. That is a release the operator didn't ask for by name. It follows the
//! sequence's release timing like any other release, starting from what the fixture showed when
//! the group changed. Without release timing the values drop out at once, as they do when the
//! whole sequence stops.
//!
//! Only parameters that nothing in the sequence asserts anymore depart. One that an earlier cue
//! still tracks goes back to that cue's value, and a fixture that returns to the look while it
//! releases gets its cue value again.

use super::release::{ReleaseTimings, layer_released_with_holds};
use super::*;

/// A playback's output from just before a group change, with the release timing it had then.
///
/// The timing has to come from before the change too: the release cue selects the same groups,
/// so once it is rebuilt it no longer covers the fixtures that left.
pub(super) struct LookBeforeGroupChange {
    rendered: Layer,
    release_timings: ReleaseTimings,
}

impl MaterializedSequence {
    /// Remembers the current output, so the next render can release what a group change removes.
    ///
    /// Call it before the change is applied to any cue. Does nothing while the playback
    /// releases, since its output is frozen, or when an earlier change is still waiting for a
    /// render.
    pub(super) fn keep_look_before_group_change(&mut self) {
        if self.release_layer.is_some() || self.look_before_group_change.is_some() {
            return;
        }
        self.look_before_group_change =
            self.last_rendered_layer()
                .map(|rendered| LookBeforeGroupChange {
                    rendered,
                    release_timings: ReleaseTimings::of(&self.release_cue),
                });
    }

    /// Returns whether a group change is waiting for a render to find what left the look.
    pub(super) fn has_unrendered_group_change(&self) -> bool {
        self.look_before_group_change.is_some()
    }

    /// Adds the values that are releasing after a group change to a rendered sequence layer.
    ///
    /// A playback without a clock has no position to time a release by, so its values drop out
    /// at once. They also do when the playback moves back to before the group change.
    pub(super) fn apply_departed_values(
        &mut self,
        layer: &mut Layer,
        position: Option<Duration>,
        data_provider: &FixtureDataProviderExt,
        parameter_query: &Query<InstanceRef<Parameter>>,
    ) {
        let look = self.look_before_group_change.take();
        let Some(position) = position else {
            self.departed_values = None;
            return;
        };
        if self.release_layer.is_some() {
            return;
        }
        if let Some(look) = look {
            let departed =
                self.released_departures(look, layer, position, data_provider, parameter_query);
            let departing = self
                .departed_values
                .get_or_insert_with(|| Layer::new(layer.creator.clone(), layer.priority));
            departing.absolute.extend_map(departed.absolute);
            departing.relative.extend_map(departed.relative);
        }

        let Some(departing) = &mut self.departed_values else {
            return;
        };
        for (departing, asserted) in [
            (&mut departing.absolute, &mut layer.absolute),
            (&mut departing.relative, &mut layer.relative),
        ] {
            let finished = departing
                .iter()
                .filter(|(parameter, (_, transition))| {
                    asserted.contains_key(*parameter)
                        || transition.as_ref().is_none_or(|transition| {
                            let started = transition.release_position().unwrap_or_default();
                            position
                                .checked_sub(started)
                                .is_none_or(|elapsed| elapsed >= transition.release_duration())
                        })
                })
                .map(|(parameter, _)| parameter)
                .collect::<Vec<_>>();
            for parameter in finished {
                departing.remove(parameter);
            }
            for (parameter, value) in departing.iter() {
                asserted.insert(parameter, value.clone());
            }
        }
        if departing.absolute.is_empty() && departing.relative.is_empty() {
            self.departed_values = None;
        }
    }

    /// Builds the releasing values of `look` that `layer` no longer asserts, leaving out those
    /// without release timing and those whose fixture is gone from the patch.
    fn released_departures(
        &self,
        look: LookBeforeGroupChange,
        layer: &Layer,
        position: Duration,
        data_provider: &FixtureDataProviderExt,
        parameter_query: &Query<InstanceRef<Parameter>>,
    ) -> Layer {
        let mut departed = Layer::new(layer.creator.clone(), layer.priority);
        for (before, after, departed) in [
            (
                &look.rendered.absolute,
                &layer.absolute,
                &mut departed.absolute,
            ),
            (
                &look.rendered.relative,
                &layer.relative,
                &mut departed.relative,
            ),
        ] {
            for (parameter, (value, _)) in before.iter() {
                if after.contains_key(parameter) || parameter_query.get(parameter.entity()).is_err()
                {
                    continue;
                }
                let transition =
                    look.release_timings
                        .transition(&parameter, parameter_query, position);
                if let Some(transition) = transition {
                    departed.insert(parameter, (*value, Some(transition)));
                }
            }
        }
        layer_released_with_holds(
            departed,
            &self.release_cue.cue,
            position,
            data_provider,
            parameter_query,
        )
    }
}
