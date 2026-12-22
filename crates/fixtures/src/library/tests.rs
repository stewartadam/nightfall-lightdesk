// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Structural regression tests for built-in fixture profiles.

use std::collections::HashSet;

use bevy_ecs::prelude::*;
use bevy_ecs::world::CommandQueue;
use nightfall_dmx::DmxValueResolution;
use nightfall_dmx::prelude::{Attribute, ParameterUnit, ParameterValue};
use nightfall_engine::prelude::CommandError;
use nightfall_fixture_model::prelude::{ParameterMetadata, PhysicalUnit};

use super::catalog::{
    BUILTIN_SOURCE_FORMAT, builtin_fixture_profiles, find_builtin_fixture_profile,
    retired_builtin_models,
};
use super::commands::{LibraryFixtureInstance, LibraryFixtureModeUpdate};
use super::instantiate::{
    LibraryFixtureRequest, LibraryFixtureTemplate, create_library_fixtures, update_library_fixtures,
};
use super::{
    create_fixture_from_library, moving_heads, normalize_fixture_profile, strobes, virtual_dimmer,
};
use crate::prelude::{Fixture, FixtureDataProviderExt, Parameter};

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

/// Verifies every generic pixel profile preserves its element count, footprint, and channel order.
#[test]
fn generic_pixel_profiles_preserve_structure_and_channel_order() {
    let rgbw_bar = create_fixture_from_library(1, "Generic", "12-segment RGBW Bar", "")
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

    let rgb_tape = create_fixture_from_library(2, "Generic", "RGBPixelTape 180ch", "")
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

    let rgb_tape_40 = create_fixture_from_library(3, "Generic", "RGBPixelTape 120ch RGB", "")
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

/// Verifies the generic moving-head profile keeps its single-element ten-channel layout.
#[test]
fn generic_moving_head_preserves_structure_and_channel_order() {
    let fixture = create_fixture_from_library(1, "Generic", "Moving Head RGBW", "")
        .expect("generic moving head should be available");
    let parameters = &fixture.elements[0].parameters;

    assert_eq!(fixture.elements.len(), 1);
    assert_eq!(fixture.elements[0].label, "Head");
    assert_eq!(parameters.len(), 8);
    assert_eq!(footprint(&fixture), 10);
    assert_eq!(
        parameters
            .iter()
            .map(|parameter| &parameter.attribute)
            .collect::<Vec<_>>(),
        vec![
            &Attribute::Intensity,
            &Attribute::Pan,
            &Attribute::Tilt,
            &Attribute::Red,
            &Attribute::Green,
            &Attribute::Blue,
            &Attribute::White,
            &Attribute::Zoom,
        ]
    );
    assert_eq!(parameters[1].resolution, DmxValueResolution::Fine);
    assert_eq!(parameters[2].resolution, DmxValueResolution::Fine);
}

/// Verifies the GRB pixel tape profile has 40 elements and 120 non-virtual DMX channels.
#[test]
fn grb_pixel_tape_profile_matches_120_channel_order() {
    let fixture = create_fixture_from_library(1, "Generic", "RGBPixelTape 120ch GRB", "GRB")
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
    let fixture = strobes::create_strobe_matrix_308(1, "Generic", "Strobe Matrix");

    assert_eq!(fixture.elements.len(), 115);
    assert_eq!(footprint(&fixture), 308);
    assert_eq!(fixture.elements[0].label, "Tilt Axis");
    assert_eq!(fixture.elements[1].label, "Rotation Speed");
    assert_eq!(fixture.elements[2].label, "Reset");
    assert_eq!(fixture.elements[3].label, "Strobe Dimmer 1");
    assert_eq!(fixture.elements[18].label, "Strobe Dimmer 16");
    assert_eq!(fixture.elements[19].label, "RGB Pixel 1");
    assert_eq!(fixture.elements[114].label, "RGB Pixel 96");
    assert_eq!(
        fixture.elements[3]
            .parameters
            .iter()
            .map(|parameter| &parameter.attribute)
            .collect::<Vec<_>>(),
        vec![&Attribute::Intensity, &Attribute::White]
    );
}

/// Verifies the 312-channel variant has 20 white segments and no firmware strobe channels.
#[test]
fn strobe_matrix_profile_matches_312_channel_order() {
    let fixture = strobes::create_strobe_matrix_312(1, "Generic", "Strobe Matrix");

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
    let fixture = strobes::create_strobe_matrix_316(1, "Generic", "Strobe Matrix");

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
    let fixture = strobes::create_rgb_strobe_bar_168(1, "Generic", "RGB Strobe Bar 168ch");

    assert_eq!(fixture.elements.len(), 72);
    assert_eq!(footprint(&fixture), 168);
    assert_eq!(fixture.elements[0].label, "White Segment 1");
    assert_eq!(fixture.elements[23].label, "White Segment 24");
    assert_eq!(
        fixture.elements[0]
            .parameters
            .iter()
            .map(|parameter| &parameter.attribute)
            .collect::<Vec<_>>(),
        vec![&Attribute::Intensity, &Attribute::White]
    );
    assert_eq!(fixture.elements[24].label, "Top RGB Segment 1");
    assert_eq!(fixture.elements[47].label, "Top RGB Segment 24");
    assert_eq!(fixture.elements[48].label, "Bottom RGB Segment 1");
    assert_eq!(fixture.elements[71].label, "Bottom RGB Segment 24");
}

/// Verifies the Generic wash beam preserves its control, beam, and strip layout.
#[test]
fn rotating_wash_beam_profile_matches_194_channel_footprint_and_element_order() {
    let fixture =
        moving_heads::create_rotating_wash_beam_194(1, "Generic", "12-segment Rotating Wash Beam");

    assert_eq!(fixture.elements.len(), 37);
    assert_eq!(footprint(&fixture), 194);
    assert_eq!(fixture.elements[0].label, "Control");
    assert_eq!(fixture.elements[1].label, "Beam 1");
    assert_eq!(fixture.elements[12].label, "Beam 12");
    assert_eq!(fixture.elements[13].label, "Top Strip Pixel 1");
    assert_eq!(fixture.elements[24].label, "Top Strip Pixel 12");
    assert_eq!(fixture.elements[25].label, "Bottom Strip Pixel 1");
    assert_eq!(fixture.elements[36].label, "Bottom Strip Pixel 12");
    assert_eq!(
        fixture.elements[13]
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
        moving_heads::create_rotating_wash_beam_194(1, "Generic", "12-segment Rotating Wash Beam");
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
    let fixture = moving_heads::create_moving_spot(1, "Generic", "Moving Spot");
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

/// Verifies a built-in moving spot persisted with retired 20,000 lm photometry (8°/40° or 8°/12°)
/// loads with the current photometry and zoom travel, keeping zoom inversion, while one an
/// operator retuned is kept.
#[test]
fn moving_spot_normalization_replaces_retired_photometry_only() {
    let created = moving_heads::create_moving_spot(1, "Generic", "Moving Head RGBW");
    let field = created.physical.as_ref().unwrap().field_angle;
    assert!(field < 2.0 * created.physical.as_ref().unwrap().beam_angle);

    let mut stored = created.clone();
    stored.library_asset_etag = Some(moving_heads::MOVING_SPOT_ASSET_ETAG.to_string());
    let physical = stored.physical.as_mut().unwrap();
    (physical.beam_angle, physical.field_angle, physical.lumens) = (8.0, 40.0, 20000.0);
    let zoom = stored.elements[0]
        .parameters
        .iter_mut()
        .find(|parameter| parameter.attribute == Attribute::Zoom)
        .unwrap();
    zoom.functions[0].physical_to = 1.5;
    zoom.is_inverted = true;
    normalize_fixture_profile(&mut stored);
    assert_eq!(stored.physical, created.physical);
    assert_eq!(control_zoom_degrees(&stored, 0.0), 4.0);
    assert_eq!(control_zoom_degrees(&stored, 255.0), 28.0);
    assert!(
        stored.elements[0]
            .parameters
            .iter()
            .any(|parameter| parameter.attribute == Attribute::Zoom && parameter.is_inverted)
    );

    let mut retuned = created.clone();
    retuned.library_asset_etag = Some(moving_heads::MOVING_SPOT_ASSET_ETAG.to_string());
    let physical = retuned.physical.as_mut().unwrap();
    (physical.beam_angle, physical.field_angle, physical.lumens) = (8.0, 30.0, 20000.0);
    normalize_fixture_profile(&mut retuned);
    assert_eq!(retuned.physical.unwrap().field_angle, 30.0);

    let mut previous = created.clone();
    previous.library_asset_etag = Some(moving_heads::MOVING_SPOT_ASSET_ETAG.to_string());
    let physical = previous.physical.as_mut().unwrap();
    (physical.beam_angle, physical.field_angle, physical.lumens) = (8.0, 12.0, 20000.0);
    normalize_fixture_profile(&mut previous);
    assert_eq!(previous.physical, created.physical);
}

/// Returns a built-in moving spot's shutter parameter.
fn moving_spot_shutter(fixture: &mut Fixture) -> &mut ParameterMetadata {
    fixture.elements[0]
        .parameters
        .iter_mut()
        .find(|parameter| parameter.attribute == Attribute::StrobeShutter)
        .expect("moving spot should have a shutter")
}

/// Verifies the built-in 16-channel moving spot's shutter states open at DMX 0 and a 1 to 20 Hz strobe
/// above it, and that a spot saved before the shutter had functions gets them on load while
/// a shutter that already has functions is left alone.
#[test]
fn spot_16ch_shutter_states_open_and_strobe_functions() {
    let mut created = moving_heads::create_moving_spot_16ch(1, "Generic", "Moving Head Spot 16ch");
    let functions = moving_spot_shutter(&mut created).functions.clone();
    let summary: Vec<_> = functions
        .iter()
        .map(|function| {
            (
                function.attribute.as_str(),
                function.dmx_from,
                function.dmx_to,
                function.physical_from,
                function.physical_to,
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            ("Shutter1", 0, 0, 1.0, 1.0),
            ("Shutter1Strobe", 1, 255, 1.0, 20.0)
        ]
    );

    let mut stored = created.clone();
    stored.library_asset_etag = Some(moving_heads::SPOT_16CH_ASSET_ETAG.to_string());
    moving_spot_shutter(&mut stored).functions.clear();
    normalize_fixture_profile(&mut stored);
    assert_eq!(moving_spot_shutter(&mut stored).functions, functions);

    let mut edited = stored.clone();
    moving_spot_shutter(&mut edited).functions.truncate(1);
    normalize_fixture_profile(&mut edited);
    assert_eq!(moving_spot_shutter(&mut edited).functions.len(), 1);
}

/// Verifies normalization restores the wash's zoom function and physical optics on persisted
/// fixtures while keeping operator zoom settings such as inversion and offset.
#[test]
fn wash_beam_normalization_restores_zoom_optics_and_keeps_operator_settings() {
    let mut fixture =
        moving_heads::create_rotating_wash_beam_194(1, "Generic", "12-segment Rotating Wash Beam");
    let expected_physical = fixture.physical.clone();
    fixture.physical = None;
    let zoom = fixture.elements[0]
        .parameters
        .iter_mut()
        .find(|parameter| parameter.attribute == Attribute::Zoom)
        .unwrap();
    zoom.functions.clear();
    zoom.is_inverted = true;
    zoom.offset = ParameterValue::Absolute { value: 10.0 };

    normalize_fixture_profile(&mut fixture);

    assert_eq!(fixture.physical, expected_physical);
    let zoom = fixture.elements[0]
        .parameters
        .iter()
        .find(|parameter| parameter.attribute == Attribute::Zoom)
        .unwrap();
    assert_eq!(zoom.functions.len(), 1);
    assert!(zoom.is_inverted);
    assert_eq!(zoom.offset, ParameterValue::Absolute { value: 10.0 });
    // Inverted output sends DMX 0, the widest angle, for a fully zoomed-in logical value.
    assert_eq!(control_zoom_degrees(&fixture, 255.0), 34.0);

    fixture.physical.as_mut().unwrap().beam_angle = 2.0;
    normalize_fixture_profile(&mut fixture);
    assert_eq!(fixture.physical.unwrap().beam_angle, 2.0);
}

/// Verifies a persisted linear wash bar without photometry or a zoom function normalizes to
/// the same optics as a newly created bar while keeping operator zoom inversion and offset.
#[test]
fn linear_wash_bar_normalization_matches_new_bar_and_keeps_operator_settings() {
    let created = moving_heads::create_linear_wash_bar(1, "Generic", "Linear Wash Bar");
    let mut stored = created.clone();
    stored.physical = None;
    let zoom = stored.elements[0]
        .parameters
        .iter_mut()
        .find(|parameter| parameter.attribute == Attribute::Zoom)
        .unwrap();
    zoom.functions.clear();
    zoom.is_inverted = true;
    zoom.offset = ParameterValue::Absolute { value: 10.0 };

    normalize_fixture_profile(&mut stored);

    assert_eq!(stored.physical, created.physical);
    let zoom = |fixture: &Fixture| {
        fixture.elements[0]
            .parameters
            .iter()
            .find(|parameter| parameter.attribute == Attribute::Zoom)
            .unwrap()
            .clone()
    };
    let (stored_zoom, created_zoom) = (zoom(&stored), zoom(&created));
    assert_eq!(stored_zoom.functions, created_zoom.functions);
    assert!(stored_zoom.is_inverted);
    assert_eq!(stored_zoom.offset, ParameterValue::Absolute { value: 10.0 });
    assert_eq!(control_zoom_degrees(&created, 255.0), 1.0);
    assert_eq!(control_zoom_degrees(&stored, 255.0), 34.0);
}

/// Verifies persisted wash-beam emitters gain one virtual dimmer, linked to their colors, without
/// duplicate insertion or duplicate relations.
#[test]
fn wash_beam_normalization_restores_missing_virtual_dimmer_once() {
    let mut fixture =
        moving_heads::create_rotating_wash_beam_194(1, "Generic", "12-segment Rotating Wash Beam");
    for element in fixture.elements.iter_mut().skip(1) {
        element
            .parameters
            .retain(|parameter| parameter.attribute != Attribute::Intensity);
    }

    normalize_fixture_profile(&mut fixture);
    normalize_fixture_profile(&mut fixture);

    for element in fixture.elements.iter().skip(1) {
        assert_eq!(
            element
                .parameters
                .iter()
                .filter(|parameter| parameter.attribute == Attribute::Intensity)
                .count(),
            1
        );
        assert_eq!(element.parameters[0].attribute, Attribute::Intensity);
        assert!(element.parameters[0].is_virtual());
        for color in element.parameters.iter().filter(|parameter| {
            virtual_dimmer::VIRTUAL_DIMMER_TARGETS.contains(&parameter.attribute)
        }) {
            for function in &color.functions {
                assert_eq!(function.relations.len(), 1);
            }
        }
    }
}

/// Verifies the Generic spot built-in matches its 16-channel hardware profile.
#[test]
fn moving_spot_profile_matches_16_channel_order() {
    let fixture = create_fixture_from_library(1, "Generic", "Moving Head Spot 16ch", "Spot")
        .expect("Generic moving spot should be available");
    let parameters = &fixture.elements[0].parameters;

    assert_eq!(fixture.elements.len(), 1);
    assert_eq!(fixture.elements[0].label, "Head");
    assert_eq!(parameters.len(), 14);
    assert_eq!(footprint(&fixture), 16);
    assert_eq!(
        parameters
            .iter()
            .map(|parameter| &parameter.attribute)
            .collect::<Vec<_>>(),
        vec![
            &Attribute::Pan,
            &Attribute::Tilt,
            &Attribute::Custom {
                label: "Pan/Tilt Speed".to_owned(),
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
    assert_eq!(parameters[0].resolution, DmxValueResolution::Fine);
    assert_eq!(parameters[1].resolution, DmxValueResolution::Fine);
    assert_eq!(parameters[0].native_unit, ParameterUnit::Degrees);
    assert_eq!(parameters[1].native_unit, ParameterUnit::Degrees);
    assert_eq!(parameters[3].native_unit, ParameterUnit::Percent);
    assert_eq!(parameters[0].max, 540.0);
    assert_eq!(parameters[1].max, 270.0);
}

/// Ensures tilt-capable Generic built-ins share the same declared tilt range.
#[test]
fn generic_tilt_fixtures_share_270_degree_tilt_range() {
    let spot = moving_heads::create_moving_spot_16ch(1, "Generic", "Moving Head Spot 16ch");
    let strobe = strobes::create_strobe_matrix_308(2, "Generic", "Strobe Matrix");
    let wash =
        moving_heads::create_rotating_wash_beam_194(3, "Generic", "12-segment Rotating Wash Beam");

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

    let single = create_fixture_from_library(1, "Generic", "12-segment RGBW Bar", "Single")
        .expect("single mode should instantiate");
    assert_eq!(single.mode, "Single");
    assert_eq!(single.elements.len(), 1);
    assert_eq!(footprint(&single), 4);

    let default = create_fixture_from_library(2, "Generic", "12-segment RGBW Bar", "")
        .expect("empty mode should select the default");
    assert_eq!(default.mode, "Segments");
    assert_eq!(footprint(&default), 48);
    assert!(create_fixture_from_library(3, "Generic", "12-segment RGBW Bar", "RGBW").is_none());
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
            let fixture = create_fixture_from_library(5, "Generic", model, requested_mode)
                .unwrap_or_else(|| panic!("{model} {requested_mode:?} should resolve"));
            assert_eq!(fixture.model, "Strobe Matrix");
            assert_eq!(fixture.mode, mode);
            assert_eq!(footprint(&fixture), channels);
        }
        assert!(create_fixture_from_library(5, "Generic", model, "316ch").is_none());
        assert!(create_fixture_from_library(5, "Other", model, "Strobe").is_none());
    }
}

/// Verifies every retired built-in names a replacement mode its replacement profile offers,
/// and that no retired name shadows a current catalog entry.
#[test]
fn retired_builtin_models_point_at_offered_modes() {
    for retired in retired_builtin_models() {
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
        assert_ne!(retired.asset_etag, replacement.asset_etag);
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
    assert_eq!(info.asset_etag, "builtin:generic-moving-head-spot-16ch:v1");
}

/// Resolves the moving-head built-in as a library template for creation tests.
fn moving_head_template() -> Result<LibraryFixtureTemplate, CommandError> {
    let profile = find_builtin_fixture_profile("Generic", "Moving Head Spot 16ch")
        .expect("moving head spot should be cataloged");
    Ok(LibraryFixtureTemplate {
        fixture: profile
            .create_fixture(0, profile.default_mode())
            .expect("moving head spot should instantiate"),
        asset_etag: profile.asset_etag.to_string(),
    })
}

/// Runs one library fixture creation against a standalone store and applies its spawns.
///
/// Returns the error, if any, and how many times the template was resolved.
fn create_in_world(
    world: &mut World,
    fixtures: &mut FixtureDataProviderExt,
    request: &LibraryFixtureRequest<'_>,
) -> (Result<(), CommandError>, usize) {
    let mut queue = CommandQueue::default();
    let mut resolutions = 0;
    let result = {
        let mut commands = Commands::new(&mut queue, world);
        create_library_fixtures(
            &mut commands,
            fixtures,
            |_| None,
            request,
            || {
                resolutions += 1;
                moving_head_template()
            },
        )
        .map(drop)
    };
    queue.apply(world);
    (result, resolutions)
}

/// Builds a creation request for the given IDs, labelling each one after its ID.
fn batch_request(ids: &[u32]) -> LibraryFixtureRequest<'static> {
    LibraryFixtureRequest {
        instances: ids
            .iter()
            .map(|id| LibraryFixtureInstance {
                id: *id,
                label: Some(format!("Spot {id}")),
            })
            .collect(),
        update_existing_ids: &[],
    }
}

/// Verifies creation stores the labelled fixture and spawns one parameter per metadata entry.
#[test]
fn create_library_fixture_stores_fixture_and_spawns_parameters() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    create_in_world(
        &mut world,
        &mut fixtures,
        &LibraryFixtureRequest::single(42, Some("Spot A"), &[], false),
    )
    .0
    .expect("creation should succeed");

    let stored = fixtures
        .inner
        .from_id(42)
        .expect("fixture should be stored")
        .clone();
    assert_eq!(stored.identifiers.label, "Spot A");
    assert_eq!(
        stored.library_asset_etag.as_deref(),
        Some("builtin:generic-moving-head-spot-16ch:v1")
    );
    let expected = stored
        .elements
        .iter()
        .map(|element| element.parameters.len())
        .sum::<usize>();
    let parameters = fixtures.parameter_entities_for_fixture(stored.identifiers.uid);
    assert_eq!(parameters.len(), expected);
    assert!(
        parameters
            .iter()
            .all(|parameter| world.get::<Parameter>(parameter.entity()).is_some()),
        "every indexed parameter should exist as a spawned entity"
    );
}

/// Verifies a fixture ID collision fails without mutating stored state.
#[test]
fn create_library_fixture_rejects_used_id() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    let request = LibraryFixtureRequest::single(5, None, &[], false);
    create_in_world(&mut world, &mut fixtures, &request)
        .0
        .expect("first creation should succeed");

    let error = create_in_world(&mut world, &mut fixtures, &request)
        .0
        .expect_err("duplicate ID should be rejected");
    assert_eq!(error.code, "fixture_library.fixture_id_in_use");
    assert_eq!(fixtures.inner.iter().count(), 1);
}

/// Verifies a batch resolves its template once and stores every instance with its own
/// ID, UID, label and parameter entities.
#[test]
fn create_library_fixtures_stores_every_instance_from_one_template() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    let (result, resolutions) =
        create_in_world(&mut world, &mut fixtures, &batch_request(&[10, 11, 12]));
    result.expect("batch creation should succeed");

    assert_eq!(resolutions, 1);
    let stored = [10, 11, 12].map(|id| {
        fixtures
            .inner
            .from_id(id)
            .expect("batch instance should be stored")
            .clone()
    });
    let uids = stored
        .iter()
        .map(|fixture| fixture.identifiers.uid)
        .collect::<HashSet<_>>();
    assert_eq!(uids.len(), 3);
    for fixture in &stored {
        assert_eq!(
            fixture.identifiers.label,
            format!("Spot {}", fixture.identifiers.id)
        );
        let expected = fixture
            .elements
            .iter()
            .map(|element| element.parameters.len())
            .sum::<usize>();
        assert_eq!(
            fixtures
                .parameter_entities_for_fixture(fixture.identifiers.uid)
                .len(),
            expected
        );
    }
}

/// Verifies a batch containing one occupied ID stores none of its instances and never
/// resolves the template.
#[test]
fn create_library_fixtures_with_used_id_is_atomic() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    create_in_world(&mut world, &mut fixtures, &batch_request(&[11]))
        .0
        .expect("first creation should succeed");

    let (result, resolutions) =
        create_in_world(&mut world, &mut fixtures, &batch_request(&[10, 11]));

    assert_eq!(
        result.expect_err("occupied ID should be rejected").code,
        "fixture_library.fixture_id_in_use"
    );
    assert_eq!(resolutions, 0);
    assert!(fixtures.inner.from_id(10).is_err());
}

/// Verifies repeated IDs within one batch are rejected before anything is stored.
#[test]
fn create_library_fixtures_rejects_repeated_ids() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    let (result, _) = create_in_world(&mut world, &mut fixtures, &batch_request(&[10, 10]));

    assert_eq!(
        result.expect_err("repeated ID should be rejected").code,
        "fixture_library.duplicate_fixture_id"
    );
    assert_eq!(fixtures.inner.iter().count(), 0);
}

