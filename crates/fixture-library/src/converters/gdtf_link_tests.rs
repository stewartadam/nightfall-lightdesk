// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Mode master, relation, DMX profile and channel-set physical conversion tests.

use nightfall_dmx::prelude::Attribute;
use nightfall_fixture_model::prelude::*;
use nightfall_fixtures::prelude::*;

use super::gdtf_resolve::GdtfDiagnostic;
use crate::testing::invariants::check_invariants;
use crate::testing::{BreakSpec, ChannelSpec, FunctionSpec, GdtfBuilder, GeometrySpec, ModeSpec};

/// Converts the first mode, asserting invariants, and returns the fixture with its diagnostics.
fn convert(builder: &GdtfBuilder) -> (Fixture, Vec<GdtfDiagnostic>) {
    let dir = tempfile::tempdir().unwrap();
    let metadata = builder.write_metadata(dir.path());
    let mut gdtf = metadata.reparse().unwrap();
    let mode = metadata.modes[0].clone();
    let converted = super::gdtf::convert_gdtf_mode(&mut gdtf, &metadata, &mode, 1).unwrap();
    assert_eq!(
        check_invariants(&converted.fixture, converted.geometry.as_ref()),
        vec![]
    );
    (converted.fixture, converted.diagnostics)
}

/// Returns the parameter of `element` with `attribute`.
fn parameter<'a>(
    fixture: &'a Fixture,
    element: &str,
    attribute: &Attribute,
) -> &'a ParameterMetadata {
    fixture
        .elements
        .iter()
        .find(|candidate| candidate.label == element)
        .and_then(|element| {
            element
                .parameters
                .iter()
                .find(|parameter| &parameter.attribute == attribute)
        })
        .unwrap_or_else(|| panic!("{element} has no {attribute:?} parameter"))
}

/// Verifies functions under different mode master conditions each span the
/// channel and carry their master's DMX range.
#[test]
fn mode_master_functions_range_per_condition() {
    let builder = GdtfBuilder::new("Test", "Modes")
        .geometry(GeometrySpec::generic("Base"))
        .mode(
            ModeSpec::new("Mode", "Base")
                .channel(ChannelSpec::new("Base", "Control", &[1]))
                .channel(
                    ChannelSpec::new("Base", "Shutter1", &[2])
                        .function(FunctionSpec::new("Shutter1").named("Open").mode_master(
                            "Base_Control",
                            0,
                            127,
                        ))
                        .function(
                            FunctionSpec::new("Shutter1")
                                .named("Closed")
                                .from_dmx(200)
                                .mode_master("Base_Control", 0, 127),
                        )
                        .function(
                            FunctionSpec::new("Shutter1Strobe")
                                .named("Strobe")
                                .physical(1.0, 25.0)
                                .mode_master("Base_Control", 128, 255),
                        ),
                ),
        );
    let (fixture, diagnostics) = convert(&builder);
    assert_eq!(diagnostics, vec![]);
    let shutter = parameter(&fixture, "Base", &Attribute::StrobeShutter);
    type Range<'a> = (&'a str, u32, u32, Option<(u32, u32)>);
    let ranges: Vec<Range> = shutter
        .functions
        .iter()
        .map(|function| {
            (
                function.name.as_str(),
                function.dmx_from,
                function.dmx_to,
                function
                    .mode_master
                    .as_ref()
                    .map(|master| (master.dmx_from, master.dmx_to)),
            )
        })
        .collect();
    assert_eq!(
        ranges,
        [
            ("Open", 0, 199, Some((0, 127))),
            ("Strobe", 0, 255, Some((128, 255))),
            ("Closed", 200, 255, Some((0, 127))),
        ]
    );
    let master = &shutter.functions[0].mode_master.as_ref().unwrap().master;
    assert_eq!(
        master,
        &ElementParameterRef {
            element: 0,
            attribute: Attribute::Custom {
                label: "Control".to_string()
            },
        }
    );
}

