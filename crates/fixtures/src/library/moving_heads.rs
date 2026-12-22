// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Explicit built-in profiles and compatibility normalization for moving heads.

use nightfall::prelude::Identifiers;
use nightfall_dmx::DmxValueResolution;
use nightfall_dmx::prelude::{Attribute, ParameterValue};
use nightfall_fixture_model::prelude::*;
use uuid::Uuid;

use super::virtual_dimmer::{link_virtual_dimmers, virtual_dimmer_parameter};
use crate::prelude::*;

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
pub(super) fn create_rotating_wash_beam_194(id: u32, make: &str, model: &str) -> Fixture {
    let mut elements = Vec::with_capacity(37);
    let vdim_parameter = virtual_dimmer_parameter();

    elements.push(FixtureElement {
        label: "Control".to_owned(),
        parameters: vec![
            ParameterMetadata {
                dmx_slots: Default::default(),
                functions: Vec::new(),
                default_dmx: None,
                highlight_dmx: None,
                attribute: Attribute::Tilt,
                native_unit: Attribute::Tilt.native_unit(),
                value_polarity: Attribute::Tilt.value_polarity(),
                is_inverted: false,
                is_snap: false,
                max: 270.0,
                offset: ParameterValue::Absolute { value: 0.0 },
                merge_type: MergeStrategy::LTP,
                min: 0.0,
                resolution: DmxValueResolution::Fine,
                scaled_by_intensity_masters: false,
            },
            custom_parameter("Tilt Speed"),
            ParameterMetadata {
                functions: vec![rotating_wash_zoom_function()],
                ..parameter(
                    Attribute::Zoom,
                    DmxValueResolution::Coarse,
                    MergeStrategy::LTP,
                    false,
                )
            },
            parameter(
                Attribute::Intensity,
                DmxValueResolution::Coarse,
                MergeStrategy::HTP,
                true,
            ),
            parameter(
                Attribute::StrobeRate,
                DmxValueResolution::Coarse,
                MergeStrategy::LTP,
                false,
            ),
            custom_parameter("All Beams Red"),
            custom_parameter("All Beams Green"),
            custom_parameter("All Beams Blue"),
            custom_parameter("All Beams White"),
            custom_parameter("Main Light Mode"),
            custom_parameter("All Beams Optical Speed"),
            custom_parameter("Main Light Background Color"),
            custom_parameter("Main Light Background Color Tone"),
            custom_parameter("Aux Strobe Light"),
            custom_parameter("Aux Strips Red"),
            custom_parameter("Aux Strips Green"),
            custom_parameter("Aux Strips Blue"),
            custom_parameter("Aux Strips White"),
            custom_parameter("Aux Strips Yellow"),
            custom_parameter("Aux Strips Light Mode"),
            custom_parameter("Aux Strips Light Speed"),
            custom_parameter("Aux Strips Light Direction"),
            custom_parameter("Aux Strips Background Color"),
            custom_parameter("Aux Strips Background Color Tone"),
            custom_parameter("Reset Light"),
        ],
    });

    let beam_parameters = vec![
        vdim_parameter.clone(),
        parameter(
            Attribute::Red,
            DmxValueResolution::Coarse,
            MergeStrategy::LTP,
            false,
        ),
        parameter(
            Attribute::Green,
            DmxValueResolution::Coarse,
            MergeStrategy::LTP,
            false,
        ),
        parameter(
            Attribute::Blue,
            DmxValueResolution::Coarse,
            MergeStrategy::LTP,
            false,
        ),
        parameter(
            Attribute::White,
            DmxValueResolution::Coarse,
            MergeStrategy::LTP,
            false,
        ),
    ];

    for index in 1..=12 {
        elements.push(FixtureElement {
            label: format!("Beam {}", index),
            parameters: beam_parameters.clone(),
        });
    }

    let strip_parameters = vec![
        vdim_parameter,
        parameter(
            Attribute::Red,
            DmxValueResolution::Coarse,
            MergeStrategy::LTP,
            false,
        ),
        parameter(
            Attribute::Green,
            DmxValueResolution::Coarse,
            MergeStrategy::LTP,
            false,
        ),
        parameter(
            Attribute::Blue,
            DmxValueResolution::Coarse,
            MergeStrategy::LTP,
            false,
        ),
        parameter(
            Attribute::White,
            DmxValueResolution::Coarse,
            MergeStrategy::LTP,
            false,
        ),
        parameter(
            Attribute::Yellow,
            DmxValueResolution::Coarse,
            MergeStrategy::LTP,
            false,
        ),
    ];

    for index in 1..=12 {
        elements.push(FixtureElement {
            label: format!("Top Strip Pixel {}", index),
            parameters: strip_parameters.clone(),
        });
    }

    for index in 1..=12 {
        elements.push(FixtureElement {
            label: format!("Bottom Strip Pixel {}", index),
            parameters: strip_parameters.clone(),
        });
    }

    Fixture {
        identifiers: Identifiers {
            id,
            uid: Uuid::new_v4(),
            ..Default::default()
        },
        make: make.to_owned(),
        model: model.to_owned(),
        mode: String::new(),
        elements,
        physical: Some(rotating_wash_physical()),
        placement: FixturePlacement::default(),
        layout: Some(FixtureLayout::RotatingWashBeam),
        library_asset_etag: None,
        rig_source: None,
    }
}