/// Verifies an empty batch is rejected rather than reported as a no-op success.
#[test]
fn create_library_fixtures_rejects_empty_request() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    let (result, resolutions) = create_in_world(&mut world, &mut fixtures, &batch_request(&[]));

    assert_eq!(
        result.expect_err("empty request should be rejected").code,
        "fixture_library.no_fixtures"
    );
    assert_eq!(resolutions, 0);
}

/// Runs one revision update against a standalone store and applies its spawns.
///
/// The template resolves to the moving-head built-in under `revision`, whatever mode is
/// asked for. Returns the error, if any, and the modes resolved, in order.
fn update_in_world(
    world: &mut World,
    fixtures: &mut FixtureDataProviderExt,
    updates: &[LibraryFixtureModeUpdate],
    revision: &str,
) -> (Result<(), CommandError>, Vec<String>) {
    let mut queue = CommandQueue::default();
    let mut resolved = Vec::new();
    let result = {
        let mut commands = Commands::new(&mut queue, world);
        update_library_fixtures(
            &mut commands,
            fixtures,
            |_| None,
            updates,
            |mode| {
                resolved.push(mode.to_string());
                let mut template = moving_head_template()?;
                template.asset_etag = revision.to_string();
                Ok(template)
            },
        )
        .map(drop)
    };
    queue.apply(world);
    (result, resolved)
}