/// Verifies a relation from a body dimmer to a templated pixel color links
/// every pixel instance to the single body dimmer.
#[test]
fn relations_link_every_template_instance_to_a_shared_master() {
    let builder = GdtfBuilder::new("Test", "Bar")
        .geometry(
            GeometrySpec::generic("Body")
                .child(GeometrySpec::reference("Pixel 1", "Pixel", &[(1, 2)]))
                .child(GeometrySpec::reference("Pixel 2", "Pixel", &[(1, 3)])),
        )
        .geometry(GeometrySpec::beam("Pixel"))
        .mode(
            ModeSpec::new("Mode", "Body")
                .channel(ChannelSpec::virtual_channel("Body", "Dimmer"))
                .channel(
                    ChannelSpec::new("Pixel", "ColorAdd_R", &[1]).on_break(BreakSpec::Overwrite),
                )
                .relation(
                    "Body_Dimmer",
                    "Pixel_ColorAdd_R.ColorAdd_R.ColorAdd_R",
                    "Multiply",
                ),
        );
    let (fixture, diagnostics) = convert(&builder);
    assert_eq!(diagnostics, vec![]);
    let body = fixture
        .elements
        .iter()
        .position(|element| element.label == "Body")
        .unwrap() as u32;
    for pixel in ["Pixel 1", "Pixel 2"] {
        let red = parameter(&fixture, pixel, &Attribute::Red);
        assert_eq!(
            red.functions[0].relations,
            vec![FunctionRelation {
                master: ElementParameterRef {
                    element: body,
                    attribute: Attribute::Intensity,
                },
                kind: RelationKind::Multiply,
            }],
            "{pixel}"
        );
    }
    assert!(
        parameter(&fixture, "Body", &Attribute::Intensity).functions[0]
            .relations
            .is_empty()
    );
}

/// Verifies a mode master inside a template resolves to the same reference's channel.
#[test]
fn template_mode_masters_stay_within_their_reference() {
    let builder = GdtfBuilder::new("Test", "Cells")
        .geometry(
            GeometrySpec::generic("Body")
                .child(GeometrySpec::reference("Cell 1", "Cell", &[(1, 1)]))
                .child(GeometrySpec::reference("Cell 2", "Cell", &[(1, 3)])),
        )
        .geometry(GeometrySpec::beam("Cell"))
        .mode(
            ModeSpec::new("Mode", "Body")
                .channel(ChannelSpec::new("Cell", "Control", &[1]).on_break(BreakSpec::Overwrite))
                .channel(
                    ChannelSpec::new("Cell", "Dimmer", &[2])
                        .on_break(BreakSpec::Overwrite)
                        .function(FunctionSpec::new("Dimmer").mode_master("Cell_Control", 0, 9)),
                ),
        );
    let (fixture, _) = convert(&builder);
    for (index, element) in fixture.elements.iter().enumerate() {
        let dimmer = parameter(&fixture, &element.label, &Attribute::Intensity);
        let master = &dimmer.functions[0].mode_master.as_ref().unwrap().master;
        assert_eq!(master.element, index as u32, "{}", element.label);
    }
}

/// Verifies DMX profiles and channel-set physical overrides are carried on functions.
#[test]
fn profiles_and_set_physical_ranges_are_kept() {
    let builder = GdtfBuilder::new("Test", "Profiles")
        .dmx_profile("Square", &[[0.0, 0.0, 0.0, 0.01, 0.0]])
        .geometry(GeometrySpec::generic("Base"))
        .mode(
            ModeSpec::new("Mode", "Base").channel(
                ChannelSpec::new("Base", "Dimmer", &[1]).function(
                    FunctionSpec::new("Dimmer")
                        .dmx_profile("Square")
                        .physical_set("Low", 0, 0.0, 0.2)
                        .set("Rest", 128, None),
                ),
            ),
        );
    let (fixture, _) = convert(&builder);
    let function = &parameter(&fixture, "Base", &Attribute::Intensity).functions[0];
    assert_eq!(
        function.profile,
        vec![ProfilePoint {
            dmx_percent: 0.0,
            cfc0: 0.0,
            cfc1: 0.0,
            cfc2: 0.01,
            cfc3: 0.0,
        }]
    );
    assert_eq!(evaluate_profile(&function.profile, 50.0), 25.0);
    assert_eq!(
        (function.sets[0].physical_from, function.sets[0].physical_to),
        (Some(0.0), Some(0.2))
    );
    assert_eq!(
        (function.sets[1].physical_from, function.sets[1].physical_to),
        (None, None)
    );
}

/// Verifies links to channels that produced no parameter are dropped with a diagnostic.
#[test]
fn unresolved_links_are_reported() {
    let builder =
        GdtfBuilder::new("Test", "Dangling")
            .geometry(GeometrySpec::generic("Base").child(GeometrySpec::generic("Detached")))
            .geometry(GeometrySpec::generic("Elsewhere"))
            .mode(
                ModeSpec::new("Mode", "Base")
                    .channel(ChannelSpec::virtual_channel("Elsewhere", "Control"))
                    .channel(ChannelSpec::new("Base", "Dimmer", &[1]).function(
                        FunctionSpec::new("Dimmer").mode_master("Elsewhere_Control", 0, 9),
                    )),
            );
    let (fixture, diagnostics) = convert(&builder);
    assert!(
        parameter(&fixture, "Base", &Attribute::Intensity).functions[0]
            .mode_master
            .is_none()
    );
    assert!(diagnostics.contains(&GdtfDiagnostic::UnresolvedLink {
        link: "Elsewhere_Control".to_string()
    }));
}

