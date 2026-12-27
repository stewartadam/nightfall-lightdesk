// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Compositor system that builds the layer stack and composites all layers.
use std::{ops::Range, time::Duration};

use bevy_ecs::{change_detection::Tick, entity::EntityHashMap, prelude::*, system::SystemParam};
use moonshine_kind::prelude::*;
#[cfg(not(target_arch = "wasm32"))]
use orx_parallel::*;

use crate::{
    pipeline::{CompositeStep, CompositedPrefix, CompositorPipeline, SettledRunTable},
    types::*,
};

/// Layer values and change ticks used to decide whether compositing is necessary.
type CompositorLayerData = (
    Entity,
    Ref<'static, ObjectRefMarker>,
    Ref<'static, Layer>,
    Option<Ref<'static, ReleaseMarker>>,
    Option<Ref<'static, LayerCompositingContext>>,
);

/// Mutually exclusive parameter queries used for change detection and compositing.
type ParameterQueries<'w, 's, P> = (
    Query<'w, 's, InstanceRef<'static, P>, Changed<P>>,
    Query<'w, 's, InstanceRef<'static, P>, Added<P>>,
    Query<'w, 's, InstanceMut<'static, P>>,
);

/// Parameter access needed to composite one parameter kind.
#[derive(SystemParam)]
pub struct CompositorParameters<'w, 's, P: CompositorParameter> {
    queries: ParamSet<'w, 's, ParameterQueries<'w, 's, P>>,
}

/// Removals since the last compositor pass that change its inputs without leaving a change tick.
///
/// Removed components leave the compositor's queries, so their removal is recorded here by the
/// observers [`add_compositor_removal_observers`](crate::add_compositor_removal_observers)
/// registers, and cleared by the next compositor pass.
#[derive(Resource)]
pub struct CompositorRemovals<P: CompositorParameter> {
    /// A parameter of kind `P` was removed.
    pub(crate) parameters: bool,
    /// A [`ReleaseMarker`] or [`LayerCompositingContext`] was removed from a layer.
    pub(crate) layer_state: bool,
    _parameter: std::marker::PhantomData<fn() -> P>,
}

impl<P: CompositorParameter> Default for CompositorRemovals<P> {
    fn default() -> Self {
        Self {
            parameters: false,
            layer_state: false,
            _parameter: std::marker::PhantomData,
        }
    }
}

/// Cached compositor input sizes used to skip stable frames.
#[derive(Default)]
pub struct CompositorRunState {
    initialized: bool,
    layer_count: usize,
    /// Composite of the bottom layers that had finished fading on the last pass.
    settled_prefix: Option<SettledPrefix>,
    /// Settle facts of each layer, keyed by the layer entity and valid while the layer's change
    /// tick matches.
    settle_facts: EntityHashMap<(Tick, LayerSettleFacts)>,
    /// Tables of the runs of settled layers above the settled prefix on the last pass.
    settled_runs: Vec<SettledRun>,
    /// Shard count requested on the last pass and the parameter shards it was split into, kept
    /// until the parameter set changes.
    shard_layout: Option<(u32, Vec<ParameterShard>)>,
    /// Compositing context of every parameter as of the last pass, so an in-place edit of a
    /// parameter's default, merge mode or scaling invalidates the cached settled composites.
    parameter_contexts: ParameterMap<ParameterCompositingContext>,
}

/// Facts about a layer's assertions that decide when and how it can be cached once settled.
#[derive(Clone, Copy)]
struct LayerSettleFacts {
    /// Playback position after which every transition in the layer has finished.
    settle_position: Duration,
    /// Whether the layer's settled output can be folded into a [`SettledRunTable`].
    tabulable: bool,
}

/// Table of a run of settled layers, with the identity of the layers it was built from.
struct SettledRun {
    /// Identity and change ticks of each layer in the run, bottom first.
    layers: Vec<SettledPrefixLayer>,
    /// Per-parameter effect of the run.
    table: SettledRunTable,
}

/// Composite of a run of bottom layers whose outputs no longer depend on playback position.
struct SettledPrefix {
    /// Identity and change ticks of each layer in the prefix, bottom first.
    layers: Vec<SettledPrefixLayer>,
    /// Parameter shards the prefix was composited in.
    shards: Vec<ParameterShard>,
    /// Composite after the last layer of the prefix, one per entry of `shards`.
    composited: Vec<CompositedPrefix>,
}

/// Identity and change ticks of one layer in a [`SettledPrefix`].
#[derive(Clone, Copy, PartialEq, Eq)]
struct SettledPrefixLayer {
    entity: Entity,
    layer_changed: Tick,
    object_ref_changed: Tick,
}

/// Returns the playback position after which every transition in a layer has finished, so the
/// layer's non-releasing output no longer changes with playback position.
fn layer_settle_position(layer: &Layer) -> Duration {
    layer
        .absolute
        .values()
        .chain(layer.relative.values())
        .filter_map(|(_, transition)| transition.as_ref())
        .map(|transition| {
            let released_at = transition.release_position().unwrap_or_default();
            transition.start_position().max(released_at)
                + (transition.delay_in() + transition.fade_in())
                    .max(transition.delay_out() + transition.fade_out())
        })
        .max()
        .unwrap_or_default()
}

