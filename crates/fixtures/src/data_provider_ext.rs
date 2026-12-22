// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Provides access to fixture data and associated parameters.
use std::sync::{RwLock, RwLockReadGuard};

use bevy_ecs::prelude::*;
use dashmap::DashMap;
use moonshine_kind::prelude::*;
use nightfall::prelude::*;
use nightfall_dmx::prelude::*;
use nightfall_engine::prelude::*;
use uuid::Uuid;

use crate::fixture::Fixture;
use crate::parameter_index::ParameterIndex;
use crate::prelude::*;

/// Provides access to fixtures and their associated parameters.
#[derive(Resource, Default)]
pub struct FixtureDataProviderExt {
    /// Underlying data provider for fixtures.
    pub inner: DataProvider<Fixture>,
    /// Map of fixture element references to their parameter entities.
    pub parameter_map: DashMap<FixtureRef, Vec<Instance<Parameter>>>,
    /// Index between (fixture element reference, attribute) and parameter entity, both ways.
    pub parameter_index: RwLock<ParameterIndex>,
    /// Default color path assignments keyed by fixture or fixture element.
    pub color_path_defaults: DashMap<FixtureRef, ColorPathId>,
}

/// A concrete parameter resolved from a logical fixture attribute request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedElementParameter {
    /// Runtime parameter instance to write into.
    pub instance: Instance<Parameter>,
    /// Concrete fixture attribute represented by the parameter instance.
    pub attribute: Attribute,
}

/// How an instruction value maps onto the parameter it resolves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueMapping {
    /// The value is written as authored.
    Direct,
    /// The value is mirrored across the parameter's range (`100 - value`), as when a red, green
    /// or blue value drives a subtractive cyan, magenta or yellow flag.
    Complement,
}

impl ValueMapping {
    /// Applies this mapping to an authored value for a parameter with the given range.
    pub fn apply(
        self,
        value: ParameterValue,
        min: ParameterDmxValue,
        max: ParameterDmxValue,
    ) -> ParameterValue {
        match self {
            ValueMapping::Direct => value,
            ValueMapping::Complement => value.inverted(min, max, ParameterValuePolarity::Unsigned),
        }
    }
}

/// The parameter an instruction attribute writes to on one element, with its value mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedValueTarget {
    /// Parameter written, and the concrete attribute it controls.
    pub parameter: ResolvedElementParameter,
    /// How the authored value maps onto the parameter.
    pub mapping: ValueMapping,
}

impl FixtureDataProviderExt {
    /// Returns parameter entities for a given fixture element reference.
    pub fn parameter_entities_for_element(
        &self,
        element_ref: &FixtureRef,
    ) -> Vec<Instance<Parameter>> {
        if element_ref.index.is_none() {
            let fixture = self.inner.get(element_ref.fixture_uid).unwrap();
            fixture
                .elements
                .iter()
                .enumerate()
                .flat_map(|(index, _element)| {
                    self.parameter_entities_for_element(&FixtureRef {
                        fixture_uid: fixture.identifiers.uid,
                        index: Some(index as u32 + 1),
                    })
                })
                .collect::<Vec<_>>()
        } else {
            self.parameter_map
                .get(element_ref)
                .unwrap_or_else(|| {
                    panic!(
                        "failed to obtain parameter for element reference {:?}",
                        element_ref
                    )
                })
                .clone()
        }
    }

    /// Looks up a fixture reference by parameter, returning None if not found.
    pub fn try_fixture_ref_for_parameter(
        &self,
        parameter: &Instance<Parameter>,
    ) -> Option<FixtureRef> {
        self.parameter_index()
            .location(parameter)
            .map(|location| location.element.clone())
    }

    /// Returns parameter entities for all elements of a given fixture.
    pub fn parameter_entities_for_fixture(&self, uuid: Uuid) -> Vec<Instance<Parameter>> {
        let fixture = self.inner.get(uuid).unwrap();
        fixture
            .elements
            .iter()
            .enumerate()
            .map(|(index, _element)| FixtureRef {
                fixture_uid: fixture.identifiers.uid,
                index: Some(1 + index as u32),
            })
            .flat_map(|fixture_ref| self.parameter_entities_for_element(&fixture_ref))
            .collect()
    }