/// Verifies an unconditional function gives way to conditional functions
/// that start after it, instead of running to the channel maximum.
#[test]
fn unconditional_functions_end_where_conditional_ones_start() {
    let builder = GdtfBuilder::new("Test", "Mixed")
        .geometry(GeometrySpec::generic("Base"))
        .mode(
            ModeSpec::new("Mode", "Base")
                .channel(ChannelSpec::new("Base", "Control", &[1]))
                .channel(
                    ChannelSpec::new("Base", "Shutter1", &[2])
                        .function(FunctionSpec::new("Shutter1").named("Closed"))
                        .function(FunctionSpec::new("Shutter1").named("Open").from_dmx(32))
                        .function(
                            FunctionSpec::new("Shutter1Strobe")
                                .named("Strobe")
                                .from_dmx(64)
                                .mode_master("Base_Control", 0, 9),
                        )
                        .function(
                            FunctionSpec::new("Shutter1StrobePulse")
                                .named("Pulse")
                                .from_dmx(64)
                                .mode_master("Base_Control", 10, 19),
                        ),
                ),
        );
    let (fixture, _) = convert(&builder);
    let ranges: Vec<(&str, u32, u32)> = parameter(&fixture, "Base", &Attribute::StrobeShutter)
        .functions
        .iter()
        .map(|function| (function.name.as_str(), function.dmx_from, function.dmx_to))
        .collect();
    assert_eq!(
        ranges,
        [
            ("Closed", 0, 31),
            ("Open", 32, 63),
            ("Strobe", 64, 255),
            ("Pulse", 64, 255),
        ]
    );
}

/// Verifies a relation naming a channel demoted for sharing another
/// channel's slots links to the channel that owns them, which is what the
/// fixture receives.
#[test]
fn links_to_shared_slot_copies_resolve_to_the_owner() {
    let builder = GdtfBuilder::new("Test", "Mirror")
        .geometry(
            GeometrySpec::generic("Body")
                .child(GeometrySpec::beam("Cell A"))
                .child(GeometrySpec::beam("Cell B")),
        )
        .mode(
            ModeSpec::new("Mode", "Body")
                .channel(ChannelSpec::new("Cell A", "Dimmer", &[1]))
                .channel(ChannelSpec::new("Cell B", "Dimmer", &[1]))
                .channel(ChannelSpec::new("Cell B", "ColorAdd_R", &[2]))
                .relation(
                    "Cell B_Dimmer",
                    "Cell B_ColorAdd_R.ColorAdd_R.ColorAdd_R",
                    "Multiply",
                ),
        );
    let (fixture, _) = convert(&builder);
    let owner = fixture
        .elements
        .iter()
        .position(|element| element.label == "Cell A")
        .unwrap() as u32;
    let red = parameter(&fixture, "Cell B", &Attribute::Red);
    assert_eq!(red.functions[0].relations[0].master.element, owner);
    let copy = parameter(&fixture, "Cell B", &Attribute::Intensity);
    assert_eq!(copy.dmx_slots, DmxSlots::Virtual);
    assert!(
        !copy.scaled_by_intensity_masters,
        "the copy mirrors the owner's dimmer"
    );
}

/// Verifies masters scale each light path once: virtual dimmers that follow
/// another dimmer stop responding to masters, while a root virtual dimmer
/// and a physical dimmer keep responding.
#[test]
fn virtual_dimmers_respond_to_masters_once_per_path() {
    let bar = |body_offsets: Option<&[i32]>| {
        let body = match body_offsets {
            Some(offsets) => ChannelSpec::new("Body", "Dimmer", offsets),
            None => ChannelSpec::virtual_channel("Body", "Dimmer"),
        };
        GdtfBuilder::new("Test", "Bar")
            .geometry(GeometrySpec::generic("Body").child(GeometrySpec::beam("Pixel")))
            .mode(
                ModeSpec::new("Mode", "Body")
                    .channel(body)
                    .channel(ChannelSpec::virtual_channel("Pixel", "Dimmer"))
                    .channel(ChannelSpec::new("Pixel", "ColorAdd_R", &[2]))
                    .relation("Body_Dimmer", "Pixel_Dimmer.Dimmer.Dimmer", "Multiply")
                    .relation(
                        "Pixel_Dimmer",
                        "Pixel_ColorAdd_R.ColorAdd_R.ColorAdd_R",
                        "Multiply",
                    ),
            )
    };
    let mastered = |fixture: &Fixture, element: &str| {
        parameter(fixture, element, &Attribute::Intensity).scaled_by_intensity_masters
    };

    let (virtual_root, _) = convert(&bar(None));
    assert!(mastered(&virtual_root, "Body"), "chain root responds");
    assert!(!mastered(&virtual_root, "Pixel"), "follower does not");

    let (physical_root, _) = convert(&bar(Some(&[1])));
    assert!(mastered(&physical_root, "Body"), "physical dimmer responds");
    assert!(!mastered(&physical_root, "Pixel"), "follower does not");
}