/// Returns the maximal runs of at least two tabulable layers above the settled prefix, as index
/// ranges into the sorted layer stack.
fn settled_run_ranges(tabulable: &[bool], settled_prefix_len: usize) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut index = settled_prefix_len;
    while index < tabulable.len() {
        let run_len = tabulable[index..]
            .iter()
            .take_while(|tabulable| **tabulable)
            .count();
        if run_len >= 2 {
            ranges.push(index..index + run_len);
        }
        index += run_len.max(1);
    }
    ranges
}

/// Fewest layer assertions composited in one pass for which the pass is split across threads.
///
/// Waking the worker threads and joining their results costs more than compositing a small pass
/// on one thread. In the compositor benchmarks a pass of about 32k assertions is still faster on
/// one thread, and one of about 50k is faster split.
#[cfg(not(target_arch = "wasm32"))]
const MIN_PARALLEL_ASSERTIONS: usize = 40_000;

/// Most parameter shards a pass is split into, however many cores the machine has.
#[cfg(not(target_arch = "wasm32"))]
const MAX_PARAMETER_SHARDS: usize = 8;

#[cfg(test)]
thread_local! {
    /// Core count that replaces the machine's in tests on this thread, so tests can exercise
    /// sharded passes on any runner.
    static TEST_CORE_COUNT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Returns how many parameter shards to composite a pass weighing `assertion_count` assertions in:
/// one per available core for large passes, and one for small passes and on wasm.
///
/// A pass that follows a sharded one stays sharded down to three quarters of the threshold, so a stack whose
/// work hovers around the threshold does not regroup its settled prefix every frame.
fn parameter_shard_count(assertion_count: usize, was_sharded: bool) -> u32 {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (assertion_count, was_sharded);
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        static AVAILABLE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        let threshold = if was_sharded {
            MIN_PARALLEL_ASSERTIONS / 4 * 3
        } else {
            MIN_PARALLEL_ASSERTIONS
        };
        if assertion_count < threshold {
            return 1;
        }
        #[cfg(test)]
        if let Some(cores) = TEST_CORE_COUNT.with(std::cell::Cell::get) {
            return cores;
        }
        *AVAILABLE.get_or_init(|| {
            std::thread::available_parallelism()
                .map_or(1, |cores| cores.get().min(MAX_PARAMETER_SHARDS)) as u32
        })
    }
}

/// Output of compositing one parameter shard: the merged values, the attributed assertions, each
/// layer's output layer, and the optional settled-prefix snapshot.
type ShardComposite = (
    ComputedLayer,
    AttributedAssertionsLayer,
    Vec<(Entity, ComputedLayer)>,
    Option<CompositedPrefix>,
);

/// Joined composite of every parameter shard, keeping one settled-prefix snapshot per shard.
type JoinedComposite = (
    ComputedLayer,
    AttributedAssertionsLayer,
    Vec<(Entity, ComputedLayer)>,
    Option<Vec<CompositedPrefix>>,
);

/// Joins the composites of disjoint parameter shards, in shard order, into one composite.
///
/// Every shard composites the same steps, so their output layers line up layer by layer, and
/// every shard takes a snapshot or none does. Output layers are independent of each other, so
/// with several shards they are joined in parallel.
fn join_shards(shards: Vec<ShardComposite>) -> JoinedComposite {
    let shard_count = shards.len();
    if shard_count == 1 {
        let (base, attributed, output_layers, snapshot) =
            shards.into_iter().next().expect("one shard");
        return (
            base,
            attributed,
            output_layers,
            snapshot.map(|snapshot| vec![snapshot]),
        );
    }
    let mut base = ComputedLayer::default();
    let mut attributed = AttributedAssertionsLayer::default();
    let mut layer_parts: Vec<Vec<(Entity, ComputedLayer)>> = Vec::new();
    let mut snapshots = Vec::with_capacity(shard_count);
    for (shard_base, shard_attributed, shard_output_layers, shard_snapshot) in shards {
        if snapshots.is_empty() {
            base = shard_base;
            attributed = shard_attributed;
            layer_parts = shard_output_layers
                .into_iter()
                .map(|part| {
                    let mut parts = Vec::with_capacity(shard_count);
                    parts.push(part);
                    parts
                })
                .collect();
        } else {
            base.absorb(shard_base);
            attributed.absorb(shard_attributed);
            for (parts, part) in layer_parts.iter_mut().zip(shard_output_layers) {
                parts.push(part);
            }
        }
        snapshots.push(shard_snapshot);
    }

    let join_layer = |parts: Vec<(Entity, ComputedLayer)>| {
        let mut parts = parts.into_iter();
        let (entity, mut output_layer) = parts.next().expect("every shard has every layer");
        for (_, part) in parts {
            output_layer.absorb(part);
        }
        (entity, output_layer)
    };
    #[cfg(target_arch = "wasm32")]
    let output_layers = layer_parts.into_iter().map(join_layer).collect();
    #[cfg(not(target_arch = "wasm32"))]
    let output_layers = layer_parts.into_par().map(join_layer).collect();
    let snapshots = snapshots.into_iter().collect::<Option<Vec<_>>>();
    (base, attributed, output_layers, snapshots)
}