/// Builds revision updates that rebuild each fixture from the named mode.
fn mode_updates(updates: &[(u32, &str)]) -> Vec<LibraryFixtureModeUpdate> {
    updates
        .iter()
        .map(|(id, mode)| LibraryFixtureModeUpdate {
            id: *id,
            mode: (*mode).to_string(),
        })
        .collect()
}

/// Verifies a revision update keeps each fixture's identity and placement, records the
/// new revision, and resolves each distinct mode once.
#[test]
fn update_library_fixtures_keeps_identity_and_resolves_each_mode_once() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    create_in_world(&mut world, &mut fixtures, &batch_request(&[10, 11, 12]))
        .0
        .expect("creation should succeed");
    let before = fixtures.inner.from_id(10).unwrap().clone();

    let (result, resolved) = update_in_world(
        &mut world,
        &mut fixtures,
        &mode_updates(&[(10, "Spot"), (11, "Spot"), (12, "Spot")]),
        "revision-2",
    );

    result.expect("update should succeed");
    assert_eq!(resolved, vec!["Spot".to_string()]);
    let after = fixtures.inner.from_id(10).unwrap().clone();
    assert_eq!(after.identifiers, before.identifiers);
    assert_eq!(after.placement, before.placement);
    assert_eq!(after.library_asset_etag.as_deref(), Some("revision-2"));
}

