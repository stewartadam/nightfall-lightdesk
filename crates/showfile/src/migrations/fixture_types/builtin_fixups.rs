// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Fixes to built-in fixture types saved before schema 35, frozen as they were when the
//! built-ins moved to GDTF descriptions.
//!
//! Shows saved before schema 35 kept a full copy of every built-in fixture, including copies
//! made before the profiles gained calibrated zoom, current photometry, shutter functions
//! and virtual dimmers. The schema 35 migration applies these fixes once, before it stores
//! each type.

use nightfall_dmx::prelude::Attribute;
use nightfall_fixture_model::prelude::*;
use nightfall_fixtures::library::virtual_dimmer::{link_virtual_dimmers, virtual_dimmer_parameter};
use nightfall_fixtures::prelude::*;

/// Updates known built-in fixture profiles that may have been persisted before profile fixes.
///
/// The rotating wash beam and the linear wash bar derived from it share the wash optics
/// and zoom calibration; only the wash beam's emitters need their virtual dimmers restored and linked to their colors.
pub(super) fn normalize_fixture_profile(fixture: &mut Fixture) {
    if fixture.library_asset_etag.as_deref() == Some(MOVING_SPOT_ASSET_ETAG) {
        normalize_moving_spot_optics(fixture);
    }
    if fixture.library_asset_etag.as_deref() == Some(SPOT_16CH_ASSET_ETAG) {
        normalize_spot_16ch_shutter(fixture);
    }
    if matches!(
        fixture.layout,
        Some(FixtureLayout::RotatingWashBeam | FixtureLayout::LinearWashBar)
    ) {
        normalize_wash_optics(fixture);
    }
    if fixture.layout != Some(FixtureLayout::RotatingWashBeam) {
        return;
    }

    let vdim_parameter = virtual_dimmer_parameter();
    for element in fixture.elements.iter_mut().skip(1) {
        let has_intensity = element
            .parameters
            .iter()
            .any(|parameter| matches!(parameter.attribute, Attribute::Intensity));
        let has_color = element.parameters.iter().any(|parameter| {
            matches!(
                parameter.attribute,
                Attribute::Red
                    | Attribute::Green
                    | Attribute::Blue
                    | Attribute::White
                    | Attribute::Yellow
                    | Attribute::Amber
                    | Attribute::UV
            )
        });
        if !has_intensity && has_color {
            element.parameters.insert(0, vdim_parameter.clone());
        }
    }
    link_virtual_dimmers(fixture);
}

/// Fills missing wash photometry and replaces the control element's zoom functions with the
/// calibrated angular zoom, leaving operator settings such as inversion and offset intact.
fn normalize_wash_optics(fixture: &mut Fixture) {
    if fixture.physical.is_none() {
        fixture.physical = Some(rotating_wash_physical());
    }
    // Patch only the zoom functions so operator settings such as inversion and offset survive.
    if let Some(zoom) = fixture.elements.first_mut().and_then(|control| {
        control
            .parameters
            .iter_mut()
            .find(|parameter| parameter.attribute == Attribute::Zoom)
    }) {
        zoom.functions = vec![rotating_wash_zoom_function()];
    }
}

/// Creates a Generic 12-pixel rotating wash beam profile with decorative LED strips.
///
/// Elements are surfaced as one control element, beam emitters 1-12 left-to-right,
/// then the 24 decorative strip pixels top-left-to-right followed by bottom-left-to-right.

/// Narrowest full beam angle of the built-in wash's zoom travel, in degrees.
const ROTATING_WASH_ZOOM_NARROW_DEGREES: f32 = 1.0;
/// Widest full beam angle of the built-in wash's zoom travel, in degrees.
const ROTATING_WASH_ZOOM_WIDE_DEGREES: f32 = 34.0;

/// Defines the built-in wash's narrow parallel apertures at their focused zoom.
fn rotating_wash_physical() -> nightfall_fixtures::physical::FixturePhysical {
    nightfall_fixtures::physical::FixturePhysical {
        beam_angle: ROTATING_WASH_ZOOM_NARROW_DEGREES,
        field_angle: 1.2,
        lumens: 12000.0,
        color_temperature: None,
        beam_type: nightfall_fixtures::physical::BeamType::Wash,
    }
}

/// Describes the wash's zoom channel as one angular function over its whole DMX range.
///
/// DMX 255 (fully zoomed in) selects the narrowest beam and DMX 0 the widest, matching the
/// operator convention that a higher zoom value focuses the beam. The fixture evaluator reads
/// the function's physical value as the rendered full beam angle.
fn rotating_wash_zoom_function() -> ParameterFunction {
    ParameterFunction {
        name: "Zoom".to_owned(),
        attribute: "Zoom".to_owned(),
        dmx_from: 0,
        dmx_to: 255,
        physical_from: ROTATING_WASH_ZOOM_WIDE_DEGREES,
        physical_to: ROTATING_WASH_ZOOM_NARROW_DEGREES,
        physical_unit: PhysicalUnit::Angle,
        optical: Some(OpticalFunction {
            kind: OpticalFunctionKind::Zoom,
            wheel: 0,
        }),
        ..Default::default()
    }
}