/// System that builds the layer stack and composites all layers into a single absolute layer.
pub fn compositor<P: CompositorParameter>(
    mut commands: Commands,
    layer_query: Query<CompositorLayerData>,
    mut parameters: CompositorParameters<P>,
    mut removals: ResMut<CompositorRemovals<P>>,
    mut final_layer_attributed_assertions: ResMut<FinalLayerAttributedAssertions>,
    mut final_layer_output: Option<ResMut<FinalLayerOutput>>,
    mut run_state: Local<CompositorRunState>,
) {
    // Obtain and sort the layer stack from all active entities
    // Sort by priority first, then by activation time (latest activated last)
    let mut layer_stack: Vec<_> = layer_query.iter().collect();
    let layer_count = layer_stack.len();
    let is_first_run = !run_state.initialized;

    // Components which leave the query no longer have change ticks to inspect. A count change
    // catches pure removals; equal-count replacements have change ticks on their new query member.
    let layer_query_membership_changed = run_state.layer_count != layer_count;

    // Removed optional components appear as `None` in the query, so their removals must be
    // inspected separately from the change ticks of components which are still present.
    let optional_layer_state_removed = std::mem::take(&mut removals.layer_state);

    // Change ticks cover mutations to existing layer state and newly added query members.
    let queried_layer_state_changed = layer_stack.iter().any(
        |(_, object_ref_marker, layer, release_marker, compositing_context)| {
            object_ref_marker.is_changed()
                || layer.is_changed()
                || release_marker
                    .as_ref()
                    .is_some_and(|release_marker| release_marker.is_changed())
                || compositing_context
                    .as_ref()
                    .is_some_and(|compositing_context| compositing_context.is_changed())
        },
    );
    let layers_changed = is_first_run
        || layer_query_membership_changed
        || optional_layer_state_removed
        || queried_layer_state_changed;

    let parameters_removed = std::mem::take(&mut removals.parameters);
    let parameters_added = parameters.queries.p1().iter().next().is_some();
    let parameter_set_changed = is_first_run || parameters_removed || parameters_added;
    let parameters_changed =
        parameter_set_changed || parameters.queries.p0().iter().next().is_some();

    if !layers_changed && !parameters_changed {
        return;
    }

    // Only parameters whose component changed can have a new compositing context, so the
    // snapshot is rebuilt when the parameter set changes and otherwise patched from those.
    let parameter_contexts_changed = if parameter_set_changed {
        let mut contexts = ParameterMap::new();
        contexts.extend(
            parameters
                .queries
                .p2()
                .iter()
                .map(|parameter| (parameter.instance(), parameter.compositing_context())),
        );
        run_state.parameter_contexts = contexts;
        false
    } else {
        let mut changed = false;
        for parameter in parameters.queries.p0().iter() {
            let context = parameter.compositing_context();
            if run_state
                .parameter_contexts
                .insert(parameter.instance(), context)
                != Some(context)
            {
                changed = true;
            }
        }
        changed
    };
    // Cached settled composites were merged with the old contexts, so any change discards them.
    let settled_caches_stale = parameter_set_changed || parameter_contexts_changed;

    run_state.initialized = true;
    run_state.layer_count = layer_count;

    layer_stack.sort_by_key(|(_, _, layer, _, _)| (*layer.priority, layer.activation_time));

    let span = tracing::trace_span!("composited_layers").entered();
    tracing::trace!("Compositing {} layers", layer_stack.len());

    if layer_query_membership_changed {
        run_state
            .settle_facts
            .retain(|entity, _| layer_query.contains(*entity));
    }

    // A layer is settled once it is not releasing and all its transitions have finished, so its
    // output no longer depends on playback position. The composite of the bottom run of settled
    // layers is kept, and later passes resume from it while those layers stay unchanged. Higher
    // runs of settled layers are folded into per-parameter tables, so a fading layer below them
    // only pays for its own parameters.
    let layer_keys: Vec<_> = layer_stack
        .iter()
        .map(
            |(entity, object_ref_marker, layer, _, _)| SettledPrefixLayer {
                entity: *entity,
                layer_changed: layer.last_changed(),
                object_ref_changed: object_ref_marker.last_changed(),
            },
        )
        .collect();
    let (settled, tabulable): (Vec<bool>, Vec<bool>) = layer_stack
        .iter()
        .map(|(entity, _, layer, release_marker, compositing_context)| {
            // A layer changed since the last pass is composited as usual this pass, which avoids
            // scanning every assertion of layers that change every frame. It can be cached from
            // the next pass on if it stays unchanged.
            if release_marker.is_some() || layer.is_changed() {
                return (false, false);
            }
            let layer_changed = layer.last_changed();
            let facts = match run_state.settle_facts.get(entity) {
                Some((tick, facts)) if *tick == layer_changed => *facts,
                _ => {
                    let facts = LayerSettleFacts {
                        settle_position: layer_settle_position(layer),
                        tabulable: SettledRunTable::is_tabulable(layer),
                    };
                    run_state
                        .settle_facts
                        .insert(*entity, (layer_changed, facts));
                    facts
                }
            };
            let position = compositing_context
                .as_ref()
                .map_or(Duration::ZERO, |context| context.position);
            let is_settled = position >= facts.settle_position;
            (is_settled, is_settled && facts.tabulable)
        })
        .unzip();
    let settled_prefix_len = settled.iter().take_while(|settled| **settled).count();
    let cached_prefix = run_state.settled_prefix.take().filter(|cached| {
        !settled_caches_stale
            && cached.layers.len() <= settled_prefix_len
            && cached.layers[..] == layer_keys[..cached.layers.len()]
    });
    let settled_run_ranges = settled_run_ranges(&tabulable, settled_prefix_len);
    // Only the layers above a reusable prefix are composited this pass, so they decide whether
    // the pass is large enough to split across threads. A settled run applies one precomputed op
    // per parameter, so it weighs as much as its largest layer rather than all of its layers.
    let layer_assertions = |index: usize| {
        let layer = &layer_stack[index].2;
        layer.absolute.len() + layer.relative.len()
    };
    // A cached prefix is always resumed from, regrouped first if the shard layout changes.
    let reused_len = cached_prefix
        .as_ref()
        .map_or(0, |cached| cached.layers.len());
    let layer_work: usize = (reused_len..layer_count)
        .filter(|index| !settled_run_ranges.iter().any(|run| run.contains(index)))
        .map(layer_assertions)
        .sum();
    let run_work: usize = settled_run_ranges
        .iter()
        .map(|run| run.clone().map(layer_assertions).max().unwrap_or(0))
        .sum();
    if parameter_set_changed {
        run_state.shard_layout = None;
    }
    let was_sharded = run_state
        .shard_layout
        .as_ref()
        .is_some_and(|(_, shards)| shards.len() > 1);
    let shard_count = parameter_shard_count(layer_work + run_work, was_sharded);
    let pipeline_layers: Vec<_> = layer_stack
        .into_iter()
        .map(
            |(entity, object_ref_marker, layer, release_marker, compositing_context)| {
                let is_releasing = release_marker.is_some();
                (
                    entity,
                    object_ref_marker.0.clone(),
                    layer.into_inner(),
                    is_releasing,
                    compositing_context.map(|context| *context),
                )
            },
        )
        .collect();
    let mut previous_runs = std::mem::take(&mut run_state.settled_runs);
    if settled_caches_stale {
        previous_runs.clear();
    }
    let mut param_query = parameters.queries.p2();

    // Every layer reads the same parameters, so snapshot their compositing contexts once instead of
    // fetching each parameter component once per layer.
    let (base_layer, attributed_assertions_layer, output_layers, shards, snapshot, settled_runs) = {
        let parameter_contexts = ParameterCompositingContextTable::new(&param_query);
        let shards = match run_state.shard_layout.take() {
            Some((count, shards)) if count == shard_count => shards,
            _ => parameter_contexts.shards(shard_count),
        };
        run_state.shard_layout = Some((shard_count, shards.clone()));
        // A cached prefix holds one composite per shard; regroup it when the shard layout changed
        // instead of compositing the prefix again.
        let prefixes = match cached_prefix {
            Some(cached) if cached.shards == shards => cached.composited,
            Some(cached) => CompositedPrefix::reshard(cached.composited, &shards),
            None => shards.iter().map(|_| CompositedPrefix::default()).collect(),
        };
        let snapshot_after = (settled_prefix_len > 0).then(|| settled_prefix_len - reused_len);
        let mut output_layers = Vec::new();
        let settled_runs: Vec<SettledRun> = settled_run_ranges
            .iter()
            .map(|range| {
                let entry_priority = range
                    .start
                    .checked_sub(1)
                    .map(|below| pipeline_layers[below].2.priority);
                let keys = &layer_keys[range.clone()];
                if let Some(index) = previous_runs.iter().position(|run| {
                    run.layers[..] == keys[..] && run.table.entry_priority() == entry_priority
                }) {
                    return previous_runs.swap_remove(index);
                }
                let (table, run_output_layers) = SettledRunTable::build(
                    pipeline_layers[range.clone()].iter().map(
                        |(entity, object_ref, layer, _, context)| {
                            (
                                *entity,
                                object_ref.clone(),
                                *layer,
                                context.unwrap_or_default(),
                            )
                        },
                    ),
                    entry_priority,
                    &parameter_contexts,
                );
                output_layers.extend(run_output_layers);
                SettledRun {
                    layers: keys.to_vec(),
                    table,
                }
            })
            .collect();

        let mut steps = Vec::with_capacity(pipeline_layers.len());
        let mut runs = settled_run_ranges.iter().zip(&settled_runs).peekable();
        let mut index = reused_len;
        while index < pipeline_layers.len() {
            if let Some((range, run)) = runs.next_if(|(range, _)| range.start == index) {
                steps.push(CompositeStep::SettledRun(&run.table));
                index = range.end;
            } else {
                steps.push(CompositeStep::Layer(pipeline_layers[index].clone()));
                index += 1;
            }
        }

        // Shards composited on worker threads trace under this pass's span, as on this thread.
        let pass_span = tracing::Span::current();
        let compose = |(shard, prefix): (ParameterShard, CompositedPrefix)| {
            let _pass_span = pass_span.enter();
            CompositorPipeline::compose_resuming(
                prefix,
                &steps,
                snapshot_after,
                &parameter_contexts,
                shard,
            )
        };
        let shard_inputs = shards.iter().copied().zip(prefixes);
        #[cfg(target_arch = "wasm32")]
        let composed: Vec<_> = shard_inputs.map(compose).collect();
        #[cfg(not(target_arch = "wasm32"))]
        let composed: Vec<_> = if shards.len() > 1 {
            shard_inputs
                .collect::<Vec<_>>()
                .into_par()
                .map(compose)
                .collect()
        } else {
            shard_inputs.map(compose).collect()
        };
        let (base, attributed, composed_output_layers, snapshot) = join_shards(composed);
        output_layers.extend(composed_output_layers);
        (
            base,
            attributed,
            output_layers,
            shards,
            snapshot,
            settled_runs,
        )
    };
    run_state.settled_prefix = snapshot.map(|composited| SettledPrefix {
        layers: layer_keys[..settled_prefix_len].to_vec(),
        shards,
        composited,
    });
    run_state.settled_runs = settled_runs;

    for (entity, output_layer) in output_layers {
        commands.entity(entity).insert(OutputLayer(output_layer));
    }

    span.exit();

    // Update every parameter so released or cleared assertions fall back to defaults.
    for mut param in &mut param_query {
        let parameter = param.instance();
        let final_value =
            base_layer.effective_value(parameter, param.compositing_context().default_value);
        if param.current_value() != final_value {
            param.set_raw_value(final_value);
        }
    }
    if let Some(ref mut final_layer_output) = final_layer_output {
        if final_layer_output.0 != base_layer {
            final_layer_output.0 = base_layer.clone();
        }
    }

    if tracing::enabled!(tracing::Level::TRACE) {
        let span = tracing::trace_span!("final_layer_values").entered();
        tracing::trace!("Final layer output {}", base_layer);
        tracing::trace!(
            "Final layer attributed assertions {}",
            attributed_assertions_layer
        );
        span.exit();
    }

    final_layer_attributed_assertions.0 = attributed_assertions_layer;
}

