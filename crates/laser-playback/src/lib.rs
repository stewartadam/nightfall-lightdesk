// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Immutable projector publications and optional native, non-emitting rehearsal.

mod clock;
#[cfg(not(target_arch = "wasm32"))]
pub mod native;

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use bevy_app::{App, Plugin};
use bevy_ecs::prelude::*;
use bevy_ecs::system::SystemParam;
use clock::SourceClocks;
use nightfall::prelude::{FixtureRef, MaterializedTransition};
use nightfall_compositor::prelude::{Layer, LayerCompositingContext, OutputLayer, ParameterRef};
use nightfall_cues::prelude::{MaterializedCue, MaterializedSequence, TrackingFlags};
use nightfall_engine::prelude::*;
use nightfall_fixtures::prelude::{FixtureDataProviderExt, FixtureLayout, Parameter};
use nightfall_laser_model::{
    LaserLibrary,
    playback::{LayerAssertion, LayerTrack},
};
use nightfall_programming::prelude::Programmer;
use nightfall_showfile::LaserLibrarySettings;
#[cfg(not(target_arch = "wasm32"))]
use nightfall_workspace_hack as _;
use serde::Serialize;
use web_time::Instant;

/// Publishes after the desk has applied masters and park, independent of DMX patching.
pub struct LaserPlaybackPlugin;

impl Plugin for LaserPlaybackPlugin {
    /// Both embedded and native engines publish the same state stream.
    fn build(&self, app: &mut App) {
        #[cfg(not(target_arch = "wasm32"))]
        app.init_resource::<native::LaserOutput>();
        app.add_systems(Render, publish.in_set(ClientOutput));
    }
}

#[derive(Serialize)]
#[serde(tag = "type", content = "data")]
enum Message<'a> {
    LaserAssets {
        generation: u32,
        library: &'a LaserLibrary,
    },
    LaserPlayback {
        generation: u32,
        seq: u32,
        published_ms: f64,
        projectors: &'a BTreeMap<String, BTreeMap<String, f64>>,
    },
}

#[derive(Default)]
struct Publisher {
    origin: Option<Instant>,
    generation: u32,
    seq: u32,
    last_assets: Option<Instant>,
    patch: Vec<FixtureRef>,
    sources: Vec<Vec<LayerAssertion>>,
    effective: Arc<LaserLibrary>,
}

type ActiveLayer = (
    &'static Layer,
    &'static OutputLayer,
    Option<&'static MaterializedSequence>,
    Option<&'static MaterializedCue>,
    Option<&'static LayerCompositingContext>,
);

/// Group sparse assertions per playback owner so releases expose lower priority sources.
#[derive(SystemParam)]
struct LayerSources<'w, 's> {
    programmer: Res<'w, Programmer>,
    active: Query<'w, 's, ActiveLayer>,
}

/// Discrete selector assertions and release markers use the same delay boundary.
fn delay_elapsed(timing: Option<&MaterializedTransition>, position: Duration) -> bool {
    timing.is_none_or(|transition| {
        position
            >= transition
                .start_position()
                .saturating_add(transition.delay_in())
    })
}

/// A previous cue can still supply the selector while its replacement is delayed.
/// Check the materialized selector on each part against its own source-local timing.
fn append_cue(
    batch: &mut Vec<LayerAssertion>,
    cue: &MaterializedCue,
    tracked: bool,
    parameter: ParameterRef,
    target: &FixtureRef,
    position: Duration,
) {
    for part in &cue.part_layers {
        let assertions = if let Some(index) = part.part_index {
            let Some(authored) = cue.cue.parts.get(index) else {
                continue;
            };
            if tracked && !authored.tracking_flags.contains(TrackingFlags::LTP) {
                continue;
            }
            &authored.laser_layers
        } else {
            &cue.cue.laser_layers
        };
        if part.release_values.contains(&parameter)
            && delay_elapsed(part.release_value_transitions.get(parameter), position)
        {
            batch.clear();
            continue;
        }
        let Some((_, timing)) = part.values.absolute.get(parameter) else {
            continue;
        };
        if !delay_elapsed(timing.as_ref(), position) {
            continue;
        }
        batch.extend(
            assertions
                .iter()
                .filter(|a| a.fixture_uid == target.fixture_uid)
                .copied(),
        );
    }
}