/// Verifies a root virtual dimmer gives up master response only when a
/// physical dimmer's geometry covers the channels it masters, so a separate
/// light path such as a decorative ring keeps responding to masters.
#[test]
fn root_virtual_dimmers_on_a_separate_path_keep_master_response() {
    let builder = GdtfBuilder::new("Test", "Ringed")
        .geometry(
            GeometrySpec::generic("Head")
                .child(GeometrySpec::beam("Beam").child(GeometrySpec::beam("Cell")))
                .child(GeometrySpec::beam("Ring")),
        )
        .mode(
            ModeSpec::new("Mode", "Head")
                .channel(ChannelSpec::new("Beam", "Dimmer", &[1]))
                .channel(ChannelSpec::virtual_channel("Cell", "Dimmer"))
                .channel(ChannelSpec::new("Cell", "ColorAdd_R", &[2]))
                .channel(ChannelSpec::virtual_channel("Ring", "Dimmer"))
                .channel(ChannelSpec::new("Ring", "ColorAdd_R", &[3]))
                .relation(
                    "Cell_Dimmer",
                    "Cell_ColorAdd_R.ColorAdd_R.ColorAdd_R",
                    "Multiply",
                )
                .relation(
                    "Ring_Dimmer",
                    "Ring_ColorAdd_R.ColorAdd_R.ColorAdd_R",
                    "Multiply",
                ),
        );
    let (fixture, _) = convert(&builder);
    let mastered = |element: &str| {
        parameter(&fixture, element, &Attribute::Intensity).scaled_by_intensity_masters
    };
    assert!(mastered("Beam"), "physical dimmer responds");
    assert!(
        !mastered("Cell"),
        "the beam dimmer already scales the cell below it"
    );
    assert!(mastered("Ring"), "the ring is outside the beam dimmer");
}

/// Verifies a virtual dimmer that masters no channel keeps responding to
/// masters in a fixture with a physical dimmer: no light path is covered.
#[test]
fn virtual_dimmers_mastering_nothing_keep_master_response() {
    let builder = GdtfBuilder::new("Test", "Unlinked")
        .geometry(GeometrySpec::generic("Head").child(GeometrySpec::beam("Beam")))
        .mode(
            ModeSpec::new("Mode", "Head")
                .channel(ChannelSpec::new("Head", "Dimmer", &[1]))
                .channel(ChannelSpec::virtual_channel("Beam", "Dimmer"))
                .channel(ChannelSpec::new("Beam", "ColorAdd_R", &[2])),
        );
    let (fixture, _) = convert(&builder);
    assert!(parameter(&fixture, "Beam", &Attribute::Intensity).scaled_by_intensity_masters);
}

/// Builds a two-lens blinder like the ROXX CLUSTER B2-FC: a master dimmer on
/// the body and, on each lens below it, a dimmer and red channel of its own,
/// with no relation between them in the profile.
fn nested_dimmer_blinder() -> GdtfBuilder {
    GdtfBuilder::new("Test", "Blinder")
        .geometry(
            GeometrySpec::generic("Body")
                .child(GeometrySpec::beam("Lens 1"))
                .child(GeometrySpec::beam("Lens 2")),
        )
        .mode(
            ModeSpec::new("Mode", "Body")
                .channel(ChannelSpec::new("Body", "Dimmer", &[1]))
                .channel(ChannelSpec::new("Lens 1", "Dimmer", &[2]))
                .channel(ChannelSpec::new("Lens 1", "ColorAdd_R", &[3]))
                .channel(ChannelSpec::new("Lens 2", "Dimmer", &[4]))
                .channel(ChannelSpec::new("Lens 2", "ColorAdd_R", &[5])),
        )
}

