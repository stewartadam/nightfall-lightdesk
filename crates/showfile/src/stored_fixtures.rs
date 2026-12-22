// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! How a show saves its patched fixtures: each fixture type once, and each patched fixture as
//! a reference to its type plus the settings that belong to that fixture alone.
//!
//! A type is the desk's parsed form of a fixture profile (elements, parameters, physical
//! data), so loading a show never parses a GDTF or OFL file again and a later parser change
//! can't alter a saved patch. Fixtures whose definitions are identical apart from their own
//! settings share one type. Runtime code keeps working with whole [`Fixture`] values; this
//! module only changes their persisted shape.

use nightfall::prelude::*;
use nightfall_dmx::prelude::ParameterValue;
use nightfall_fixture_model::prelude::ParameterMetadata;
use nightfall_fixtures::physical::FixturePhysical;
use nightfall_fixtures::placement::FixturePlacement;
use nightfall_fixtures::prelude::*;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Offset every fixture type stores; a patched fixture saves only offsets that differ from it.
const TYPE_OFFSET: ParameterValue = ParameterValue::Absolute { value: 0.0 };

/// Persisted fixture patch: the fixture types the show uses and the fixtures patched from them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredFixtures {
    /// Each fixture type the patch uses, once.
    pub(crate) types: Vec<StoredFixtureType>,
    /// Patched fixtures in fixture number order.
    pub(crate) patch: Vec<StoredPatchedFixture>,
}

/// One fixture type in the desk's parsed form, shared by every fixture patched from it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredFixtureType {
    /// Name of the fixture manufacturer.
    pub(crate) make: String,
    /// Fixture model.
    pub(crate) model: String,
    /// DMX mode name.
    pub(crate) mode: String,
    /// Fingerprint of the library revision the type was parsed from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) library_asset_etag: Option<String>,
    /// Built-in rendering and wiring layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) layout: Option<FixtureLayout>,
    /// Physical beam characteristics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) physical: Option<FixturePhysical>,
    /// Controllable elements, with every parameter offset at the type's own value.
    pub(crate) elements: Vec<FixtureElement>,
}

/// One patched fixture: its identity, its type and the settings that are its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredPatchedFixture {
    /// Fixture number, UID and label.
    pub(crate) identifiers: Identifiers,
    /// Index of the fixture's type in [`StoredFixtures::types`].
    #[serde(rename = "type")]
    pub(crate) fixture_type: usize,
    /// Position and rotation in the visualizer.
    #[serde(default)]
    pub(crate) placement: FixturePlacement,
    /// Rig file the fixture was imported from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) rig_source: Option<RigSource>,
    /// Output offsets that differ from the type's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) offsets: Vec<StoredParameterOffset>,
}

/// Output offset a patched fixture applies to one parameter of one element.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredParameterOffset {
    /// One-based element number.
    pub(crate) element: u32,
    /// One-based position of the parameter in its element. An element can hold several
    /// parameters with one attribute, so the position, not the attribute, names it.
    pub(crate) parameter: u32,
    /// Offset applied after merging and before clamping.
    pub(crate) offset: ParameterValue,
}

impl StoredFixtureType {
    /// Reports whether `fixture` was patched from this type: everything but its identity,
    /// placement, rig source and offsets matches.
    ///
    /// Compares in place rather than building the fixture's type, since saving runs this for
    /// every fixture against every type and large rigs hold megabytes of profile data.
    fn describes(&self, fixture: &Fixture) -> bool {
        self.make == fixture.make
            && self.model == fixture.model
            && self.mode == fixture.mode
            && self.library_asset_etag == fixture.library_asset_etag
            && self.layout == fixture.layout
            && self.physical == fixture.physical
            && self.elements.len() == fixture.elements.len()
            && self
                .elements
                .iter()
                .zip(&fixture.elements)
                .all(|(known, element)| {
                    known.label == element.label
                        && known.parameters.len() == element.parameters.len()
                        && known
                            .parameters
                            .iter()
                            .zip(&element.parameters)
                            .all(|(known, parameter)| same_apart_from_offset(known, parameter))
                })
    }

    /// Takes the type of `fixture`: everything but its identity, placement, rig source and
    /// offsets.
    fn of(fixture: &Fixture) -> Self {
        let mut elements = fixture.elements.clone();
        for parameter in elements
            .iter_mut()
            .flat_map(|element| element.parameters.iter_mut())
        {
            parameter.offset = TYPE_OFFSET;
        }
        Self {
            make: fixture.make.clone(),
            model: fixture.model.clone(),
            mode: fixture.mode.clone(),
            library_asset_etag: fixture.library_asset_etag.clone(),
            layout: fixture.layout,
            physical: fixture.physical.clone(),
            elements,
        }
    }
}