/// Empty preceding parts must not shift the typed override or bypass its delay.
#[test]
fn delayed_part_preserves_previous_look_and_honors_tracking() {
    use nightfall::prelude::{FadeCurve, MaterializedTransitionDescriptor, Priority};
    use nightfall_cues::{materialized_cue::MaterializedCuePartLayer, prelude::CuePart};
    use nightfall_dmx::prelude::ParameterValue;
    use nightfall_laser_model::{LayerId, playback::LayerValue};

    let target = FixtureRef::default();
    let parameter = ParameterRef::from_entity(World::new().spawn_empty().id());
    let previous = LayerAssertion {
        fixture_uid: target.fixture_uid,
        layer_id: LayerId(target.fixture_uid),
        value: LayerValue::Intensity(0.),
    };
    let next = LayerAssertion {
        value: LayerValue::Intensity(80.),
        ..previous
    };
    let mut cue = MaterializedCue::default();
    cue.cue.parts.push(CuePart::default());
    cue.cue.parts.push(CuePart {
        laser_layers: vec![next],
        tracking_flags: TrackingFlags::HTP,
        ..Default::default()
    });
    let mut values = Layer::new("part".into(), Priority(1));
    let timing = MaterializedTransition::from(MaterializedTransitionDescriptor {
        start_position: Duration::from_secs(3),
        delay_in: Duration::from_secs(1),
        fade_in: Duration::ZERO,
        curve_in: FadeCurve::Linear,
        delay_out: Duration::ZERO,
        fade_out: Duration::ZERO,
        curve_out: FadeCurve::Linear,
        release_position: None,
    });
    values.absolute.insert(
        parameter,
        (ParameterValue::Absolute { value: 255. }, Some(timing)),
    );
    cue.part_layers.push(MaterializedCuePartLayer {
        part_index: Some(1),
        values,
        lookahead_parameters: Default::default(),
        release_values: Default::default(),
        release_value_transitions: Default::default(),
        color_path_groups: vec![],
        color_path_scalar_groups: vec![],
    });
    let mut batch = vec![previous];
    append_cue(
        &mut batch,
        &cue,
        false,
        parameter,
        &target,
        Duration::from_millis(3999),
    );
    assert_eq!(batch, [previous]);
    append_cue(
        &mut batch,
        &cue,
        true,
        parameter,
        &target,
        Duration::from_secs(5),
    );
    assert_eq!(batch, [previous]);
    append_cue(
        &mut batch,
        &cue,
        false,
        parameter,
        &target,
        Duration::from_secs(4),
    );
    assert_eq!(batch, [previous, next]);
}

impl LayerSources<'_, '_> {
    /// Collect only owners currently contributing to this projector's layer selection.
    fn collect(
        &self,
        parameter: ParameterRef,
        target: &FixtureRef,
        manual_active: bool,
        out: &mut Vec<Vec<LayerAssertion>>,
    ) {
        let mut active: Vec<_> = self
            .active
            .iter()
            .filter(|(_, output, sequence, cue, _)| {
                (sequence.is_some() || cue.is_some()) && output.0.absolute.contains_key(parameter)
            })
            .collect();
        active.sort_by_key(|(layer, ..)| (*layer.priority, layer.activation_time));
        for (_, _, sequence, cue, context) in active {
            let mut batch = Vec::new();
            let position = context.map_or(Duration::ZERO, |c| c.position);
            if let Some(sequence) = sequence {
                for (cue, tracked) in sequence.retained_ltp_cues() {
                    append_cue(&mut batch, cue, tracked, parameter, target, position);
                }
            } else if let Some(cue) = cue {
                append_cue(&mut batch, cue, false, parameter, target, position);
            }
            if !batch.is_empty() {
                out.push(batch);
            }
        }
        if !manual_active {
            return;
        }
        let manual: Vec<_> = self
            .programmer
            .active_instructions()
            .laser_layers
            .iter()
            .filter(|a| a.fixture_uid == target.fixture_uid)
            .copied()
            .collect();
        if !manual.is_empty() {
            out.push(manual);
        }
    }
}