/// Narrowest full beam angle of the built-in wash's zoom travel, in degrees.
const ROTATING_WASH_ZOOM_NARROW_DEGREES: f32 = 1.0;
/// Widest full beam angle of the built-in wash's zoom travel, in degrees.
const ROTATING_WASH_ZOOM_WIDE_DEGREES: f32 = 34.0;

/// Defines the built-in wash's narrow parallel apertures at their focused zoom.
fn rotating_wash_physical() -> crate::physical::FixturePhysical {
    crate::physical::FixturePhysical {
        beam_angle: ROTATING_WASH_ZOOM_NARROW_DEGREES,
        field_angle: 1.2,
        lumens: 12000.0,
        color_temperature: None,
        beam_type: crate::physical::BeamType::Wash,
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
fn moving_spot_physical() -> crate::physical::FixturePhysical {
    crate::physical::FixturePhysical {
        beam_angle: MOVING_SPOT_BEAM_DEGREES,
        field_angle: MOVING_SPOT_FIELD_DEGREES,
        lumens: MOVING_SPOT_LUMENS,
        color_temperature: Some(6500.0),
        beam_type: crate::physical::BeamType::Spot,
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

/// Creates parameter metadata for a built-in fixture channel.
fn parameter(
    attribute: Attribute,
    resolution: DmxValueResolution,
    merge_type: MergeStrategy,
    scaled_by_intensity_masters: bool,
) -> ParameterMetadata {
    ParameterMetadata {
        dmx_slots: Default::default(),
        functions: Vec::new(),
        default_dmx: None,
        highlight_dmx: None,
        native_unit: attribute.native_unit(),
        value_polarity: attribute.value_polarity(),
        attribute,
        is_inverted: false,
        is_snap: false,
        max: 255.0,
        offset: ParameterValue::Absolute { value: 0.0 },
        merge_type,
        min: 0.0,
        resolution,
        scaled_by_intensity_masters,
    }
}

/// Creates coarse custom parameter metadata for documented but visually ignored channels.
fn custom_parameter(label: &str) -> ParameterMetadata {
    parameter(
        Attribute::Custom {
            label: label.to_owned(),
        },
        DmxValueResolution::Coarse,
        MergeStrategy::LTP,
        false,
    )
}

/// Creates a Generic 16-channel moving spot profile in hardware channel order.
pub(super) fn create_moving_spot_16ch(id: u32, make: &str, model: &str) -> Fixture {
    use crate::physical::{BeamType, FixturePhysical};

    let mut pan = parameter(
        Attribute::Pan,
        DmxValueResolution::Fine,
        MergeStrategy::LTP,
        false,
    );
    pan.max = 540.0;

    let mut tilt = parameter(
        Attribute::Tilt,
        DmxValueResolution::Fine,
        MergeStrategy::LTP,
        false,
    );
    tilt.max = 270.0;

    let mut strobe_shutter = parameter(
        Attribute::StrobeShutter,
        DmxValueResolution::Coarse,
        MergeStrategy::LTP,
        false,
    );
    strobe_shutter.is_snap = true;
    strobe_shutter.functions = spot_16ch_shutter_functions();

    let mut color_wheel = custom_parameter("Color Wheel");
    color_wheel.is_snap = true;

    let mut gobo = parameter(
        Attribute::Gobo,
        DmxValueResolution::Coarse,
        MergeStrategy::LTP,
        false,
    );
    gobo.is_snap = true;

    let mut prism = parameter(
        Attribute::Prism,
        DmxValueResolution::Coarse,
        MergeStrategy::LTP,
        false,
    );
    prism.is_snap = true;

    let mut auto_run = custom_parameter("Auto Run");
    auto_run.is_snap = true;

    let mut reset = custom_parameter("Reset");
    reset.is_snap = true;

    let parameters = vec![
        pan,
        tilt,
        custom_parameter("Pan/Tilt Speed"),
        parameter(
            Attribute::Intensity,
            DmxValueResolution::Coarse,
            MergeStrategy::HTP,
            true,
        ),
        strobe_shutter,
        color_wheel,
        gobo,
        prism,
        parameter(
            Attribute::Frost,
            DmxValueResolution::Coarse,
            MergeStrategy::LTP,
            false,
        ),
        parameter(
            Attribute::Focus,
            DmxValueResolution::Coarse,
            MergeStrategy::LTP,
            false,
        ),
        auto_run,
        reset,
        custom_parameter("Ring Color"),
        custom_parameter("Ring Speed"),
    ];

    let physical = FixturePhysical {
        beam_angle: 8.0,
        field_angle: 15.0,
        lumens: 8000.0,
        color_temperature: Some(6500.0),
        beam_type: BeamType::Spot,
    };

    Fixture {
        identifiers: Identifiers {
            id,
            uid: Uuid::new_v4(),
            ..Default::default()
        },
        make: make.to_owned(),
        model: model.to_owned(),
        mode: String::new(),
        elements: vec![FixtureElement {
            label: "Head".to_owned(),
            parameters,
        }],
        physical: Some(physical),
        placement: FixturePlacement::default(),
        layout: Some(FixtureLayout::MovingHead),
        library_asset_etag: None,
        rig_source: None,
    }
}

/// Creates a moving spot fixture with single element containing all parameters.
///
/// Includes: Intensity, Pan (16-bit), Tilt (16-bit), Red, Green, Blue, White, Zoom
pub(super) fn create_moving_spot(id: u32, make: &str, model: &str) -> Fixture {
    let parameters = vec![
        ParameterMetadata {
            dmx_slots: Default::default(),
            functions: Vec::new(),
            default_dmx: None,
            highlight_dmx: None,
            attribute: Attribute::Intensity,
            native_unit: Attribute::Intensity.native_unit(),
            value_polarity: Attribute::Intensity.value_polarity(),
            is_inverted: false,
            is_snap: false,
            max: 255.0,
            offset: ParameterValue::Absolute { value: 0.0 },
            merge_type: MergeStrategy::HTP,
            min: 0.0,
            resolution: DmxValueResolution::Coarse,
            scaled_by_intensity_masters: true,
        },
        ParameterMetadata {
            dmx_slots: Default::default(),
            functions: Vec::new(),
            default_dmx: None,
            highlight_dmx: None,
            attribute: Attribute::Pan,
            native_unit: Attribute::Pan.native_unit(),
            value_polarity: Attribute::Pan.value_polarity(),
            is_inverted: false,
            is_snap: false,
            max: 540.0,
            offset: ParameterValue::Absolute { value: 0.0 },
            merge_type: MergeStrategy::LTP,
            min: 0.0,
            resolution: DmxValueResolution::Fine,
            scaled_by_intensity_masters: false,
        },
        ParameterMetadata {
            dmx_slots: Default::default(),
            functions: Vec::new(),
            default_dmx: None,
            highlight_dmx: None,
            attribute: Attribute::Tilt,
            native_unit: Attribute::Tilt.native_unit(),
            value_polarity: Attribute::Tilt.value_polarity(),
            is_inverted: false,
            is_snap: false,
            max: 270.0,
            offset: ParameterValue::Absolute { value: 0.0 },
            merge_type: MergeStrategy::LTP,
            min: 0.0,
            resolution: DmxValueResolution::Fine,
            scaled_by_intensity_masters: false,
        },
        ParameterMetadata {
            dmx_slots: Default::default(),
            functions: Vec::new(),
            default_dmx: None,
            highlight_dmx: None,
            attribute: Attribute::Red,
            native_unit: Attribute::Red.native_unit(),
            value_polarity: Attribute::Red.value_polarity(),
            is_inverted: false,
            is_snap: false,
            max: 255.0,
            offset: ParameterValue::Absolute { value: 0.0 },
            merge_type: MergeStrategy::LTP,
            min: 0.0,
            resolution: DmxValueResolution::Coarse,
            scaled_by_intensity_masters: false,
        },
        ParameterMetadata {
            dmx_slots: Default::default(),
            functions: Vec::new(),
            default_dmx: None,
            highlight_dmx: None,
            attribute: Attribute::Green,
            native_unit: Attribute::Green.native_unit(),
            value_polarity: Attribute::Green.value_polarity(),
            is_inverted: false,
            is_snap: false,
            max: 255.0,
            offset: ParameterValue::Absolute { value: 0.0 },
            merge_type: MergeStrategy::LTP,
            min: 0.0,
            resolution: DmxValueResolution::Coarse,
            scaled_by_intensity_masters: false,
        },
        ParameterMetadata {
            dmx_slots: Default::default(),
            functions: Vec::new(),
            default_dmx: None,
            highlight_dmx: None,
            attribute: Attribute::Blue,
            native_unit: Attribute::Blue.native_unit(),
            value_polarity: Attribute::Blue.value_polarity(),
            is_inverted: false,
            is_snap: false,
            max: 255.0,
            offset: ParameterValue::Absolute { value: 0.0 },
            merge_type: MergeStrategy::LTP,
            min: 0.0,
            resolution: DmxValueResolution::Coarse,
            scaled_by_intensity_masters: false,
        },
        ParameterMetadata {
            dmx_slots: Default::default(),
            functions: Vec::new(),
            default_dmx: None,
            highlight_dmx: None,
            attribute: Attribute::White,
            native_unit: Attribute::White.native_unit(),
            value_polarity: Attribute::White.value_polarity(),
            is_inverted: false,
            is_snap: false,
            max: 255.0,
            offset: ParameterValue::Absolute { value: 0.0 },
            merge_type: MergeStrategy::LTP,
            min: 0.0,
            resolution: DmxValueResolution::Coarse,
            scaled_by_intensity_masters: false,
        },
        ParameterMetadata {
            dmx_slots: Default::default(),
            functions: vec![moving_spot_zoom_function()],
            default_dmx: None,
            highlight_dmx: None,
            attribute: Attribute::Zoom,
            native_unit: Attribute::Zoom.native_unit(),
            value_polarity: Attribute::Zoom.value_polarity(),
            is_inverted: false,
            is_snap: false,
            max: 255.0,
            offset: ParameterValue::Absolute { value: 0.0 },
            merge_type: MergeStrategy::LTP,
            min: 0.0,
            resolution: DmxValueResolution::Coarse,
            scaled_by_intensity_masters: false,
        },
    ];

    let physical = moving_spot_physical();

    Fixture {
        identifiers: Identifiers {
            id,
            uid: Uuid::new_v4(),
            ..Default::default()
        },
        make: make.to_owned(),
        model: model.to_owned(),
        mode: String::new(), // Built-in fixture, no library mode
        elements: vec![FixtureElement {
            label: "Head".to_owned(),
            parameters,
        }],
        physical: Some(physical),
        placement: FixturePlacement::default(),
        layout: Some(FixtureLayout::MovingHead),
        library_asset_etag: None,
        rig_source: None,
    }
}

/// Creates a ten-segment rotating RGBW bar with tilt, zoom, and master intensity controls.
pub(super) fn create_linear_wash_bar(id: u32, make: &str, model: &str) -> Fixture {
    let mut fixture = create_rotating_wash_beam_194(id, make, model);
    fixture.layout = Some(FixtureLayout::LinearWashBar);
    fixture.elements.truncate(11);
    fixture.elements[0].parameters.retain(|parameter| {
        matches!(
            parameter.attribute,
            Attribute::Tilt | Attribute::Zoom | Attribute::Intensity
        )
    });
    fixture
}