/// Library revision recorded on fixtures patched from the built-in moving spot.
pub(super) const MOVING_SPOT_ASSET_ETAG: &str = "builtin:generic-moving-head-rgbw:v1";
/// Library fingerprint the built-in 16-channel moving spot stores on patched fixtures.
pub(super) const SPOT_16CH_ASSET_ETAG: &str = "builtin:generic-moving-head-spot-16ch:v1";
// The built-in moving spot mimics a compact 60 W RGBW LED beam/spot, the Robe Spikie:
// 4°-28° zoom, 110 mm lens and 1,150 lm (Robe's integrating-sphere figure). With a 1.5×
// field the visualizer's distribution gives about 10,400 lx at 5 m fully zoomed in, against
// Robe's 9,270 lx.
/// Native full beam angle of the built-in moving spot, its widest zoom, in degrees.
const MOVING_SPOT_BEAM_DEGREES: f32 = 28.0;
/// Native full field angle of the built-in moving spot, in degrees.
///
/// Robe publishes no field angle for the Spikie. Single-lens spots put their 10% edge close
/// outside the 50% beam: published GDTF files give 20°/21.9° for the MAC Viper Profile and
/// 24°/35.6° for the MAC Aura wash, so 1.5× the beam sits between the two.
const MOVING_SPOT_FIELD_DEGREES: f32 = 42.0;
/// Full beam angle at the moving spot's tightest zoom, in degrees.
const MOVING_SPOT_ZOOM_NARROW_DEGREES: f32 = 4.0;
/// Total luminous flux of the built-in moving spot, in lumens.
const MOVING_SPOT_LUMENS: f32 = 1150.0;
/// Highest DMX value of the 16-channel spot shutter's open range. Only DMX 0 is open, so every value a
/// show wrote before the channel had functions strobes at the rate it always rendered.
const SPOT_16CH_SHUTTER_OPEN_TO: u32 = 0;
/// Strobe frequency at the slow and fast ends of the 16-channel spot shutter's strobe range, in Hz.
const SPOT_16CH_STROBE_HZ: (f32, f32) = (1.0, 20.0);
/// Beam angle, field angle and lumens of earlier built-in moving spot photometry; shows that
/// still carry one of these exactly get the current photometry on load.
const RETIRED_MOVING_SPOT_PHOTOMETRY: [(f32, f32, f32); 2] =
    [(8.0, 40.0, 20000.0), (8.0, 12.0, 20000.0)];

/// Returns the built-in moving spot's photometry at its widest zoom.
fn moving_spot_physical() -> nightfall_fixtures::physical::FixturePhysical {
    nightfall_fixtures::physical::FixturePhysical {
        beam_angle: MOVING_SPOT_BEAM_DEGREES,
        field_angle: MOVING_SPOT_FIELD_DEGREES,
        lumens: MOVING_SPOT_LUMENS,
        color_temperature: Some(6500.0),
        beam_type: nightfall_fixtures::physical::BeamType::Spot,
    }
}

/// Moves a persisted built-in moving spot that still carries retired photometry onto the
/// current photometry and zoom travel, leaving operator settings such as zoom inversion intact.
/// Photometry an operator changed from the shipped values is kept.
fn normalize_moving_spot_optics(fixture: &mut Fixture) {
    let retired = fixture.physical.as_ref().is_none_or(|physical| {
        RETIRED_MOVING_SPOT_PHOTOMETRY.contains(&(
            physical.beam_angle,
            physical.field_angle,
            physical.lumens,
        ))
    });
    if !retired {
        return;
    }
    fixture.physical = Some(moving_spot_physical());
    if let Some(zoom) = fixture.elements.first_mut().and_then(|head| {
        head.parameters
            .iter_mut()
            .find(|parameter| parameter.attribute == Attribute::Zoom)
    }) {
        zoom.functions = vec![moving_spot_zoom_function()];
    }
}

/// Gives a persisted built-in 16-channel moving spot whose shutter channel predates its functions the
/// shipped open and strobe functions. A shutter that already has functions is left as is.
fn normalize_spot_16ch_shutter(fixture: &mut Fixture) {
    if let Some(shutter) = fixture.elements.first_mut().and_then(|head| {
        head.parameters
            .iter_mut()
            .find(|parameter| parameter.attribute == Attribute::StrobeShutter)
    }) && shutter.functions.is_empty()
    {
        shutter.functions = spot_16ch_shutter_functions();
    }
}