impl StoredFixtures {
    /// Splits whole fixtures into shared types and patched fixtures that refer to them.
    ///
    /// Fixtures whose types are identical share one entry, in order of first use. Fixtures
    /// keep their order.
    pub(crate) fn from_fixtures(fixtures: &[Fixture]) -> Self {
        let mut stored = Self::default();
        for fixture in fixtures {
            let index = match stored
                .types
                .iter()
                .position(|known| known.describes(fixture))
            {
                Some(index) => index,
                None => {
                    stored.types.push(StoredFixtureType::of(fixture));
                    stored.types.len() - 1
                }
            };
            stored.patch.push(StoredPatchedFixture {
                identifiers: fixture.identifiers.clone(),
                fixture_type: index,
                placement: fixture.placement.clone(),
                rig_source: fixture.rig_source.clone(),
                offsets: own_offsets(fixture),
            });
        }
        stored
    }

    /// Rebuilds whole fixtures from their types and own settings.
    ///
    /// Fails when a fixture names a type the list doesn't have. An offset for an element or
    /// parameter position its type doesn't have is dropped with a warning, so the rest of the show
    /// still loads.
    pub(crate) fn into_fixtures(self) -> Result<Vec<Fixture>, String> {
        self.patch
            .into_iter()
            .map(|patched| {
                let fixture_type = self.types.get(patched.fixture_type).ok_or_else(|| {
                    format!(
                        "fixture {} refers to fixture type {}, but the show has {} types",
                        patched.identifiers.id,
                        patched.fixture_type,
                        self.types.len()
                    )
                })?;
                let mut fixture = Fixture {
                    identifiers: patched.identifiers,
                    make: fixture_type.make.clone(),
                    model: fixture_type.model.clone(),
                    layout: fixture_type.layout,
                    mode: fixture_type.mode.clone(),
                    elements: fixture_type.elements.clone(),
                    physical: fixture_type.physical.clone(),
                    placement: patched.placement,
                    library_asset_etag: fixture_type.library_asset_etag.clone(),
                    rig_source: patched.rig_source,
                };
                for offset in patched.offsets {
                    apply_offset(&mut fixture, offset);
                }
                Ok(fixture)
            })
            .collect()
    }
}

/// Reports whether two parameters match in every field except their offset.
///
/// Destructures every field so a new field can't be left out of the comparison.
fn same_apart_from_offset(known: &ParameterMetadata, parameter: &ParameterMetadata) -> bool {
    let ParameterMetadata {
        dmx_slots,
        functions,
        default_dmx,
        highlight_dmx,
        resolution,
        attribute,
        native_unit,
        value_polarity,
        min,
        max,
        offset: _,
        is_inverted,
        is_snap,
        merge_type,
        scaled_by_intensity_masters,
    } = known;
    *dmx_slots == parameter.dmx_slots
        && *functions == parameter.functions
        && *default_dmx == parameter.default_dmx
        && *highlight_dmx == parameter.highlight_dmx
        && *resolution == parameter.resolution
        && *attribute == parameter.attribute
        && *native_unit == parameter.native_unit
        && *value_polarity == parameter.value_polarity
        && *min == parameter.min
        && *max == parameter.max
        && *is_inverted == parameter.is_inverted
        && *is_snap == parameter.is_snap
        && *merge_type == parameter.merge_type
        && *scaled_by_intensity_masters == parameter.scaled_by_intensity_masters
}

/// Lists the offsets of `fixture` that differ from the value its type stores.
fn own_offsets(fixture: &Fixture) -> Vec<StoredParameterOffset> {
    let mut offsets = Vec::new();
    for (index, element) in fixture.elements.iter().enumerate() {
        for (position, parameter) in element.parameters.iter().enumerate() {
            if parameter.offset != TYPE_OFFSET {
                offsets.push(StoredParameterOffset {
                    element: index as u32 + 1,
                    parameter: position as u32 + 1,
                    offset: parameter.offset,
                });
            }
        }
    }
    offsets
}

/// Sets a saved offset on the matching parameter of `fixture`, warning when there is none.
fn apply_offset(fixture: &mut Fixture, offset: StoredParameterOffset) {
    let parameter = (offset.element as usize)
        .checked_sub(1)
        .and_then(|index| fixture.elements.get_mut(index))
        .zip((offset.parameter as usize).checked_sub(1))
        .and_then(|(element, position)| element.parameters.get_mut(position));
    match parameter {
        Some(parameter) => parameter.offset = offset.offset,
        None => tracing::warn!(
            fixture = fixture.identifiers.id,
            element = offset.element,
            parameter = offset.parameter,
            "Dropped a saved offset for a parameter the fixture's type doesn't have"
        ),
    }
}

/// Writes patched fixtures in their persisted shape, for `#[serde(with)]`.
pub(crate) fn serialize<S: Serializer>(
    fixtures: &[Fixture],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    StoredFixtures::from_fixtures(fixtures).serialize(serializer)
}

/// Reads patched fixtures from their persisted shape, for `#[serde(with)]`.
pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Fixture>, D::Error> {
    StoredFixtures::deserialize(deserializer)?
        .into_fixtures()
        .map_err(serde::de::Error::custom)
}

#[cfg(test)]
mod tests {
    use nightfall_dmx::Percentage;
    use nightfall_dmx::prelude::Attribute;

    use super::*;