    /// Looks up a parameter by element and attribute.
    pub fn parameter_for_element_attribute(
        &self,
        element_ref: &FixtureRef,
        attribute: &Attribute,
    ) -> Instance<Parameter> {
        self.try_parameter_for_element_attribute(element_ref, attribute)
            .unwrap_or_else(|| {
                panic!(
                    "failed to obtain parameter for element reference {:?}, attribute {:?}",
                    element_ref, attribute
                )
            })
    }

    /// Looks up a parameter by element and attribute, returning None if not found.
    pub fn try_parameter_for_element_attribute(
        &self,
        element_ref: &FixtureRef,
        attribute: &Attribute,
    ) -> Option<Instance<Parameter>> {
        self.parameter_index().parameter(element_ref, attribute)
    }

    /// Resolves a logical attribute request to a concrete fixture element attribute.
    pub fn resolve_logical_attribute_for_element(
        &self,
        element_ref: &FixtureRef,
        attribute: &Attribute,
    ) -> Option<Attribute> {
        let element_index = element_ref.index?.checked_sub(1)? as usize;
        let fixture = self.inner.get(element_ref.fixture_uid).ok()?;
        let element = fixture.elements.get(element_index)?;

        if element
            .parameters
            .iter()
            .any(|parameter| parameter.attribute == *attribute)
        {
            return Some(attribute.clone());
        }

        None
    }

    /// Looks up a parameter by element and logical attribute, returning None if not found.
    ///
    /// Resolution uses the patched parameter index only, so it costs one element lookup and a
    /// short scan per call.
    pub fn try_parameter_for_logical_attribute(
        &self,
        element_ref: &FixtureRef,
        attribute: &Attribute,
    ) -> Option<ResolvedElementParameter> {
        self.parameter_index()
            .parameter_for_logical_attribute(element_ref, attribute)
            .map(|(attribute, instance)| ResolvedElementParameter {
                instance,
                attribute: attribute.clone(),
            })
    }

    /// Looks up the parameter an instruction value for a logical attribute writes to, and how
    /// the value maps onto it.
    ///
    /// The logical attribute's own parameter wins, as in
    /// [`Self::try_parameter_for_logical_attribute`]. Otherwise red, green and blue on an
    /// element that mixes color only with subtractive flags (no red, green or blue parameter)
    /// drive its cyan, magenta and yellow flags with the complemented value, as Eos does, so
    /// `red @ 100 green @ 0 blue @ 0` turns a CMY fixture red.
    pub fn try_value_target_for_attribute(
        &self,
        element_ref: &FixtureRef,
        attribute: &Attribute,
    ) -> Option<ResolvedValueTarget> {
        if let Some(parameter) = self.try_parameter_for_logical_attribute(element_ref, attribute) {
            return Some(ResolvedValueTarget {
                parameter,
                mapping: ValueMapping::Direct,
            });
        }
        let complement = attribute.subtractive_complement()?;
        let instance = {
            let index = self.parameter_index();
            let parameters = index.element_parameters(element_ref);
            if parameters.iter().any(|(candidate, _)| {
                matches!(
                    candidate,
                    Attribute::Red | Attribute::Green | Attribute::Blue
                )
            }) {
                return None;
            }
            parameters
                .iter()
                .find_map(|(candidate, instance)| (*candidate == complement).then_some(*instance))?
        };
        let element_index = element_ref.index?.checked_sub(1)? as usize;
        let fixture = self.inner.get(element_ref.fixture_uid).ok()?;
        fixture
            .elements
            .get(element_index)?
            .parameters
            .iter()
            .find(|parameter| parameter.attribute == complement)
            .filter(|parameter| parameter.is_subtractive_color_flag())?;
        Some(ResolvedValueTarget {
            parameter: ResolvedElementParameter {
                instance,
                attribute: complement,
            },
            mapping: ValueMapping::Complement,
        })
    }

    /// Sets or clears the default color path for a fixture or fixture element.
    pub fn set_color_path_default(
        &mut self,
        fixture_ref: FixtureRef,
        color_path_id: Option<ColorPathId>,
    ) {
        match color_path_id {
            Some(color_path_id) => {
                self.color_path_defaults.insert(fixture_ref, color_path_id);
            }
            None => {
                self.color_path_defaults.remove(&fixture_ref);
            }
        }
    }

    /// Returns the default color path for an element, falling back to its whole fixture.
    pub fn color_path_default_for_element(&self, element_ref: &FixtureRef) -> Option<ColorPathId> {
        self.color_path_defaults
            .get(element_ref)
            .map(|entry| *entry.value())
            .or_else(|| {
                let fixture_ref = FixtureRef {
                    fixture_uid: element_ref.fixture_uid,
                    index: None,
                };
                self.color_path_defaults
                    .get(&fixture_ref)
                    .map(|entry| *entry.value())
            })
    }

