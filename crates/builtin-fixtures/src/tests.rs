// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Tests of the shipped built-in fixture types.

use std::collections::HashSet;

use nightfall_dmx::DmxValueResolution;
use nightfall_dmx::prelude::{Attribute, ParameterUnit};
use nightfall_fixture_model::prelude::{DmxSlots, MergeStrategy, PhysicalUnit};
use nightfall_fixtures::prelude::{AxisType, Fixture, GeometryType};

use super::*;

/// Calculates the non-virtual DMX footprint of a built-in fixture profile.
fn footprint(fixture: &Fixture) -> u16 {
    fixture
        .elements
        .iter()
        .flat_map(|element| element.parameters.iter())
        .filter(|parameter| parameter.dmx_break().is_some())
        .map(|parameter| parameter.resolution.channel_width())
        .sum()
}

/// Asserts that a strobe white segment is one patched dimmer merged highest-takes-precedence,
/// the way manufacturer profiles such as the Chauvet Color STRIKE M describe their white
/// strobe tubes, with no virtual dimmer or white color channel.
fn assert_white_segment_is_htp_dimmer(element: &nightfall_fixtures::prelude::FixtureElement) {
    let [parameter] = element.parameters.as_slice() else {
        panic!(
            "{} should have exactly one parameter, got {}",
            element.label,
            element.parameters.len()
        );
    };
    assert_eq!(parameter.attribute, Attribute::Intensity);
    assert!(
        parameter.dmx_break().is_some(),
        "{} dimmer should be patched",
        element.label
    );
    assert_eq!(parameter.merge_type, MergeStrategy::HTP);
}

/// Verifies every generic pixel profile preserves its element count, footprint, and channel order.
#[test]
fn generic_pixel_profiles_preserve_structure_and_channel_order() {
    let rgbw_bar = create_builtin_fixture(1, "Generic", "12-segment RGBW Bar", "")
        .expect("generic RGBW bar should be available");
    assert_eq!(rgbw_bar.elements.len(), 12);
    assert_eq!(footprint(&rgbw_bar), 48);
    assert_eq!(rgbw_bar.elements[0].label, "Pixel 1");
    assert_eq!(rgbw_bar.elements[11].label, "Pixel 12");
    assert_eq!(
        rgbw_bar.elements[0]
            .parameters
            .iter()
            .map(|parameter| &parameter.attribute)
            .collect::<Vec<_>>(),
        vec![
            &Attribute::Intensity,
            &Attribute::Red,
            &Attribute::Green,
            &Attribute::Blue,
            &Attribute::White,
        ]
    );

    let rgb_tape = create_builtin_fixture(2, "Generic", "RGBPixelTape 180ch", "")
        .expect("generic 180-channel RGB tape should be available");
    assert_eq!(rgb_tape.elements.len(), 60);
    assert_eq!(footprint(&rgb_tape), 180);
    assert_eq!(rgb_tape.elements[0].label, "Pixel 1");
    assert_eq!(rgb_tape.elements[59].label, "Pixel 60");
    assert_eq!(
        rgb_tape.elements[0]
            .parameters
            .iter()
            .map(|parameter| &parameter.attribute)
            .collect::<Vec<_>>(),
        vec![
            &Attribute::Intensity,
            &Attribute::Red,
            &Attribute::Green,
            &Attribute::Blue,
        ]
    );

    let rgb_tape_40 = create_builtin_fixture(3, "Generic", "RGBPixelTape 120ch RGB", "")
        .expect("generic 120-channel RGB tape should be available");
    assert_eq!(rgb_tape_40.elements.len(), 40);
    assert_eq!(footprint(&rgb_tape_40), 120);
    assert_eq!(rgb_tape_40.elements[0].label, "Pixel 1");
    assert_eq!(rgb_tape_40.elements[39].label, "Pixel 40");
    assert_eq!(
        rgb_tape_40.elements[0]
            .parameters
            .iter()
            .map(|parameter| &parameter.attribute)
            .collect::<Vec<_>>(),
        vec![
            &Attribute::Intensity,
            &Attribute::Red,
            &Attribute::Green,
            &Attribute::Blue,
        ]
    );
}