/// Returns the model's inputs with the body master at `master` and every lens
/// channel at full, in the model's parameter order.
fn blinder_inputs(fixture: &Fixture, master: f32) -> Vec<Option<f32>> {
    fixture
        .elements
        .iter()
        .flat_map(|element| {
            let level = if element.label == "Body" {
                master
            } else {
                255.0
            };
            element.parameters.iter().map(move |_| Some(level))
        })
        .collect()
}

/// Builds the linked evaluation model of a converted fixture.
fn linked_model(fixture: &Fixture) -> FixtureModel {
    FixtureModel::new(
        fixture
            .elements
            .iter()
            .map(|element| element.parameters.clone()),
        true,
    )
}

/// Verifies a master dimmer on a body scales cell dimmers below it, as on a
/// multi-cell blinder whose profile states no relation: each cell dimmer
/// follows the master, so a closed master darkens cells left at full and a
/// half-open master halves them.
#[test]
fn nested_physical_dimmers_follow_the_dimmer_above_them() {
    let (fixture, diagnostics) = convert(&nested_dimmer_blinder());
    assert_eq!(diagnostics, vec![]);
    let body = fixture
        .elements
        .iter()
        .position(|element| element.label == "Body")
        .unwrap() as u32;
    for lens in ["Lens 1", "Lens 2"] {
        assert_eq!(
            parameter(&fixture, lens, &Attribute::Intensity).functions[0].relations,
            vec![FunctionRelation {
                master: ElementParameterRef {
                    element: body,
                    attribute: Attribute::Intensity,
                },
                kind: RelationKind::Multiply,
            }],
            "{lens}"
        );
    }
    assert!(
        parameter(&fixture, "Body", &Attribute::Intensity).functions[0]
            .relations
            .is_empty()
    );

    let model = linked_model(&fixture);
    let dimmers: Vec<usize> = (0..model.len())
        .filter(|&index| model.parameters()[index].attribute == Attribute::Intensity)
        .collect();
    let mut evaluator = FixtureEvaluator::new(model);
    /// Returns the level of every dimmer with the master at `master`.
    fn dimmer_levels(
        evaluator: &mut FixtureEvaluator,
        dimmers: &[usize],
        inputs: &[Option<f32>],
    ) -> Vec<f32> {
        let readings = evaluator.read(inputs);
        dimmers
            .iter()
            .map(|&index| readings[index].unwrap().level)
            .collect()
    }

    let closed = dimmer_levels(&mut evaluator, &dimmers, &blinder_inputs(&fixture, 0.0));
    assert_eq!(
        closed,
        vec![0.0, 0.0, 0.0],
        "a closed master darkens every lens"
    );
    assert_eq!(evaluator.fixture_dimmer_level(), Some(0.0));

    let half = dimmer_levels(&mut evaluator, &dimmers, &blinder_inputs(&fixture, 127.5));
    for level in half {
        assert!(
            (level - 0.5).abs() < 0.01,
            "master and lenses at half: {level}"
        );
    }
}

/// Verifies the relations added between nested real dimmers leave the DMX the
/// console sends untouched: the fixture applies them itself, so the console
/// passes every value through as programmed, closed master and all.
#[test]
fn nested_dimmer_relations_leave_console_output_unchanged() {
    let (fixture, _) = convert(&nested_dimmer_blinder());
    let model = linked_model(&fixture);
    assert!(!model.has_relations(RelationScope::Console));
    assert!(model.has_relations(RelationScope::Fixture));
    let mut evaluator = FixtureEvaluator::new(model);
    for master in [0.0, 128.0, 255.0] {
        let inputs = blinder_inputs(&fixture, master);
        assert_eq!(
            evaluator.resolve(RelationScope::Console, &inputs),
            inputs.as_slice(),
            "master at {master}"
        );
    }
}

/// Verifies a cell dimmer whose profile names its own relation keeps only
/// that relation instead of also following the dimmer above it.
#[test]
fn declared_dimmer_relations_are_not_doubled() {
    let builder = GdtfBuilder::new("Test", "Declared")
        .geometry(GeometrySpec::generic("Body").child(GeometrySpec::beam("Lens")))
        .mode(
            ModeSpec::new("Mode", "Body")
                .channel(ChannelSpec::new("Body", "Dimmer", &[1]))
                .channel(ChannelSpec::virtual_channel("Body", "Control1"))
                .channel(ChannelSpec::new("Lens", "Dimmer", &[2]))
                .relation("Body_Control1", "Lens_Dimmer.Dimmer.Dimmer", "Override"),
        );
    let (fixture, _) = convert(&builder);
    let relations = &parameter(&fixture, "Lens", &Attribute::Intensity).functions[0].relations;
    assert_eq!(relations.len(), 1);
    assert_eq!(relations[0].kind, RelationKind::Override);
}