    /// Replaces all color path defaults with the provided persisted entries.
    pub fn replace_color_path_defaults(
        &mut self,
        defaults: impl IntoIterator<Item = ColorPathDefault>,
    ) {
        self.color_path_defaults.clear();
        for default in defaults {
            self.color_path_defaults
                .insert(default.fixture, default.color_path_id);
        }
    }

    /// Returns color path defaults in a stable vector representation for persistence.
    pub fn color_path_default_entries(&self) -> Vec<ColorPathDefault> {
        self.color_path_defaults
            .iter()
            .map(|entry| ColorPathDefault {
                fixture: entry.key().clone(),
                color_path_id: *entry.value(),
            })
            .collect()
    }

    /// Returns the number of elements for a fixture, or None if fixture not found.
    pub fn element_count(&self, fixture_uid: Uuid) -> Option<usize> {
        self.inner.get(fixture_uid).ok().map(|f| f.elements.len())
    }

    /// Expands a fixture or element reference to element references.
    ///
    /// An element reference expands to itself. A whole-fixture reference expands to one reference
    /// per element, and to element 1 for a fixture that reports no elements. Returns `None` for a
    /// whole-fixture reference to an unknown fixture.
    pub fn element_refs(&self, fixture: &FixtureRef) -> Option<Vec<FixtureRef>> {
        if fixture.index.is_some() {
            return Some(vec![fixture.clone()]);
        }
        let element_count = u32::try_from(self.element_count(fixture.fixture_uid)?.max(1)).ok()?;
        Some(
            (1..=element_count)
                .map(|index| FixtureRef {
                    fixture_uid: fixture.fixture_uid,
                    index: Some(index),
                })
                .collect(),
        )
    }

    /// Returns a read guard over the parameter index for batch lookups.
    /// Use this when performing many lookups to avoid repeated lock acquisitions.
    pub fn parameter_index(&self) -> RwLockReadGuard<'_, ParameterIndex> {
        self.parameter_index.read().unwrap()
    }

    /// Adds a parameter entity for a given fixture element and attribute.
    pub fn add_parameter(
        &self,
        element_ref: FixtureRef,
        attribute: Attribute,
        parameter: Instance<Parameter>,
    ) {
        tracing::trace!(
            parameter = %parameter,
            ?attribute,
            fixture_uid = %element_ref.fixture_uid,
            element_index = ?element_ref.index,
            "Adding parameter for fixture element"
        );
        let parameters = self.parameter_map.get_mut(&element_ref);
        if let Some(mut parameter_vec) = parameters {
            parameter_vec.push(parameter);
        } else {
            self.parameter_map
                .insert(element_ref.clone(), vec![parameter]);
        }

        self.parameter_index
            .write()
            .unwrap()
            .insert(element_ref, attribute, parameter);
    }

    /// Removes a fixture and returns parameter entities for despawning.
    ///
    /// Cleans up all parameter_map and parameter_index entries
    /// associated with the fixture, returning the Parameter entity instances.
    pub fn remove_fixture(
        &mut self,
        uuid: &Uuid,
    ) -> Result<(Fixture, Vec<Instance<Parameter>>), DataStoreError<Fixture>> {
        let fixture = self.inner.remove(uuid)?;
        let removed_parameters = self.forget_fixture_parameters(&fixture);
        Ok((fixture, removed_parameters))
    }

    /// Drops the parameter map, parameter index and color path default entries of a fixture
    /// already taken out of the store, and returns its parameter entities for despawning.
    ///
    /// Lets a batch take fixtures out of the store first, so their IDs are free, and only
    /// forget their parameters once the batch is kept.
    pub fn forget_fixture_parameters(&mut self, fixture: &Fixture) -> Vec<Instance<Parameter>> {
        let uuid = fixture.identifiers.uid;
        let mut removed_parameters = Vec::new();
        for idx in 0..fixture.elements.len() {
            let element_ref = FixtureRef {
                fixture_uid: uuid,
                index: Some(idx as u32 + 1),
            };
            if let Some((_, params)) = self.parameter_map.remove(&element_ref) {
                removed_parameters.extend(params);
            }
        }
        self.parameter_index.write().unwrap().remove_fixture(uuid);
        self.color_path_defaults
            .retain(|fixture_ref, _| fixture_ref.fixture_uid != uuid);

        tracing::debug!(
            "Removed fixture {} with {} parameter entities",
            fixture.identifiers.id,
            removed_parameters.len()
        );
        removed_parameters
    }

    /// Removes all fixtures and returns parameter entities for despawning.
    pub fn clear_all(&mut self) -> Vec<Instance<Parameter>> {
        let fixture_uids: Vec<Uuid> = self.inner.iter().map(|entry| *entry.key()).collect();
        let mut removed_parameters = Vec::new();

        for fixture_uid in fixture_uids {
            match self.remove_fixture(&fixture_uid) {
                Ok((_fixture, parameters)) => removed_parameters.extend(parameters),
                Err(error) => tracing::warn!(
                    "Failed to remove fixture {} while clearing provider: {}",
                    fixture_uid,
                    error
                ),
            }
        }

        removed_parameters
    }
}

