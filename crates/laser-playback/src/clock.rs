// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Resolve each virtual projector's animation clock independently of publication age.

use bevy_ecs::{prelude::*, system::SystemParam};
use nightfall_compositor::prelude::{
    FinalLayerAttributedAssertions, Layer, LayerCompositingContext, ObjectRefMarker, OutputLayer,
    ParameterRef,
};
use nightfall_instances::{InstanceClock, InstanceKind, InstanceMetadata};

type ClockLayer = (
    Entity,
    &'static ObjectRefMarker,
    &'static Layer,
    &'static OutputLayer,
    Option<&'static LayerCompositingContext>,
    Option<&'static InstanceClock>,
    Option<&'static InstanceMetadata>,
);

#[derive(SystemParam)]
pub(super) struct SourceClocks<'w, 's> {
    owners: Res<'w, FinalLayerAttributedAssertions>,
    layers: Query<'w, 's, ClockLayer>,
}

impl SourceClocks<'_, '_> {
    /// Different clips can play the same object. Match its applied assertion and
    /// use compositor stack order to distinguish simultaneous instances.
    pub(super) fn winner(&self, parameter: ParameterRef) -> Option<Entity> {
        let (owner, assertion) = self.owners.0.absolute.get(parameter)?;
        self.layers
            .iter()
            .filter(|(_, marker, layer, output, ..)| {
                marker.0 == *owner
                    && output.0.absolute.contains_key(parameter)
                    && layer
                        .absolute
                        .get(parameter)
                        .is_some_and(|(value, _)| value == assertion)
            })
            .max_by_key(|(_, _, layer, ..)| (*layer.priority, layer.activation_time))
            .map(|(entity, ..)| entity)
    }

    /// Manual edits are eligible only after the live programmer wins layer selection.
    pub(super) fn programmer_wins(&self, source: Option<Entity>) -> bool {
        source
            .and_then(|entity| self.layers.get(entity).ok())
            .is_some_and(|(_, _, _, _, _, _, metadata)| {
                metadata.is_some_and(|meta| meta.kind == InstanceKind::Programmer)
            })
    }

    /// Sample the position used for the current composite, including transport
    /// jumps and holds. Manual edits share one free-running desk clock.
    pub(super) fn show_time_ms(&self, source: Option<Entity>, published_ms: f64) -> f64 {
        let Some((_, _, _, _, context, clock, metadata)) =
            source.and_then(|entity| self.layers.get(entity).ok())
        else {
            return published_ms;
        };
        if metadata.is_some_and(|meta| meta.kind == InstanceKind::Programmer) {
            return published_ms;
        }
        context
            .map(|c| c.position)
            .or_else(|| clock.map(|c| c.position))
            .map_or(published_ms, |position| position.as_secs_f64() * 1000.)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy_ecs::system::SystemState;
    use nightfall::prelude::{ObjectRef, ObjectType, Priority};
    use nightfall_dmx::prelude::ParameterValue;

    use super::*;

    /// Reproduce the compositor's assertion and output for a repeated source.
    fn add_source(world: &mut World, parameter: ParameterRef, priority: i8) -> Entity {
        let owner = ObjectRef::ById {
            object_type: ObjectType::Sequence,
            id: 1,
        };
        let value = ParameterValue::Absolute { value: 255. };
        let mut layer = Layer::new("sequence".into(), Priority(priority));
        layer.absolute.insert(parameter, (value, None));
        let mut output = OutputLayer::default();
        output.0.absolute.insert(parameter, 255.);
        world.init_resource::<FinalLayerAttributedAssertions>();
        world
            .resource_mut::<FinalLayerAttributedAssertions>()
            .0
            .absolute
            .insert(parameter, (owner.clone(), value));
        world
            .spawn((
                ObjectRefMarker(owner),
                layer,
                output,
                InstanceClock::default(),
            ))
            .id()
    }

    /// Pause and loop operate on source time without changing freshness timestamps.
    #[test]
    fn follows_transport_position() {
        let mut world = World::new();
        let parameter = ParameterRef::from_entity(world.spawn_empty().id());
        let source = add_source(&mut world, parameter, 1);
        let mut state = SystemState::<SourceClocks>::new(&mut world);
        let mut clock = world.get_mut::<InstanceClock>(source).unwrap();
        clock.seek_to(Duration::from_secs(5));
        clock.freeze();
        clock.advance_by_realtime_delta(Duration::from_secs(1));
        let clocks = state.get(&world).unwrap();
        assert_eq!(clocks.show_time_ms(clocks.winner(parameter), 6000.), 5000.);
        world
            .get_mut::<InstanceClock>(source)
            .unwrap()
            .seek_to(Duration::from_millis(250));
        let clocks = state.get(&world).unwrap();
        assert_eq!(clocks.show_time_ms(clocks.winner(parameter), 7000.), 250.);
    }

    /// A transport that has advanced since painting must not move a rendered
    /// scan ahead of its associated fixture controls.
    #[test]
    fn follows_composited_position_when_clock_moves_ahead() {
        let mut world = World::new();
        let parameter = ParameterRef::from_entity(world.spawn_empty().id());
        let source = add_source(&mut world, parameter, 1);
        world.entity_mut(source).insert(LayerCompositingContext {
            position: Duration::from_millis(125),
            released_at: None,
        });
        world
            .get_mut::<InstanceClock>(source)
            .unwrap()
            .sync_to_external_position(Duration::from_millis(250));
        let mut state = SystemState::<SourceClocks>::new(&mut world);
        let clocks = state.get(&world).unwrap();
        assert_eq!(clocks.show_time_ms(clocks.winner(parameter), 900.), 125.);
    }

    /// A higher layer waiting for a delay cannot take ownership of the scan.
    #[test]
    fn selects_applied_instance_and_preserves_manual_time() {
        let mut world = World::new();
        let parameter = ParameterRef::from_entity(world.spawn_empty().id());
        let winner = add_source(&mut world, parameter, 2);
        add_source(&mut world, parameter, 1);
        let delayed = add_source(&mut world, parameter, 3);
        world.entity_mut(delayed).insert(OutputLayer::default());
        world
            .entity_mut(winner)
            .insert(InstanceMetadata::new(InstanceKind::Programmer));
        let mut state = SystemState::<SourceClocks>::new(&mut world);
        let clocks = state.get(&world).unwrap();
        assert_eq!(clocks.winner(parameter), Some(winner));
        assert!(clocks.programmer_wins(Some(winner)));
        assert!(!clocks.programmer_wins(Some(delayed)));
        assert_eq!(clocks.show_time_ms(Some(winner), 500.), 500.);
        assert_eq!(clocks.show_time_ms(None, 550.), 550.);
    }
}