#[cfg(test)]
mod tests {
    use nightfall::prelude::*;
    use nightfall_dmx::prelude::*;

    use super::*;
    use crate::types::test_support::*;

    /// Adds the removal tracking the compositor reads to a bare test world.
    fn init_removal_tracking(world: &mut World) {
        world.init_resource::<CompositorRemovals<TestParameter>>();
    }

    /// Returns a one-second linear fade starting at the beginning of source-local playback.
    fn one_second_fade() -> MaterializedTransition {
        MaterializedTransition::from(MaterializedTransitionDescriptor {
            delay_in: Duration::ZERO,
            fade_in: Duration::from_secs(1),
            curve_in: FadeCurve::Linear,
            delay_out: Duration::ZERO,
            fade_out: Duration::from_secs(1),
            curve_out: FadeCurve::Linear,
            start_position: Duration::ZERO,
            release_position: None,
        })
    }

    /// Spawns a layer asserting `value` on every parameter with a one-second fade, evaluated at
    /// `position`.
    fn spawn_fading_layer(
        world: &mut World,
        parameters: &[Instance<TestParameter>],
        priority: i8,
        value: f32,
        position: Duration,
    ) -> Entity {
        let mut layer = Layer::new(format!("layer {priority}"), Priority(priority));
        for parameter in parameters {
            layer.absolute.insert(
                *parameter,
                (ParameterValue::Absolute { value }, Some(one_second_fade())),
            );
        }
        world
            .spawn((
                ObjectRefMarker(ObjectRef::ById {
                    object_type: ObjectType::Cue,
                    id: (priority as u32 + 1) * 1000 + value as u32,
                }),
                layer,
                LayerCompositingContext {
                    position,
                    released_at: None,
                },
            ))
            .id()
    }