/// Verifies a revision update keeps the output offsets set on each fixture, since they
/// calibrate the physical unit rather than describe its type.
#[test]
fn update_library_fixtures_keeps_output_offsets() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    create_in_world(&mut world, &mut fixtures, &batch_request(&[10]))
        .0
        .expect("creation should succeed");
    let mut calibrated = fixtures.inner.from_id(10).unwrap().clone();
    let offset = ParameterValue::Absolute { value: 12.0 };
    calibrated.elements[0].parameters[0].offset = offset;
    let attribute = calibrated.elements[0].parameters[0].attribute.clone();
    fixtures.inner.add(calibrated).unwrap();

    let (result, _) = update_in_world(
        &mut world,
        &mut fixtures,
        &mode_updates(&[(10, "Spot")]),
        "revision-2",
    );

    result.expect("update should succeed");
    let updated = fixtures.inner.from_id(10).unwrap().clone();
    let parameter = updated.elements[0]
        .parameters
        .iter()
        .find(|parameter| parameter.attribute == attribute)
        .unwrap();
    assert_eq!(parameter.offset, offset);
}

/// Verifies an update can move some fixtures of a mode to a new revision while the others
/// keep their own, since a show may hold several revisions of one mode.
#[test]
fn update_library_fixtures_can_leave_a_mode_on_two_revisions() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    create_in_world(&mut world, &mut fixtures, &batch_request(&[10, 11]))
        .0
        .expect("creation should succeed");

    let (result, _) = update_in_world(
        &mut world,
        &mut fixtures,
        &mode_updates(&[(10, "Spot")]),
        "revision-2",
    );

    result.expect("partial update should succeed");
    let revision = |id| {
        fixtures
            .inner
            .from_id(id)
            .unwrap()
            .library_asset_etag
            .clone()
    };
    assert_eq!(revision(10).as_deref(), Some("revision-2"));
    assert_eq!(
        revision(11).as_deref(),
        Some("builtin:generic-moving-head-spot-16ch:v1")
    );
}