#[cfg(test)]
mod tests {
    use bevy_ecs::world::World;
    use nightfall_fixture_model::prelude::*;

    use super::*;

    fn parameter(attribute: Attribute) -> ParameterMetadata {
        ParameterMetadata {
            attribute,
            ..Default::default()
        }
    }

    fn fixture(uid: Uuid, attributes: Vec<Attribute>) -> Fixture {
        Fixture {
            identifiers: Identifiers {
                id: 1,
                uid,
                label: "fixture".to_owned(),
            },
            make: "test".to_owned(),
            model: "test".to_owned(),
            mode: "default".to_owned(),
            elements: vec![FixtureElement {
                label: "element".to_owned(),
                parameters: attributes.into_iter().map(parameter).collect(),
            }],
            ..Default::default()
        }
    }

    fn spawn_parameter(world: &mut World, attribute: Attribute) -> Instance<Parameter> {
        let entity = world
            .spawn(Parameter {
                metadata: ParameterMetadata {
                    attribute,
                    ..Default::default()
                },
                values: Default::default(),
            })
            .id();

        // SAFETY: entity was just spawned in this world with a Parameter component.
        unsafe { Instance::from_entity_unchecked(entity) }
    }

    #[test]
    fn logical_attribute_resolution_uses_native_attribute_when_present() {
        let uid = Uuid::new_v4();
        let mut provider = FixtureDataProviderExt::default();
        provider
            .inner
            .add(fixture(uid, vec![Attribute::Intensity]))
            .unwrap();

        let element_ref = FixtureRef {
            fixture_uid: uid,
            index: Some(1),
        };

        assert_eq!(
            provider.resolve_logical_attribute_for_element(&element_ref, &Attribute::Intensity),
            Some(Attribute::Intensity)
        );
    }

    #[test]
    fn logical_parameter_lookup_returns_concrete_parameter_instance() {
        let uid = Uuid::new_v4();
        let mut provider = FixtureDataProviderExt::default();
        provider
            .inner
            .add(fixture(uid, vec![Attribute::Intensity]))
            .unwrap();

        let element_ref = FixtureRef {
            fixture_uid: uid,
            index: Some(1),
        };
        let mut world = World::new();
        let parameter = spawn_parameter(&mut world, Attribute::Intensity);
        provider.add_parameter(element_ref.clone(), Attribute::Intensity, parameter);

        assert_eq!(
            provider.try_parameter_for_logical_attribute(&element_ref, &Attribute::Intensity),
            Some(ResolvedElementParameter {
                instance: parameter,
                attribute: Attribute::Intensity,
            })
        );
    }

    /// Patches one single-element fixture with the given parameters and indexes a parameter
    /// entity for each, returning the provider, the element and the entities in patch order.
    fn patched_element(
        world: &mut World,
        parameters: Vec<ParameterMetadata>,
    ) -> (FixtureDataProviderExt, FixtureRef, Vec<Instance<Parameter>>) {
        let uid = Uuid::new_v4();
        let mut provider = FixtureDataProviderExt::default();
        let mut patched = fixture(uid, Vec::new());
        patched.elements[0].parameters = parameters.clone();
        provider.inner.add(patched).unwrap();
        let element_ref = FixtureRef {
            fixture_uid: uid,
            index: Some(1),
        };
        let instances = parameters
            .into_iter()
            .map(|metadata| {
                let instance = spawn_parameter(world, metadata.attribute.clone());
                provider.add_parameter(element_ref.clone(), metadata.attribute, instance);
                instance
            })
            .collect();
        (provider, element_ref, instances)
    }

