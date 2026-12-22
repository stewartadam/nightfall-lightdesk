// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Plans the timeline edits that apply a show-wide action rewrite to stored timeline actions.

use bevy_app::App;
use bevy_ecs::prelude::*;
use nightfall_actions::{ActionRetargetPlanners, ActionRewrite};
use nightfall_engine::prelude::*;

use crate::edit::{TimelineEdit, TrackAction};
use crate::prelude::*;

/// Returns one edit per timeline that replaces each action `rewrite` changes, or nothing for
/// timelines it leaves alone.
fn plan_timeline_retarget(world: &World, rewrite: &ActionRewrite) -> Vec<DynEnginePayload> {
    let Some(timelines) = world.get_resource::<DataProvider<Timeline>>() else {
        return Vec::new();
    };
    timelines
        .iter()
        .filter_map(|entry| {
            let timeline = entry.value();
            let store = timeline
                .tracks
                .iter()
                .flat_map(|track| {
                    track.actions.iter().filter_map(|action| {
                        let reference = rewrite.rewritten(&action.action)?;
                        Some(TrackAction {
                            track_id: track.id.clone(),
                            action: Action {
                                action: reference,
                                ..action.clone()
                            },
                        })
                    })
                })
                .collect::<Vec<_>>();
            (!store.is_empty()).then(|| {
                Box::new(TimelineCommand::EditTimeline {
                    timeline_id: timeline.identifiers.id,
                    edit: TimelineEdit::ChangeActions {
                        store,
                        delete: Vec::new(),
                    },
                }) as DynEnginePayload
            })
        })
        .collect()
}

/// Registers timelines as a store of action references for show-wide rewrites.
pub(crate) fn register(app: &mut App) {
    app.world_mut()
        .get_resource_or_init::<ActionRetargetPlanners>()
        .register(plan_timeline_retarget);
}