/// Verifies an update refuses to rebuild a fixture from another make or model's revision and
/// leaves the fixture as it was.
#[test]
fn update_library_fixtures_rejects_another_model() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    create_in_world(&mut world, &mut fixtures, &batch_request(&[10]))
        .0
        .expect("creation should succeed");

    let mut queue = CommandQueue::default();
    let result = update_library_fixtures(
        &mut Commands::new(&mut queue, &world),
        &mut fixtures,
        |_| None,
        &mode_updates(&[(10, "Spot")]),
        |_| {
            let mut template = moving_head_template()?;
            template.fixture.model = "Other Model".to_string();
            template.asset_etag = "revision-2".to_string();
            Ok(template)
        },
    );

    assert_eq!(
        result.expect_err("another model should be rejected").code,
        "fixture_library.different_model"
    );
    assert_eq!(
        fixtures
            .inner
            .from_id(10)
            .unwrap()
            .library_asset_etag
            .as_deref(),
        Some("builtin:generic-moving-head-spot-16ch:v1")
    );
}

/// Verifies a missing update target is rejected before any mode is resolved.
#[test]
fn update_library_fixtures_rejects_missing_fixture() {
    let mut world = World::new();
    let mut fixtures = FixtureDataProviderExt::default();
    let (result, resolved) = update_in_world(
        &mut world,
        &mut fixtures,
        &mode_updates(&[(404, "Spot")]),
        "revision-2",
    );

    assert_eq!(
        result.expect_err("missing fixture should be rejected").code,
        "fixture_library.fixture_not_found"
    );
    assert!(resolved.is_empty());
}