/// Resolve sparse controls only when a source or the asset revision changes.
/// A missing dependency inhibits the affected projector without retargeting it.
fn resolve(library: &LaserLibrary, sources: &[Vec<LayerAssertion>]) -> LaserLibrary {
    let mut tracks = Vec::new();
    let mut failed = Vec::new();
    for batch in sources {
        let mut track = LayerTrack::default();
        if track.apply(library, batch).is_ok() {
            tracks.push(track);
        } else {
            failed.extend(batch.iter().map(|a| a.fixture_uid));
        }
    }
    let mut next = library
        .resolve_layers(&tracks.iter().collect::<Vec<_>>())
        .unwrap_or_default();
    next.projectors
        .retain(|projector| !failed.contains(&projector.fixture_uid));
    next
}

/// The native host and connected previews consume the same publication.
#[derive(SystemParam)]
struct Destinations<'w> {
    sink: Res<'w, ClientEventSink>,
    #[cfg(not(target_arch = "wasm32"))]
    output: Res<'w, native::LaserOutput>,
}

/// Refresh the patch only on mutation and send a final empty frame on removal.
/// Repeat definitions once a second so late subscribers can join a held look.
fn publish(
    fixtures: Res<FixtureDataProviderExt>,
    library: Res<LaserLibrarySettings>,
    parameters: Query<&Parameter>,
    clocks: SourceClocks,
    layers: LayerSources,
    destinations: Destinations,
    mut state: Local<Publisher>,
) {
    let had_lasers = !state.patch.is_empty();
    if fixtures.is_changed() || state.origin.is_none() {
        state.patch = fixtures
            .inner
            .iter()
            .filter(|f| f.layout == Some(FixtureLayout::VirtualLaser))
            .map(|f| FixtureRef {
                fixture_uid: f.identifiers.uid,
                index: Some(1),
            })
            .collect();
    }
    let now = Instant::now();
    let start = *state.origin.get_or_insert(now);
    if state.patch.is_empty() && !had_lasers {
        return;
    }

    let published_ms = now.duration_since(start).as_secs_f64() * 1000.;
    let index = fixtures.parameter_index();
    let mut sources = Vec::new();
    let mut projectors = BTreeMap::new();
    for target in &state.patch {
        let mut controls = BTreeMap::new();
        let mut layer_mode = None;
        let mut pattern = None;
        for (attribute, entity) in index.element_parameters(target) {
            if let Ok(parameter) = parameters.get(entity.entity()) {
                let value = parameter
                    .metadata
                    .absolute_value_to_percent(parameter.get_logical_value())
                    .as_f32();
                if value.is_finite() {
                    let key = attribute.key();
                    match key.as_str() {
                        "LayerMode" if value >= 0.5 => {
                            layer_mode = Some(ParameterRef::from_entity(entity.entity()))
                        }
                        "Pattern" => pattern = Some(ParameterRef::from_entity(entity.entity())),
                        _ => {}
                    }
                    controls.insert(key, f64::from(value));
                }
            }
        }
        let source = layer_mode
            .or(pattern)
            .and_then(|parameter| clocks.winner(parameter));
        if let Some(param) = layer_mode {
            layers.collect(param, target, clocks.programmer_wins(source), &mut sources);
        }
        controls.insert(
            "ShowTimeMs".into(),
            clocks.show_time_ms(source, published_ms),
        );
        projectors.insert(target.fixture_uid.simple().to_string(), controls);
    }
    drop(index);
    if state.sources != sources
        || library.is_changed()
        || fixtures.is_changed()
        || state.last_assets.is_none()
    {
        state.effective = Arc::new(resolve(&library.0, &sources));
        state.sources = sources;
        state.generation = state.generation.wrapping_add(1);
        state.last_assets = None;
    }
    if state
        .last_assets
        .is_none_or(|last| now.duration_since(last).as_secs() >= 1)
    {
        destinations.sink.publish(
            DISCRIMINATOR_NON_DROPPABLE,
            &Message::LaserAssets {
                generation: state.generation,
                library: &state.effective,
            },
        );
        state.last_assets = Some(now);
    }
    state.seq = state.seq.wrapping_add(1);
    destinations.sink.publish(
        DISCRIMINATOR_DROPPABLE,
        &Message::LaserPlayback {
            generation: state.generation,
            seq: state.seq,
            published_ms,
            projectors: &projectors,
        },
    );
    #[cfg(not(target_arch = "wasm32"))]
    destinations
        .output
        .publish(now, state.seq, Arc::clone(&state.effective), projectors);
}