    /// Builds a fixture with `elements` elements, each holding a red and a green parameter.
    fn rgb_fixture(id: u32, elements: usize) -> Fixture {
        let parameter = |attribute| ParameterMetadata {
            attribute,
            ..Default::default()
        };
        Fixture {
            identifiers: Identifiers {
                id,
                uid: uuid::Uuid::new_v4(),
                label: format!("Bar {id}"),
            },
            make: "Generic".into(),
            model: "Bar".into(),
            mode: "RGB".into(),
            elements: (1..=elements)
                .map(|index| FixtureElement {
                    label: format!("Pixel {index}"),
                    parameters: vec![parameter(Attribute::Red), parameter(Attribute::Green)],
                })
                .collect(),
            library_asset_etag: Some("sha256:bar".into()),
            ..Default::default()
        }
    }

    /// Checks that fixtures of one type share a single stored type and that each keeps its own
    /// identity, placement and offsets through a save and load.
    #[test]
    fn fixtures_of_one_type_share_it_and_keep_their_own_settings() {
        let mut first = rgb_fixture(1, 3);
        let mut second = rgb_fixture(2, 3);
        second.placement.position.x = 4.0;
        second.elements[1].parameters[0].offset = ParameterValue::AbsolutePercent {
            value: Percentage::from(0.1),
        };
        first.rig_source = Some(RigSource {
            file_name: "stage.mvr".into(),
        });
        let fixtures = vec![first, second];

        let stored = StoredFixtures::from_fixtures(&fixtures);
        assert_eq!(stored.types.len(), 1);
        assert_eq!(stored.patch[0].fixture_type, 0);
        assert_eq!(stored.patch[1].fixture_type, 0);
        assert!(stored.patch[0].offsets.is_empty());
        assert_eq!(
            stored.patch[1].offsets,
            vec![StoredParameterOffset {
                element: 2,
                parameter: 1,
                offset: ParameterValue::AbsolutePercent {
                    value: Percentage::from(0.1),
                },
            }]
        );

        let json = serde_json::to_value(&stored).unwrap();
        let loaded = serde_json::from_value::<StoredFixtures>(json)
            .unwrap()
            .into_fixtures()
            .unwrap();
        assert_eq!(loaded.len(), 2);
        for (loaded, saved) in loaded.iter().zip(&fixtures) {
            assert_eq!(loaded.identifiers, saved.identifiers);
            assert_eq!(loaded.elements, saved.elements);
            assert_eq!(loaded.placement, saved.placement);
            assert_eq!(loaded.rig_source, saved.rig_source);
            assert_eq!(loaded.library_asset_etag, saved.library_asset_etag);
        }
    }

    /// Checks that fixtures with the same make, model and mode but different definitions are
    /// stored as separate types, so neither loads with the other's parameters.
    #[test]
    fn different_definitions_with_one_name_stay_separate_types() {
        let fixtures = vec![rgb_fixture(1, 3), rgb_fixture(2, 4), rgb_fixture(3, 3)];

        let stored = StoredFixtures::from_fixtures(&fixtures);
        assert_eq!(stored.types.len(), 2);
        let types: Vec<_> = stored
            .patch
            .iter()
            .map(|fixture| fixture.fixture_type)
            .collect();
        assert_eq!(types, vec![0, 1, 0]);

        let loaded = stored.into_fixtures().unwrap();
        assert_eq!(loaded[1].elements.len(), 4);
    }

    /// Checks that offsets on two parameters of one element with the same attribute each come
    /// back on their own parameter.
    #[test]
    fn offsets_on_parameters_sharing_an_attribute_keep_their_parameter() {
        let mut fixture = rgb_fixture(1, 1);
        fixture.elements[0].parameters[1].attribute = Attribute::Red;
        fixture.elements[0].parameters[0].offset = ParameterValue::Absolute { value: 10.0 };
        fixture.elements[0].parameters[1].offset = ParameterValue::Absolute { value: 20.0 };

        let loaded = StoredFixtures::from_fixtures(std::slice::from_ref(&fixture))
            .into_fixtures()
            .unwrap();
        assert_eq!(loaded[0].elements, fixture.elements);
    }

    /// Checks that a fixture naming a type the show doesn't have fails the load instead of
    /// loading with a wrong or empty definition.
    #[test]
    fn missing_type_fails_the_load() {
        let mut stored = StoredFixtures::from_fixtures(&[rgb_fixture(1, 1)]);
        stored.patch[0].fixture_type = 5;
        let error = stored.into_fixtures().unwrap_err();
        assert!(error.contains("fixture type 5"), "{error}");
    }

    /// Checks that an offset for an element its type lacks is dropped and the fixture still
    /// loads.
    #[test]
    fn offset_for_a_missing_element_is_dropped() {
        let mut stored = StoredFixtures::from_fixtures(&[rgb_fixture(1, 1)]);
        stored.patch[0].offsets.push(StoredParameterOffset {
            element: 9,
            parameter: 1,
            offset: ParameterValue::Absolute { value: 3.0 },
        });
        let loaded = stored.into_fixtures().unwrap();
        assert_eq!(loaded[0].elements[0].parameters[0].offset, TYPE_OFFSET);
    }
}