    /// Verifies red, green and blue drive the complementary flag of a CMY-only element, while
    /// attributes the element has resolve directly.
    #[test]
    fn value_targets_complement_rgb_onto_cmy_flags() {
        let mut world = World::new();
        let (provider, element_ref, instances) = patched_element(
            &mut world,
            vec![
                parameter(Attribute::Intensity),
                parameter(Attribute::Cyan),
                parameter(Attribute::Magenta),
                parameter(Attribute::Yellow),
            ],
        );

        for (requested, flag, instance) in [
            (Attribute::Red, Attribute::Cyan, instances[1]),
            (Attribute::Green, Attribute::Magenta, instances[2]),
            (Attribute::Blue, Attribute::Yellow, instances[3]),
        ] {
            assert_eq!(
                provider.try_value_target_for_attribute(&element_ref, &requested),
                Some(ResolvedValueTarget {
                    parameter: ResolvedElementParameter {
                        instance,
                        attribute: flag,
                    },
                    mapping: ValueMapping::Complement,
                })
            );
        }
        assert_eq!(
            provider
                .try_value_target_for_attribute(&element_ref, &Attribute::Cyan)
                .map(|target| target.mapping),
            Some(ValueMapping::Direct)
        );
        assert_eq!(
            provider.try_value_target_for_attribute(&element_ref, &Attribute::White),
            None
        );
    }

    /// Verifies elements with any additive primary, and additive CMY LEDs, are not translated.
    #[test]
    fn value_targets_leave_rgb_and_additive_cmy_elements_alone() {
        let mut world = World::new();
        let (hybrid, hybrid_ref, _) = patched_element(
            &mut world,
            vec![parameter(Attribute::Blue), parameter(Attribute::Cyan)],
        );
        assert_eq!(
            hybrid.try_value_target_for_attribute(&hybrid_ref, &Attribute::Red),
            None
        );

        let additive_cyan = ParameterMetadata {
            functions: vec![ParameterFunction {
                attribute: "ColorAdd_C".to_string(),
                ..Default::default()
            }],
            ..parameter(Attribute::Cyan)
        };
        let (leds, leds_ref, _) = patched_element(&mut world, vec![additive_cyan]);
        assert_eq!(
            leds.try_value_target_for_attribute(&leds_ref, &Attribute::Red),
            None
        );
    }

    /// Verifies a complement mirrors absolute and relative values across the flag's range.
    #[test]
    fn complement_mapping_mirrors_values() {
        let complement = |value| ValueMapping::Complement.apply(value, 0.0, 255.0);
        assert_eq!(
            complement(ParameterValue::AbsolutePercent { value: 1.0.into() }),
            ParameterValue::AbsolutePercent { value: 0.0.into() }
        );
        assert_eq!(
            complement(ParameterValue::AbsolutePercent { value: 0.25.into() }),
            ParameterValue::AbsolutePercent { value: 0.75.into() }
        );
        assert_eq!(
            complement(ParameterValue::Absolute { value: 55.0 }),
            ParameterValue::Absolute { value: 200.0 }
        );
        assert_eq!(
            complement(ParameterValue::RelativePercent { offset: 0.1.into() }),
            ParameterValue::RelativePercent {
                offset: (-0.1).into()
            }
        );
    }

    /// Verifies element defaults override fixture defaults and clear back to fallback behavior.
    #[test]
    fn color_path_defaults_use_element_override_then_fixture_fallback() {
        let uid = Uuid::new_v4();
        let mut provider = FixtureDataProviderExt::default();
        let fixture_ref = FixtureRef {
            fixture_uid: uid,
            index: None,
        };
        let element_ref = FixtureRef {
            fixture_uid: uid,
            index: Some(1),
        };

        provider.set_color_path_default(fixture_ref, Some(ColorPathId(2)));
        assert_eq!(
            provider.color_path_default_for_element(&element_ref),
            Some(ColorPathId(2))
        );

        provider.set_color_path_default(element_ref.clone(), Some(ColorPathId(3)));
        assert_eq!(
            provider.color_path_default_for_element(&element_ref),
            Some(ColorPathId(3))
        );

        provider.set_color_path_default(element_ref.clone(), None);
        assert_eq!(
            provider.color_path_default_for_element(&element_ref),
            Some(ColorPathId(2))
        );
    }
}