/// Verifies the generic moving head drives its Head (intensity, tilt, color, zoom) as element 1
/// and pans a separate Yoke element, keeping the ten-channel footprint and 16-bit pan and tilt.
#[test]
fn generic_moving_head_pans_its_yoke_and_keeps_channel_order() {
    let fixture = create_builtin_fixture(1, "Generic", "Moving Head RGBW", "")
        .expect("generic moving head should be available");
    let labels: Vec<_> = fixture.elements.iter().map(|e| e.label.as_str()).collect();
    assert_eq!(labels, ["Head", "Yoke"]);
    assert_eq!(footprint(&fixture), 10);

    let head = &fixture.elements[0].parameters;
    assert_eq!(
        head.iter()
            .map(|parameter| &parameter.attribute)
            .collect::<Vec<_>>(),
        vec![
            &Attribute::Intensity,
            &Attribute::Tilt,
            &Attribute::Red,
            &Attribute::Green,
            &Attribute::Blue,
            &Attribute::White,
            &Attribute::Zoom,
        ]
    );
    assert_eq!(head[1].resolution, DmxValueResolution::Fine);

    let yoke = &fixture.elements[1].parameters;
    assert_eq!(yoke.len(), 1);
    assert_eq!(yoke[0].attribute, Attribute::Pan);
    assert_eq!(yoke[0].resolution, DmxValueResolution::Fine);
}

/// Verifies both moving heads put Head first in their element list, so a selection of element 1
/// still reaches the lamp, color and tilt, and that pan and tilt each turn their own joint.
#[test]
fn moving_heads_list_the_head_first_and_joint_pan_and_tilt() {
    for model in ["Moving Head RGBW", "Moving Head Spot 16ch"] {
        let profile = builtin_fixture_profiles()
            .iter()
            .find(|profile| profile.model == model)
            .expect("moving head should be built in");
        for mode in profile.mode_names() {
            let fixture = profile
                .create_fixture(1, &mode)
                .expect("mode should instantiate");
            let labels: Vec<_> = fixture.elements.iter().map(|e| e.label.as_str()).collect();
            assert_eq!(labels, ["Head", "Yoke"], "{model} {mode}");
            let geometry = profile.geometry(&mode).expect("mode should have geometry");
            for (joint, axis) in [("Yoke", AxisType::Pan), ("Head", AxisType::Tilt)] {
                let node = geometry
                    .nodes
                    .iter()
                    .find(|node| node.name == joint)
                    .unwrap_or_else(|| panic!("{model} {mode} should have {joint}"));
                assert_eq!(node.axes, [axis], "{model} {mode}: {joint}");
                assert_eq!(node.controlled_element.as_deref(), Some(joint));
            }
        }
    }
}

/// Verifies the GRB pixel tape profile has 40 elements and 120 non-virtual DMX channels.
#[test]
fn grb_pixel_tape_profile_matches_120_channel_order() {
    let fixture = create_builtin_fixture(1, "Generic", "RGBPixelTape 120ch GRB", "GRB")
        .expect("GRB pixel tape should be available");

    assert_eq!(fixture.elements.len(), 40);
    assert_eq!(footprint(&fixture), 120);
    assert_eq!(fixture.elements[0].label, "Pixel 1");
    assert_eq!(fixture.elements[39].label, "Pixel 40");
    assert_eq!(
        fixture.elements[0]
            .parameters
            .iter()
            .map(|parameter| &parameter.attribute)
            .collect::<Vec<_>>(),
        vec![
            &Attribute::Intensity,
            &Attribute::Green,
            &Attribute::Red,
            &Attribute::Blue,
        ]
    );
}

/// Verifies that the strobe matrix element order and non-virtual footprint match the fixture profile.
#[test]
fn strobe_matrix_profile_matches_308_channel_order() {
    let fixture = create_builtin_fixture(1, "Generic", "Strobe Matrix", "308ch").unwrap();

    assert_eq!(fixture.elements.len(), 115);
    assert_eq!(footprint(&fixture), 308);
    assert_eq!(fixture.elements[0].label, "Tilt Axis");
    assert_eq!(fixture.elements[1].label, "Rotation Speed");
    assert_eq!(fixture.elements[2].label, "Reset");
    assert_eq!(fixture.elements[3].label, "Strobe Dimmer 1");
    assert_eq!(fixture.elements[18].label, "Strobe Dimmer 16");
    assert_eq!(fixture.elements[19].label, "RGB Pixel 1");
    assert_eq!(fixture.elements[114].label, "RGB Pixel 96");
    for element in &fixture.elements[3..=18] {
        assert_white_segment_is_htp_dimmer(element);
    }
}

/// Verifies the 312-channel variant has 20 white segments and no firmware strobe channels.
#[test]
fn strobe_matrix_profile_matches_312_channel_order() {
    let fixture = create_builtin_fixture(1, "Generic", "Strobe Matrix", "312ch").unwrap();

    assert_eq!(fixture.elements.len(), 119);
    assert_eq!(footprint(&fixture), 312);
    assert_eq!(fixture.elements[3].label, "Strobe Dimmer 1");
    assert_eq!(fixture.elements[22].label, "Strobe Dimmer 20");
    assert_eq!(fixture.elements[23].label, "RGB Pixel 1");
    assert_eq!(fixture.elements[118].label, "RGB Pixel 96");
}