    /// Composites the world's layers from scratch, without any cached settled prefix.
    fn composite_from_scratch(world: &mut World) -> (ComputedLayer, AttributedAssertionsLayer) {
        let mut layers: Vec<_> = world
            .query::<(
                Entity,
                &ObjectRefMarker,
                &Layer,
                Option<&LayerCompositingContext>,
            )>()
            .iter(world)
            .map(|(entity, object_ref, layer, context)| {
                (
                    entity,
                    object_ref.0.clone(),
                    layer.clone(),
                    false,
                    context.copied(),
                )
            })
            .collect();
        layers.sort_by_key(|(_, _, layer, _, _)| (*layer.priority, layer.activation_time));
        let mut parameter_state = world.query::<InstanceMut<TestParameter>>();
        let parameters = parameter_state.query_mut(world);
        let (base, attributed, _) =
            CompositorPipeline::compose_with_layer_compositing_contexts(layers, &parameters);
        (base, attributed)
    }

    /// Asserts that the compositor system's last output matches a from-scratch composite.
    fn assert_matches_from_scratch(world: &mut World) {
        let (expected_base, expected_attributed) = composite_from_scratch(world);
        assert_eq!(world.resource::<FinalLayerOutput>().0, expected_base);
        assert_eq!(
            world.resource::<FinalLayerAttributedAssertions>().0,
            expected_attributed
        );
    }

