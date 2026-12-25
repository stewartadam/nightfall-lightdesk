// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Release-marker pass that takes released parameters out of the rendered sequence layer.

use super::super::tracking::{
    active_sequence_release_marker_parameters, clear_release_marker_parameters_from_layer,
};
use super::super::*;

impl MaterializedSequence {
    /// Removes every parameter that a retained cue releases from the rendered sequence layer.
    ///
    /// Runs after the visible pass, so a Release marker in any retained cue wins over values
    /// that other cues in the stack assert. Returns the parameters released by the first
    /// `stable_order_len` cues, the ones a new render prefix cache covers.
    pub(super) fn apply_release_markers(
        &self,
        seq_layer: &mut Layer,
        composition_order: &[usize],
        cached_prefix: Option<&RenderPrefixCache>,
        stable_order_len: usize,
        clock: Option<&InstanceClock>,
    ) -> Vec<ParameterRef> {
        let cached_order_len = cached_prefix.map_or(0, |cache| cache.order.len());
        let mut stable_parameters =
            cached_prefix.map_or_else(Vec::new, |cache| cache.release_marker_parameters.clone());
        clear_release_marker_parameters_from_layer(seq_layer, &stable_parameters);

        for (order_offset, index) in composition_order
            .iter()
            .copied()
            .enumerate()
            .skip(cached_order_len)
        {
            let parameters = active_sequence_release_marker_parameters(
                &self.mcues[index],
                self.cue_compositing_context_for_index(index, clock),
            );
            clear_release_marker_parameters_from_layer(seq_layer, &parameters);
            if order_offset < stable_order_len {
                stable_parameters.extend(parameters);
            }
        }

        stable_parameters
    }
}