/// Verifies the 316-channel variant has 20 white segments and ends with the firmware strobes.
///
/// After the stock 312-channel map, slots 313-316 must be white strobe, white duration,
/// RGB strobe, and RGB duration in that order, matching the patched firmware.
#[test]
fn strobe_matrix_profile_matches_316_channel_order() {
    let fixture = create_builtin_fixture(1, "Generic", "Strobe Matrix", "316ch").unwrap();

    assert_eq!(fixture.elements.len(), 123);
    assert_eq!(footprint(&fixture), 316);
    assert_eq!(fixture.elements[0].label, "Tilt Axis");
    assert_eq!(fixture.elements[1].label, "Rotation Speed");
    assert_eq!(fixture.elements[2].label, "Reset");
    assert_eq!(fixture.elements[3].label, "Strobe Dimmer 1");
    assert_eq!(fixture.elements[22].label, "Strobe Dimmer 20");
    assert_eq!(fixture.elements[23].label, "RGB Pixel 1");
    assert_eq!(fixture.elements[118].label, "RGB Pixel 96");
    assert_eq!(fixture.elements[119].label, "White Strobe");
    assert_eq!(fixture.elements[120].label, "White Strobe Duration");
    assert_eq!(fixture.elements[121].label, "RGB Strobe");
    assert_eq!(fixture.elements[122].label, "RGB Strobe Duration");
    let strobe_attributes = fixture.elements[119..]
        .iter()
        .flat_map(|element| {
            element
                .parameters
                .iter()
                .map(|parameter| &parameter.attribute)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        strobe_attributes,
        vec![
            &Attribute::StrobeRate,
            &Attribute::Custom {
                label: "Strobe Duration".to_owned()
            },
            &Attribute::StrobeRate,
            &Attribute::Custom {
                label: "Strobe Duration".to_owned()
            },
        ]
    );
}

/// Verifies the Generic RGB strobe bar preserves its segment layout and DMX footprint.
#[test]
fn rgb_strobe_bar_profile_matches_168_channel_footprint_and_element_order() {
    let fixture = create_builtin_fixture(1, "Generic", "RGB Strobe Bar 168ch", "").unwrap();

    assert_eq!(fixture.elements.len(), 72);
    assert_eq!(footprint(&fixture), 168);
    assert_eq!(fixture.elements[0].label, "White Segment 1");
    assert_eq!(fixture.elements[23].label, "White Segment 24");
    for element in &fixture.elements[..24] {
        assert_white_segment_is_htp_dimmer(element);
    }
    assert_eq!(fixture.elements[24].label, "Top RGB Segment 1");
    assert_eq!(fixture.elements[47].label, "Top RGB Segment 24");
    assert_eq!(fixture.elements[48].label, "Bottom RGB Segment 1");
    assert_eq!(fixture.elements[71].label, "Bottom RGB Segment 24");
}

/// Verifies the Generic wash beam preserves its control, beam, and strip layout.
#[test]
fn rotating_wash_beam_profile_matches_194_channel_footprint_and_element_order() {
    let fixture =
        create_builtin_fixture(1, "Generic", "12-segment Rotating Wash Beam", "").unwrap();

    assert_eq!(fixture.elements.len(), 38);
    assert_eq!(footprint(&fixture), 194);
    assert_eq!(fixture.elements[0].label, "Control");
    assert_eq!(fixture.elements[1].label, "Head");
    assert_eq!(fixture.elements[2].label, "Beam 1");
    assert_eq!(fixture.elements[13].label, "Beam 12");
    assert_eq!(fixture.elements[14].label, "Top Strip Pixel 1");
    assert_eq!(fixture.elements[25].label, "Top Strip Pixel 12");
    assert_eq!(fixture.elements[26].label, "Bottom Strip Pixel 1");
    assert_eq!(fixture.elements[37].label, "Bottom Strip Pixel 12");
    assert_eq!(
        fixture.elements[14]
            .parameters
            .iter()
            .map(|parameter| &parameter.attribute)
            .collect::<Vec<_>>(),
        vec![
            &Attribute::Intensity,
            &Attribute::Red,
            &Attribute::Green,
            &Attribute::Blue,
            &Attribute::White,
            &Attribute::Yellow,
        ]
    );
}

/// Verifies the Generic wash beam's master dimmer sits on a Head geometry that holds the 12
/// beams but not the pixel strips, so the dimmer dims the beams while the strips, which tilt
/// with the same axis, keep their own dimmers.
#[test]
fn rotating_wash_beam_master_dimmer_holds_only_the_beams() {
    let profile = find_builtin_fixture_profile("Generic", "12-segment Rotating Wash Beam")
        .expect("wash beam profile");
    let fixture = profile.create_fixture(1, "Beam").expect("Beam mode");
    let geometry = profile.geometry("Beam").expect("Beam mode geometry");

    let head = &fixture.elements[1];
    assert_eq!(head.label, "Head");
    assert_eq!(
        head.parameters
            .iter()
            .map(|parameter| (&parameter.attribute, parameter.is_virtual()))
            .collect::<Vec<_>>(),
        vec![(&Attribute::Intensity, false)],
        "the head carries only the real master dimmer"
    );

    let ancestors = |name: &str| {
        let mut index = geometry
            .nodes
            .iter()
            .position(|node| node.name == name)
            .unwrap_or_else(|| panic!("{name} should be a geometry"));
        let mut names = Vec::new();
        while let Ok(parent) = usize::try_from(geometry.nodes[index].parent_index) {
            names.push(geometry.nodes[parent].name.clone());
            index = parent;
        }
        names
    };
    for beam in ["Beam 1", "Beam 12"] {
        assert!(
            ancestors(beam).contains(&"Head".to_string()),
            "{beam} sits under the head"
        );
    }
    for strip in ["Top Strip Pixel 1", "Bottom Strip Pixel 12"] {
        let above = ancestors(strip);
        assert!(
            !above.contains(&"Head".to_string()),
            "{strip} sits outside the head"
        );
        assert!(
            above.contains(&"Control".to_string()),
            "{strip} still tilts"
        );
    }
}

/// Returns the evaluated physical zoom angle of a fixture's control element at a logical value.
fn control_zoom_degrees(fixture: &Fixture, value: f32) -> f32 {
    use nightfall_fixture_model::prelude::{FixtureEvaluator, FixtureModel};

    let control = &fixture.elements[0].parameters;
    let zoom = control
        .iter()
        .position(|parameter| parameter.attribute == Attribute::Zoom)
        .unwrap();
    let mut evaluator = FixtureEvaluator::new(FixtureModel::new([control.clone()], true));
    let mut inputs = vec![None; control.len()];
    inputs[zoom] = Some(value);
    evaluator.read(&inputs)[zoom].unwrap().physical
}

/// Verifies the built-in wash's zoom is an angular function evaluated by the shared fixture
/// evaluator: DMX 255 (fully zoomed in) is the narrowest 1° beam and DMX 0 the widest 34°.
#[test]
fn wash_beam_zoom_evaluates_from_widest_to_narrowest() {
    let fixture =
        create_builtin_fixture(1, "Generic", "12-segment Rotating Wash Beam", "").unwrap();
    let physical = fixture.physical.clone().unwrap();
    assert_eq!((physical.beam_angle, physical.field_angle), (1.0, 1.2));
    assert_eq!(control_zoom_degrees(&fixture, 255.0), 1.0);
    assert_eq!(control_zoom_degrees(&fixture, 0.0), 34.0);
    let zoom = fixture.elements[0]
        .parameters
        .iter()
        .find(|parameter| parameter.attribute == Attribute::Zoom)
        .unwrap();
    assert_eq!(zoom.functions[0].physical_unit, PhysicalUnit::Angle);
    assert_eq!(zoom.native_unit, ParameterUnit::Percent);
}

/// Verifies the built-in moving spot's zoom states degrees: DMX 0 keeps its native 28° beam and
/// DMX 255 narrows it to 4°, so the visualizer reads the beam angle from the evaluator instead
/// of mapping a normalized level itself.
#[test]
fn moving_spot_zoom_evaluates_from_native_to_narrowest() {
    let fixture = create_builtin_fixture(1, "Generic", "Moving Head RGBW", "").unwrap();
    assert_eq!(fixture.physical.as_ref().unwrap().beam_angle, 28.0);
    assert_eq!(control_zoom_degrees(&fixture, 0.0), 28.0);
    assert_eq!(control_zoom_degrees(&fixture, 255.0), 4.0);
    let zoom = fixture.elements[0]
        .parameters
        .iter()
        .find(|parameter| parameter.attribute == Attribute::Zoom)
        .unwrap();
    assert_eq!(
        zoom.functions[0].optical.map(|optical| optical.kind),
        Some(nightfall_fixture_model::prelude::OpticalFunctionKind::Zoom)
    );
}

/// Verifies the 16-channel spot keeps its 16-channel footprint with fine pan on the Yoke and
/// the Head's channels from fine tilt through the ring controls.
#[test]
fn moving_spot_profile_matches_16_channel_order() {
    let fixture = create_builtin_fixture(1, "Generic", "Moving Head Spot 16ch", "Spot")
        .expect("Generic moving spot should be available");
    let pan = &fixture.elements[1].parameters[0];
    let parameters = &fixture.elements[0].parameters;

    assert_eq!(fixture.elements.len(), 2);
    assert_eq!(fixture.elements[0].label, "Head");
    assert_eq!(fixture.elements[1].label, "Yoke");
    assert_eq!(fixture.elements[1].parameters.len(), 1);
    assert_eq!(pan.attribute, Attribute::Pan);
    assert_eq!(
        pan.dmx_slots,
        DmxSlots::Explicit {
            dmx_break: 1,
            offsets: vec![1, 2]
        }
    );
    assert_eq!(parameters.len(), 13);
    assert_eq!(footprint(&fixture), 16);
    assert_eq!(
        parameters
            .iter()
            .map(|parameter| &parameter.attribute)
            .collect::<Vec<_>>(),
        vec![
            &Attribute::Tilt,
            &Attribute::Custom {
                label: "PositionMSpeed".to_owned(),
            },
            &Attribute::Intensity,
            &Attribute::StrobeShutter,
            &Attribute::Custom {
                label: "Color Wheel".to_owned(),
            },
            &Attribute::Gobo,
            &Attribute::Prism,
            &Attribute::Frost,
            &Attribute::Focus,
            &Attribute::Custom {
                label: "Auto Run".to_owned(),
            },
            &Attribute::Custom {
                label: "Reset".to_owned(),
            },
            &Attribute::Custom {
                label: "Ring Color".to_owned(),
            },
            &Attribute::Custom {
                label: "Ring Speed".to_owned(),
            },
        ],
    );
    assert_eq!(pan.resolution, DmxValueResolution::Fine);
    assert_eq!(parameters[0].resolution, DmxValueResolution::Fine);
    assert_eq!(pan.native_unit, ParameterUnit::Degrees);
    assert_eq!(parameters[0].native_unit, ParameterUnit::Degrees);
    assert_eq!(parameters[2].native_unit, ParameterUnit::Percent);
    assert_eq!(pan.max, 540.0);
    assert_eq!(parameters[0].max, 270.0);
}

/// Ensures tilt-capable Generic built-ins share the same declared tilt range.
#[test]
fn generic_tilt_fixtures_share_270_degree_tilt_range() {
    let spot = create_builtin_fixture(1, "Generic", "Moving Head Spot 16ch", "").unwrap();
    let strobe = create_builtin_fixture(2, "Generic", "Strobe Matrix", "308ch").unwrap();
    let wash = create_builtin_fixture(3, "Generic", "12-segment Rotating Wash Beam", "").unwrap();

    let spot_tilt = spot.elements[0]
        .parameters
        .iter()
        .find(|parameter| parameter.attribute == Attribute::Tilt)
        .expect("spot should include tilt metadata");
    let strobe_tilt = strobe.elements[0]
        .parameters
        .iter()
        .find(|parameter| parameter.attribute == Attribute::Tilt)
        .expect("strobe should include tilt metadata");
    let wash_tilt = wash.elements[0]
        .parameters
        .iter()
        .find(|parameter| parameter.attribute == Attribute::Tilt)
        .expect("wash beam should include tilt metadata");

    assert_eq!(spot_tilt.max, 270.0);
    assert_eq!(strobe_tilt.max, 270.0);
    assert_eq!(wash_tilt.max, 270.0);
}

/// Verifies every catalog entry is unique and instantiates in its advertised mode.
#[test]
fn builtin_catalog_profiles_instantiate_in_their_advertised_mode() {
    let profiles = builtin_fixture_profiles();
    assert_eq!(profiles.len(), 11);
    let keys = profiles
        .iter()
        .map(|profile| (profile.make, profile.model))
        .collect::<HashSet<_>>();
    assert_eq!(keys.len(), profiles.len(), "catalog keys must be unique");

    for profile in profiles {
        for mode in profile.mode_names() {
            let fixture = profile
                .create_fixture(7, &mode)
                .unwrap_or_else(|| panic!("{} {mode} should instantiate", profile.model));
            assert_eq!(fixture.identifiers.id, 7);
            assert_eq!(fixture.make, profile.make);
            assert_eq!(fixture.model, profile.model);
            assert_eq!(fixture.mode, mode);
            assert!(
                !fixture.elements.is_empty(),
                "{} {mode} has no elements",
                profile.model
            );
        }
        assert!(
            find_builtin_fixture_profile(profile.make, profile.model)
                .is_some_and(|found| std::ptr::eq(found, profile)),
            "{} should resolve to its own catalog entry",
            profile.model
        );
    }
}

/// Verifies the RGBW bar offers per-segment control by default and a single-segment mode that
/// drives the whole bar from four channels, and that library creation honors the requested mode.
#[test]
fn rgbw_bar_offers_segments_and_single_modes() {
    let profile = find_builtin_fixture_profile("Generic", "12-segment RGBW Bar")
        .expect("RGBW bar should be cataloged");
    assert_eq!(profile.mode_names(), vec!["Segments", "Single"]);
    assert_eq!(profile.default_mode(), "Segments");

    let single = create_builtin_fixture(1, "Generic", "12-segment RGBW Bar", "Single")
        .expect("single mode should instantiate");
    assert_eq!(single.mode, "Single");
    assert_eq!(single.elements.len(), 1);
    assert_eq!(footprint(&single), 4);

    let default = create_builtin_fixture(2, "Generic", "12-segment RGBW Bar", "")
        .expect("empty mode should select the default");
    assert_eq!(default.mode, "Segments");
    assert_eq!(footprint(&default), 48);
    assert!(create_builtin_fixture(3, "Generic", "12-segment RGBW Bar", "RGBW").is_none());
}

/// Verifies the retired 308ch and 312ch strobe models still create fixtures, as the matching
/// Strobe Matrix mode with the same footprint they had, and only in their old `Strobe` mode.
#[test]
fn retired_strobe_models_resolve_to_strobe_matrix_modes() {
    for (model, mode, channels) in [
        ("Strobe Matrix 308ch", "308ch", 308),
        ("Strobe Matrix 312ch", "312ch", 312),
    ] {
        for requested_mode in ["Strobe", ""] {
            let fixture = create_builtin_fixture(5, "Generic", model, requested_mode)
                .unwrap_or_else(|| panic!("{model} {requested_mode:?} should resolve"));
            assert_eq!(fixture.model, "Strobe Matrix");
            assert_eq!(fixture.mode, mode);
            assert_eq!(footprint(&fixture), channels);
        }
        assert!(create_builtin_fixture(5, "Generic", model, "316ch").is_none());
        assert!(create_builtin_fixture(5, "Other", model, "Strobe").is_none());
    }
}

/// Verifies every retired built-in names a replacement mode its replacement profile offers,
/// and that no retired name shadows a current catalog entry.
#[test]
fn retired_builtin_models_point_at_offered_modes() {
    for retired in &RETIRED_BUILTIN_MODELS {
        assert!(find_builtin_fixture_profile(retired.make, retired.model).is_none());
        let replacement = find_builtin_fixture_profile(retired.make, retired.replacement_model)
            .unwrap_or_else(|| panic!("{} replacement should be cataloged", retired.model));
        assert!(
            replacement
                .mode_names()
                .iter()
                .any(|mode| mode == retired.replacement_mode),
            "{} should map to an offered mode",
            retired.model
        );
    }
}

/// Verifies a built-in profile refuses modes it never advertised.
#[test]
fn builtin_profile_rejects_unadvertised_mode() {
    let profile = find_builtin_fixture_profile("Generic", "Moving Head Spot 16ch")
        .expect("moving head spot should be cataloged");
    assert!(profile.create_fixture(1, "Not A Mode").is_none());
    assert!(find_builtin_fixture_profile("Generic", "Missing").is_none());
}

/// Verifies the transport summary labels built-ins and carries their version string.
#[test]
fn builtin_profile_info_reports_builtin_source() {
    let profile = find_builtin_fixture_profile("Generic", "Moving Head Spot 16ch")
        .expect("moving head spot should be cataloged");
    let info = profile.info();
    assert_eq!(info.source_format, BUILTIN_SOURCE_FORMAT);
    assert_eq!(info.modes, vec!["Spot".to_string()]);
    assert_eq!(info.asset_etag, "builtin:generic-moving-head-spot-16ch:v2");
}

/// Verifies every shipped description parses and converts each of its modes without a
/// diagnostic, so no channel, link or geometry of a built-in is dropped.
#[test]
fn every_description_converts_without_diagnostics() {
    for profile in builtin_fixture_profiles() {
        let mut archive = description_archive(profile.description).unwrap();
        let source = GdtfSource {
            manufacturer: profile.make.to_string(),
            model: profile.model.to_string(),
            file_path: None,
        };
        for mode in profile.mode_names() {
            let converted = convert_gdtf_mode(&mut archive, &source, &mode, 1).unwrap();
            assert!(
                converted.diagnostics.is_empty(),
                "{} {mode}: {:?}",
                profile.model,
                converted.diagnostics
            );
            assert!(converted.geometry.is_some(), "{} {mode}", profile.model);
        }
    }
}

/// Verifies the RGB strobe bar keeps its hardware wiring: the top RGB segments come first,
/// right to left, so the last top segment answers at the first DMX slot.
#[test]
fn rgb_strobe_bar_keeps_hardware_wiring() {
    let fixture = create_builtin_fixture(1, "Generic", "RGB Strobe Bar 168ch", "").unwrap();
    let first_slot = |element: usize| {
        fixture.elements[element]
            .parameters
            .iter()
            .find_map(|parameter| match &parameter.dmx_slots {
                DmxSlots::Explicit { offsets, .. } => offsets.first().copied(),
                _ => None,
            })
    };
    assert_eq!(first_slot(47), Some(1));
    assert_eq!(first_slot(24), Some(70));
    assert_eq!(first_slot(48), Some(73));
}

/// Verifies every built-in pan and tilt channel rests at the middle of its travel, so patched
/// heads and tilting bars point straight ahead until something moves them.
#[test]
fn pan_and_tilt_rest_at_center() {
    let mut checked = 0;
    for profile in builtin_fixture_profiles() {
        for mode in profile.mode_names() {
            let fixture = profile.create_fixture(1, &mode).unwrap();
            for parameter in fixture
                .elements
                .iter()
                .flat_map(|element| &element.parameters)
            {
                if matches!(parameter.attribute, Attribute::Pan | Attribute::Tilt) {
                    assert_eq!(
                        parameter.default_dmx,
                        Some(32_768),
                        "{} {mode} {:?}",
                        profile.model,
                        parameter.attribute
                    );
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 9);
}

/// Returns each node's position in the fixture's frame, composing the column-major transforms
/// from the root down.
fn node_positions(geometry: &FixtureGeometry) -> Vec<[f32; 3]> {
    /// Multiplies two column-major 4x4 matrices.
    fn multiply(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
        let mut out = [0.0; 16];
        for column in 0..4 {
            for row in 0..4 {
                out[column * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[column * 4 + k]).sum();
            }
        }
        out
    }
    let mut world: Vec<[f32; 16]> = Vec::with_capacity(geometry.nodes.len());
    for node in &geometry.nodes {
        // Parents precede their children in the flattened tree.
        let local = node.transform.elements;
        world.push(match usize::try_from(node.parent_index) {
            Ok(parent) => multiply(&world[parent], &local),
            Err(_) => local,
        });
    }
    world.iter().map(|m| [m[12], m[13], m[14]]).collect()
}

/// Verifies every built-in has a drawn body and draws each element
/// that sets a color with a shaped beam, no two beams in one place, so the visualizer can draw them
/// from their geometry alone.
#[test]
fn emitting_elements_are_drawn_by_placed_beams() {
    for profile in builtin_fixture_profiles() {
        for mode in profile.mode_names() {
            let context = format!("{} {mode}", profile.model);
            let fixture = profile
                .create_fixture(1, &mode)
                .expect("mode should instantiate");
            let geometry = profile.geometry(&mode).expect("mode should have geometry");
            assert!(
                geometry.nodes.iter().any(|node| {
                    node.geometry_type != GeometryType::Beam && node.model.is_some()
                }),
                "{context} should have a drawn body"
            );
            let positions = node_positions(&geometry);
            let beams: Vec<_> = geometry
                .nodes
                .iter()
                .zip(&positions)
                .filter(|(node, _)| {
                    node.geometry_type == GeometryType::Beam && node.controlled_element.is_some()
                })
                .collect();
            for element in &fixture.elements {
                // Master dimmers light other elements' beams; color is what a beam shows.
                let emits = element.parameters.iter().any(|parameter| {
                    matches!(
                        parameter.attribute,
                        Attribute::Red | Attribute::Green | Attribute::Blue | Attribute::White
                    )
                });
                if emits {
                    assert!(
                        beams.iter().any(|(node, _)| {
                            node.controlled_element.as_deref() == Some(element.label.as_str())
                                && node.model.is_some()
                        }),
                        "{context}: {} should light a beam with a model",
                        element.label
                    );
                }
            }
            for (index, (node, position)) in beams.iter().enumerate() {
                for (other, other_position) in &beams[index + 1..] {
                    let distance = position
                        .iter()
                        .zip(other_position.iter())
                        .map(|(a, b)| (a - b).powi(2))
                        .sum::<f32>()
                        .sqrt();
                    assert!(
                        distance > 0.001,
                        "{context}: {} and {} share a place",
                        node.name,
                        other.name
                    );
                }
            }
        }
    }
}

/// Verifies every mode of the strobe matrix spreads its white segments evenly over the whole
/// width of the panel, with no segment that the mode has no channel for.
#[test]
fn strobe_matrix_white_strip_spans_the_panel_in_every_mode() {
    let profile = find_builtin_fixture_profile("Generic", "Strobe Matrix").expect("strobe matrix");
    for (mode, segments) in [("308ch", 16), ("312ch", 20), ("316ch", 20)] {
        let geometry = profile.geometry(mode).expect("mode should have geometry");
        let strip: Vec<_> = geometry
            .nodes
            .iter()
            .zip(node_positions(&geometry))
            .filter(|(node, _)| node.name.starts_with("Strobe Dimmer"))
            .collect();
        assert_eq!(strip.len(), segments, "{mode}");
        assert!(
            strip
                .iter()
                .all(|(node, _)| node.controlled_element.is_some()),
            "{mode} should control every segment it draws"
        );

        let spacing = strip[1].1[0] - strip[0].1[0];
        for pair in strip.windows(2) {
            let step = pair[1].1[0] - pair[0].1[0];
            assert!((step - spacing).abs() < 1e-4, "{mode} strip has a gap");
        }
        // The strip is 0.495 m wide, with 6 mm between segments.
        let covered = strip[segments - 1].1[0] - strip[0].1[0] + spacing - 0.006;
        assert!(
            (covered - 0.495).abs() < 1e-3,
            "{mode} strip is {covered} m wide"
        );
    }
}

/// Verifies the built-in geometry provider draws fixtures of the current revision, or with
/// no recorded revision, and refuses fixtures patched from another revision.
#[test]
fn geometry_provider_answers_only_for_the_current_revision() {
    let profile = find_builtin_fixture_profile("Generic", "100-segment LED Bar")
        .expect("LED bar should be cataloged");
    let mut fixture = profile.create_fixture(1, "RGB").expect("RGB mode");
    let geometry = BuiltinGeometryProvider
        .get_geometry(&fixture)
        .expect("current revision should have geometry");
    assert_eq!(geometry.gdtf_revision.as_deref(), Some(profile.asset_etag));

    fixture.library_asset_etag = None;
    assert!(BuiltinGeometryProvider.get_geometry(&fixture).is_some());

    fixture.library_asset_etag = Some("builtin:generic-100-segment-led-bar:v1".to_string());
    assert!(BuiltinGeometryProvider.get_geometry(&fixture).is_none());
}

/// Verifies every built-in with a movement speed channel uses GDTF's PositionMSpeed and states
/// it in degrees per second, from the 180 the visualizer moves at by default up to 720.
#[test]
fn movement_speed_channels_state_degrees_per_second() {
    let speed = Attribute::Custom {
        label: "PositionMSpeed".to_owned(),
    };
    for (model, mode) in [
        ("Moving Head Spot 16ch", "Spot"),
        ("Strobe Matrix", "316ch"),
        ("12-segment Rotating Wash Beam", "Beam"),
    ] {
        let fixture = create_builtin_fixture(1, "Generic", model, mode).expect("built-in");
        let parameter = fixture
            .elements
            .iter()
            .flat_map(|element| &element.parameters)
            .find(|parameter| parameter.attribute == speed)
            .unwrap_or_else(|| panic!("{model} should have a PositionMSpeed channel"));
        let [function] = parameter.functions.as_slice() else {
            panic!("{model} speed should have one function");
        };
        assert_eq!(
            function.physical_unit,
            PhysicalUnit::AngularSpeed,
            "{model}"
        );
        assert_eq!(
            (function.physical_from, function.physical_to),
            (180.0, 720.0),
            "{model}"
        );
    }
}

/// Verifies the 16ch spot's color wheel is a real GDTF wheel: each position names its slot and
/// carries the slot's filter color, open at DMX 0, so the visualizer lights the beam white at
/// rest and colors it from the profile rather than a renderer-side table.
#[test]
fn moving_spot_color_wheel_positions_carry_slot_colors() {
    let fixture = create_builtin_fixture(1, "Generic", "Moving Head Spot 16ch", "Spot").unwrap();
    let wheel = fixture.elements[0]
        .parameters
        .iter()
        .find(|parameter| {
            parameter.attribute
                == Attribute::Custom {
                    label: "Color Wheel".to_owned(),
                }
        })
        .expect("spot should have a color wheel");
    let sets = &wheel.functions[0].sets;
    assert_eq!(sets.len(), 23);
    let open = sets[0].color.expect("open slot should be white");
    assert_eq!((sets[0].name.as_str(), sets[0].dmx_from), ("Open", 0));
    assert!((open.x - 0.3127).abs() < 0.001 && open.luminance == 100.0);
    let red = &sets[1];
    assert_eq!(
        (red.name.as_str(), red.dmx_from, red.dmx_to),
        ("Red", 8, 16)
    );
    assert!(red.color.is_some_and(|color| color.x > 0.6));
    assert!(sets.iter().all(|set| set.color.is_some()));
}