    /// Resuming from the settled bottom layers gives the same output as compositing every layer,
    /// while the upper layer fades and after a settled layer changes.
    #[test]
    fn settled_prefix_matches_full_composite() {
        let mut world = World::new();
        world.init_resource::<FinalLayerAttributedAssertions>();
        world.init_resource::<FinalLayerOutput>();
        init_removal_tracking(&mut world);
        let parameters: Vec<_> = (0..3)
            .map(|_| {
                let entity = world
                    .spawn(TestParameter::new(TestMergeMode::Ltp, Attribute::Red))
                    .id();
                unsafe { Instance::<TestParameter>::from_entity_unchecked(entity) }
            })
            .collect();
        let settled = spawn_fading_layer(&mut world, &parameters, 0, 100.0, Duration::from_secs(5));
        spawn_fading_layer(
            &mut world,
            &parameters[..2],
            1,
            200.0,
            Duration::from_secs(5),
        );
        let fading = spawn_fading_layer(&mut world, &parameters[..1], 2, 50.0, Duration::ZERO);
        let mut schedule = Schedule::default();
        schedule.add_systems(compositor::<TestParameter>);

        for position_ms in [250, 500, 750] {
            world
                .get_mut::<LayerCompositingContext>(fading)
                .expect("fading layer context")
                .position = Duration::from_millis(position_ms);
            schedule.run(&mut world);
            assert_matches_from_scratch(&mut world);
        }

        world
            .get_mut::<Layer>(settled)
            .expect("settled layer")
            .absolute
            .insert(
                parameters[2],
                (ParameterValue::Absolute { value: 10.0 }, None),
            );
        world
            .get_mut::<LayerCompositingContext>(fading)
            .expect("fading layer context")
            .position = Duration::from_millis(900);
        schedule.run(&mut world);
        assert_matches_from_scratch(&mut world);
        assert_eq!(
            world
                .resource::<FinalLayerOutput>()
                .0
                .absolute
                .get(parameters[2]),
            Some(&10.0)
        );
    }

    /// Editing a parameter's merge mode in place recomposites the cached settled layers with the
    /// new mode instead of keeping the composite merged the old way.
    #[test]
    fn settled_prefix_follows_in_place_merge_mode_change() {
        let mut world = World::new();
        world.init_resource::<FinalLayerAttributedAssertions>();
        world.init_resource::<FinalLayerOutput>();
        init_removal_tracking(&mut world);
        let parameters: Vec<_> = [TestMergeMode::Htp, TestMergeMode::Ltp]
            .into_iter()
            .map(|merge_mode| {
                let entity = world
                    .spawn(TestParameter::new(merge_mode, Attribute::Red))
                    .id();
                unsafe { Instance::<TestParameter>::from_entity_unchecked(entity) }
            })
            .collect();
        spawn_fading_layer(
            &mut world,
            &parameters[..1],
            0,
            200.0,
            Duration::from_secs(5),
        );
        spawn_fading_layer(
            &mut world,
            &parameters[..1],
            0,
            100.0,
            Duration::from_secs(5),
        );
        let fading = spawn_fading_layer(&mut world, &parameters[1..], 1, 50.0, Duration::ZERO);
        let mut schedule = Schedule::default();
        schedule.add_systems(compositor::<TestParameter>);

        for position_ms in [250, 500] {
            world
                .get_mut::<LayerCompositingContext>(fading)
                .expect("fading layer context")
                .position = Duration::from_millis(position_ms);
            schedule.run(&mut world);
        }
        assert_eq!(
            world
                .resource::<FinalLayerOutput>()
                .0
                .absolute
                .get(parameters[0]),
            Some(&200.0)
        );

        world
            .get_mut::<TestParameter>(parameters[0].entity())
            .expect("HTP parameter")
            .merge_mode = TestMergeMode::Ltp;
        world
            .get_mut::<LayerCompositingContext>(fading)
            .expect("fading layer context")
            .position = Duration::from_millis(750);
        schedule.run(&mut world);
        assert_matches_from_scratch(&mut world);
        assert_eq!(
            world
                .resource::<FinalLayerOutput>()
                .0
                .absolute
                .get(parameters[0]),
            Some(&100.0)
        );
    }

    /// Settled layers above a fading bottom layer, folded into a run table, give the same output
    /// and attribution as compositing every layer, including same-priority HTP merges, parameters
    /// the run leaves to the layer below, and after a layer in the run changes.
    #[test]
    fn settled_run_table_matches_full_composite() {
        let mut world = World::new();
        world.init_resource::<FinalLayerAttributedAssertions>();
        world.init_resource::<FinalLayerOutput>();
        init_removal_tracking(&mut world);
        let parameters: Vec<_> = [
            TestMergeMode::Ltp,
            TestMergeMode::Ltp,
            TestMergeMode::Htp,
            TestMergeMode::Htp,
        ]
        .into_iter()
        .map(|merge_mode| {
            let entity = world
                .spawn(TestParameter::new(merge_mode, Attribute::Red))
                .id();
            unsafe { Instance::<TestParameter>::from_entity_unchecked(entity) }
        })
        .collect();
        let fading = spawn_fading_layer(&mut world, &parameters, 1, 200.0, Duration::ZERO);
        spawn_fading_layer(
            &mut world,
            &parameters[1..],
            1,
            120.0,
            Duration::from_secs(5),
        );
        let same_priority = spawn_fading_layer(
            &mut world,
            &parameters[2..],
            1,
            80.0,
            Duration::from_secs(5),
        );
        spawn_fading_layer(
            &mut world,
            &parameters[3..],
            2,
            60.0,
            Duration::from_secs(5),
        );
        let mut schedule = Schedule::default();
        schedule.add_systems(compositor::<TestParameter>);

        for position_ms in [250, 500, 750] {
            world
                .get_mut::<LayerCompositingContext>(fading)
                .expect("fading layer context")
                .position = Duration::from_millis(position_ms);
            schedule.run(&mut world);
            assert_matches_from_scratch(&mut world);
        }

        world
            .get_mut::<Layer>(same_priority)
            .expect("settled layer")
            .absolute
            .insert(
                parameters[2],
                (ParameterValue::Absolute { value: 250.0 }, None),
            );
        world
            .get_mut::<LayerCompositingContext>(fading)
            .expect("fading layer context")
            .position = Duration::from_millis(900);
        schedule.run(&mut world);
        assert_matches_from_scratch(&mut world);
        assert_eq!(
            world
                .resource::<FinalLayerOutput>()
                .0
                .absolute
                .get(parameters[2]),
            Some(&250.0)
        );
    }