/// Describes the 16-channel moving spot's shutter channel: open at the bottom of its range, then a
/// strobe from slow to fast across the rest.
///
/// The open range keeps DMX 0 steady, as every show written before the channel had
/// functions expects, and the strobe spans the 1 to 20 Hz of GDTF's `Shutter1Strobe`.
fn spot_16ch_shutter_functions() -> Vec<ParameterFunction> {
    vec![
        ParameterFunction {
            name: "Open".to_owned(),
            attribute: "Shutter1".to_owned(),
            dmx_from: 0,
            dmx_to: SPOT_16CH_SHUTTER_OPEN_TO,
            physical_from: 1.0,
            physical_to: 1.0,
            ..Default::default()
        },
        ParameterFunction {
            name: "Strobe".to_owned(),
            attribute: "Shutter1Strobe".to_owned(),
            dmx_from: SPOT_16CH_SHUTTER_OPEN_TO + 1,
            dmx_to: 255,
            physical_from: SPOT_16CH_STROBE_HZ.0,
            physical_to: SPOT_16CH_STROBE_HZ.1,
            physical_unit: PhysicalUnit::Frequency,
            ..Default::default()
        },
    ]
}

/// Describes the moving spot's zoom channel as one angular function over its whole DMX range.
///
/// DMX 0 keeps the native optics and DMX 255 focuses to the narrowest beam, so the fixture
/// evaluator reports the rendered full beam angle directly.
fn moving_spot_zoom_function() -> ParameterFunction {
    ParameterFunction {
        name: "Zoom".to_owned(),
        attribute: "Zoom".to_owned(),
        dmx_from: 0,
        dmx_to: 255,
        physical_from: MOVING_SPOT_BEAM_DEGREES,
        physical_to: MOVING_SPOT_ZOOM_NARROW_DEGREES,
        physical_unit: PhysicalUnit::Angle,
        optical: Some(OpticalFunction {
            kind: OpticalFunctionKind::Zoom,
            wheel: 0,
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use nightfall_builtin_fixtures::create_builtin_fixture;
    use nightfall_dmx::prelude::ParameterValue;
    use nightfall_fixtures::library::virtual_dimmer;

    use super::*;

    /// Creates a built-in fixture in its default mode, as shipped today.
    fn created(model: &str) -> Fixture {
        create_builtin_fixture(1, "Generic", model, "").expect("built-in model")
    }

    /// Builds a built-in wash fixture as shows saved before the built-ins moved to GDTF stored
    /// it: the current profile with the wiring layout those shows carried, which the fix-ups key
    /// on.
    fn saved_with_layout(model: &str, layout: FixtureLayout) -> Fixture {
        let mut fixture = created(model);
        fixture.layout = Some(layout);
        fixture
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

    /// Verifies a built-in moving spot persisted with retired 20,000 lm photometry (8°/40° or 8°/12°)
    /// loads with the current photometry and zoom travel, keeping zoom inversion, while one an
    /// operator retuned is kept.
    #[test]
    fn moving_spot_normalization_replaces_retired_photometry_only() {
        let created = created("Moving Head RGBW");
        let field = created.physical.as_ref().unwrap().field_angle;
        assert!(field < 2.0 * created.physical.as_ref().unwrap().beam_angle);

        let mut stored = created.clone();
        stored.library_asset_etag = Some(MOVING_SPOT_ASSET_ETAG.to_string());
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
        retuned.library_asset_etag = Some(MOVING_SPOT_ASSET_ETAG.to_string());
        let physical = retuned.physical.as_mut().unwrap();
        (physical.beam_angle, physical.field_angle, physical.lumens) = (8.0, 30.0, 20000.0);
        normalize_fixture_profile(&mut retuned);
        assert_eq!(retuned.physical.unwrap().field_angle, 30.0);

        let mut previous = created.clone();
        previous.library_asset_etag = Some(MOVING_SPOT_ASSET_ETAG.to_string());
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
        let mut created = created("Moving Head Spot 16ch");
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
        stored.library_asset_etag = Some(SPOT_16CH_ASSET_ETAG.to_string());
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
        let mut fixture = saved_with_layout(
            "12-segment Rotating Wash Beam",
            FixtureLayout::RotatingWashBeam,
        );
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

        assert_eq!(fixture.physical, Some(rotating_wash_physical()));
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
        let created = created("10-segment Rotating RGBW Bar");
        let mut stored =
            saved_with_layout("10-segment Rotating RGBW Bar", FixtureLayout::LinearWashBar);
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

        assert_eq!(stored.physical, Some(rotating_wash_physical()));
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
        let mut fixture = saved_with_layout(
            "12-segment Rotating Wash Beam",
            FixtureLayout::RotatingWashBeam,
        );
        // Shows saved with the dedicated wash layout predate the Head geometry, and a lost
        // virtual dimmer leaves its colors with no relation to restore.
        fixture.elements.retain(|element| element.label != "Head");
        for element in fixture.elements.iter_mut().skip(1) {
            element
                .parameters
                .retain(|parameter| parameter.attribute != Attribute::Intensity);
            for parameter in &mut element.parameters {
                for function in &mut parameter.functions {
                    function.relations.clear();
                }
            }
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
}