    /// Spawns `count` parameters that alternate between LTP and HTP merging. Several hundred
    /// parameters span several sparse pages, so they can be split into several shards.
    fn spawn_parameters(world: &mut World, count: usize) -> Vec<Instance<TestParameter>> {
        (0..count)
            .map(|index| {
                let merge_mode = if index % 2 == 0 {
                    TestMergeMode::Ltp
                } else {
                    TestMergeMode::Htp
                };
                let entity = world
                    .spawn(TestParameter::new(merge_mode, Attribute::Red))
                    .id();
                unsafe { Instance::<TestParameter>::from_entity_unchecked(entity) }
            })
            .collect()
    }

    /// Builds a layer of `priority` asserting `value` with a one-second fade on the parameters
    /// `include` picks, as absolute values or as relative offsets.
    fn test_layer(
        parameters: &[Instance<TestParameter>],
        priority: i8,
        value: f32,
        relative: bool,
        include: impl Fn(usize) -> bool,
    ) -> Layer {
        let mut layer = Layer::new(format!("layer {priority}"), Priority(priority));
        for (index, parameter) in parameters.iter().enumerate() {
            if !include(index) {
                continue;
            }
            if relative {
                layer.relative.insert(
                    *parameter,
                    (
                        ParameterValue::Relative { offset: value },
                        Some(one_second_fade()),
                    ),
                );
            } else {
                layer.absolute.insert(
                    *parameter,
                    (ParameterValue::Absolute { value }, Some(one_second_fade())),
                );
            }
        }
        layer
    }

    /// Compositing each parameter shard on its own and joining the results gives the same
    /// composite, attribution, output layers and settled-prefix snapshot as compositing every
    /// parameter at once, across a fading layer, a settled run with same-priority merges,
    /// relative offsets and a releasing layer.
    #[test]
    fn sharded_composite_matches_whole_composite() {
        let mut world = World::new();
        let parameters = spawn_parameters(&mut world, 700);
        let fading = test_layer(&parameters, 0, 100.0, false, |_| true);
        let settled_even = test_layer(&parameters, 1, 150.0, false, |index| index % 2 == 0);
        let settled_odd = test_layer(&parameters, 1, 90.0, false, |index| index % 3 != 0);
        let relative = test_layer(&parameters, 2, 10.0, true, |index| index % 3 == 0);
        let mut releasing = test_layer(&parameters, 3, 30.0, false, |index| index % 5 != 0);
        for (_, (_, transition)) in releasing.absolute.iter_mut() {
            if let Some(transition) = transition {
                transition.set_release_position(Some(Duration::from_millis(200)));
            }
        }
        let context = |position_ms: u64| LayerCompositingContext {
            position: Duration::from_millis(position_ms),
            released_at: None,
        };
        let releasing_context = LayerCompositingContext {
            position: Duration::from_millis(400),
            released_at: Some(Duration::from_millis(200)),
        };
        let object_ref = |id: u32| ObjectRef::ById {
            object_type: ObjectType::Cue,
            id,
        };
        let entities: Vec<_> = (0..5).map(|_| world.spawn_empty().id()).collect();

        let mut parameter_state = world.query::<InstanceMut<TestParameter>>();
        let parameter_query = parameter_state.query_mut(&mut world);
        let parameter_contexts = ParameterCompositingContextTable::new(&parameter_query);
        let (run_table, _) = SettledRunTable::build(
            [
                (entities[1], object_ref(2), &settled_even, context(5_000)),
                (entities[2], object_ref(3), &settled_odd, context(5_000)),
            ],
            Some(Priority(0)),
            &parameter_contexts,
        );
        let steps = [
            CompositeStep::Layer((
                entities[0],
                object_ref(1),
                &fading,
                false,
                Some(context(250)),
            )),
            CompositeStep::SettledRun(&run_table),
            CompositeStep::Layer((
                entities[3],
                object_ref(4),
                &relative,
                false,
                Some(context(500)),
            )),
            CompositeStep::Layer((
                entities[4],
                object_ref(5),
                &releasing,
                true,
                Some(releasing_context),
            )),
        ];
        let compose = |shard| {
            CompositorPipeline::compose_resuming(
                CompositedPrefix::default(),
                &steps,
                Some(2),
                &parameter_contexts,
                shard,
            )
        };

        let shards = parameter_contexts.shards(3);
        assert_eq!(shards.len(), 3, "700 parameters span three sparse pages");
        let (whole_base, whole_attributed, whole_output_layers, whole_snapshot) =
            join_shards(vec![compose(ParameterShard::ALL)]);
        let (base, attributed, output_layers, snapshot) =
            join_shards(shards.iter().copied().map(compose).collect());

        assert_eq!(base, whole_base);
        assert_eq!(attributed, whole_attributed);
        assert_eq!(output_layers, whole_output_layers);
        let joined_snapshot = CompositedPrefix::reshard(
            snapshot.expect("every shard snapshots"),
            &[ParameterShard::ALL],
        );
        let whole_snapshot = whole_snapshot.expect("whole composite snapshots");
        assert_eq!(joined_snapshot[0].base, whole_snapshot[0].base);
        assert_eq!(joined_snapshot[0].attributed, whole_snapshot[0].attributed);
        assert_eq!(
            joined_snapshot[0].prev_priority,
            whole_snapshot[0].prev_priority
        );
    }

    /// Regrouping a settled prefix composited in one shard into several shards and back gives
    /// each shard exactly its own parameters, and joins back into the original prefix.
    #[test]
    fn reshard_round_trips_prefix() {
        let mut world = World::new();
        let parameters = spawn_parameters(&mut world, 700);
        let layer = test_layer(&parameters, 1, 120.0, false, |_| true);
        let entity = world.spawn_empty().id();
        let mut parameter_state = world.query::<InstanceMut<TestParameter>>();
        let parameter_query = parameter_state.query_mut(&mut world);
        let parameter_contexts = ParameterCompositingContextTable::new(&parameter_query);
        let steps = [CompositeStep::Layer((
            entity,
            ObjectRef::ById {
                object_type: ObjectType::Cue,
                id: 1,
            },
            &layer,
            false,
            Some(LayerCompositingContext {
                position: Duration::from_secs(5),
                released_at: None,
            }),
        ))];
        let (_, _, _, whole) = CompositorPipeline::compose_resuming(
            CompositedPrefix::default(),
            &steps,
            Some(1),
            &parameter_contexts,
            ParameterShard::ALL,
        );
        let whole = whole.expect("snapshot after the only step");
        let shards = parameter_contexts.shards(3);

        let split = CompositedPrefix::reshard(vec![whole.clone()], &shards);
        assert_eq!(split.len(), shards.len());
        for (shard, prefix) in shards.iter().zip(&split) {
            prefix
                .base
                .absolute
                .for_each_in_shard(ParameterShard::ALL, |parameter, _| {
                    assert!(
                        shard.contains(parameter),
                        "{parameter:?} is outside its shard"
                    );
                });
            assert_eq!(prefix.prev_priority, whole.prev_priority);
        }
        let joined = CompositedPrefix::reshard(split, &[ParameterShard::ALL]);
        assert_eq!(joined[0].base, whole.base);
        assert_eq!(joined[0].attributed, whole.attributed);
    }

    /// The compositor output stays identical to a from-scratch composite while passes switch
    /// between several shards and one, so a settled prefix is regrouped in both directions.
    #[test]
    fn shard_layout_changes_keep_output_identical() {
        let mut world = World::new();
        world.init_resource::<FinalLayerAttributedAssertions>();
        world.init_resource::<FinalLayerOutput>();
        init_removal_tracking(&mut world);
        TEST_CORE_COUNT.with(|cores| cores.set(Some(4)));
        let parameters = spawn_parameters(&mut world, 2048);
        // Twenty fading layers over 2,048 parameters exceed the parallel threshold.
        let lower: Vec<_> = (0..20)
            .map(|index| {
                spawn_fading_layer(
                    &mut world,
                    &parameters,
                    index / 4,
                    10.0 + f32::from(index),
                    Duration::from_millis(100),
                )
            })
            .collect();
        let top = spawn_fading_layer(&mut world, &parameters, 6, 200.0, Duration::ZERO);
        // The compositor must run on this thread to see the test's core count.
        let mut schedule = Schedule::default();
        schedule.set_executor(bevy_ecs::schedule::SingleThreadedExecutor::new());
        schedule.add_systems(compositor::<TestParameter>);
        let advance_top = |world: &mut World, position_ms: u64| {
            world
                .get_mut::<LayerCompositingContext>(top)
                .expect("top layer context")
                .position = Duration::from_millis(position_ms);
        };

        // Large pass, then the lower layers settle: the first settled pass is still large and
        // snapshots its prefix per shard, and the next composites only the top layer.
        schedule.run(&mut world);
        assert_matches_from_scratch(&mut world);
        for layer in &lower {
            world
                .get_mut::<LayerCompositingContext>(*layer)
                .expect("lower layer context")
                .position = Duration::from_secs(5);
        }
        for position_ms in [200, 300, 400] {
            advance_top(&mut world, position_ms);
            schedule.run(&mut world);
            assert_matches_from_scratch(&mut world);
        }

        // Many fading layers above the settled prefix make the pass large again.
        for index in 0..20_i16 {
            spawn_fading_layer(
                &mut world,
                &parameters,
                7,
                50.0 + f32::from(index),
                Duration::from_millis(100),
            );
        }
        for position_ms in [500, 600] {
            advance_top(&mut world, position_ms);
            schedule.run(&mut world);
            assert_matches_from_scratch(&mut world);
        }
    }
}
