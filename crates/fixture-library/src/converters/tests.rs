// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Unit tests for fixture converters

#[cfg(test)]
mod ofl_tests {
    use nightfall_dmx::prelude::*;
    use nightfall_fixture_model::prelude::*;
    use nightfall_fixtures::prelude::*;

    use super::super::ofl::*;

    #[test]
    fn test_map_color_to_attribute() {
        assert_eq!(map_color_to_attribute("red"), Some(Attribute::Red));
        assert_eq!(map_color_to_attribute("Red"), Some(Attribute::Red));
        assert_eq!(map_color_to_attribute("RED"), Some(Attribute::Red));
        assert_eq!(map_color_to_attribute("green"), Some(Attribute::Green));
        assert_eq!(map_color_to_attribute("blue"), Some(Attribute::Blue));
        assert_eq!(map_color_to_attribute("white"), Some(Attribute::White));
        assert_eq!(
            map_color_to_attribute("warm white"),
            Some(Attribute::WarmWhite)
        );
        assert_eq!(
            map_color_to_attribute("cool white"),
            Some(Attribute::CoolWhite)
        );
        assert_eq!(
            map_color_to_attribute("Cold White"),
            Some(Attribute::CoolWhite)
        );
        assert_eq!(map_color_to_attribute("amber"), Some(Attribute::Amber));
        assert_eq!(map_color_to_attribute("uv"), Some(Attribute::UV));
        assert_eq!(map_color_to_attribute("cyan"), Some(Attribute::Cyan));
        assert_eq!(map_color_to_attribute("magenta"), Some(Attribute::Magenta));
        assert_eq!(map_color_to_attribute("yellow"), Some(Attribute::Yellow));
    }

    #[test]
    fn test_map_color_to_attribute_custom() {
        let attr = map_color_to_attribute("lime");
        assert!(matches!(attr, Some(Attribute::Custom { label }) if label == "lime Intensity"));
    }

    #[test]
    fn test_map_channel_key_to_attribute() {
        assert_eq!(
            map_channel_key_to_attribute("Dimmer"),
            Some(Attribute::Intensity)
        );
        assert_eq!(
            map_channel_key_to_attribute("Intensity"),
            Some(Attribute::Intensity)
        );
        assert_eq!(map_channel_key_to_attribute("Pan"), Some(Attribute::Pan));
        assert_eq!(map_channel_key_to_attribute("Tilt"), Some(Attribute::Tilt));
        assert_eq!(map_channel_key_to_attribute("Red"), Some(Attribute::Red));
        assert_eq!(
            map_channel_key_to_attribute("Green"),
            Some(Attribute::Green)
        );
        assert_eq!(map_channel_key_to_attribute("Blue"), Some(Attribute::Blue));
        assert_eq!(map_channel_key_to_attribute("Zoom"), Some(Attribute::Zoom));
    }

    /// Verifies channel keys without a standard attribute map to custom attributes, while
    /// focus keys resolve to the standard Focus attribute.
    #[test]
    fn test_map_channel_key_to_attribute_custom() {
        assert_eq!(
            map_channel_key_to_attribute("Focus"),
            Some(Attribute::Focus)
        );

        let attr = map_channel_key_to_attribute("Iris");
        assert!(matches!(attr, Some(Attribute::Custom { label }) if label == "Iris"));

        let attr = map_channel_key_to_attribute("Shutter");
        assert_eq!(attr, Some(Attribute::StrobeShutter));
    }

    #[test]
    fn test_infer_beam_type_wash() {
        assert_eq!(
            infer_beam_type_from_categories(&["Wash".to_string()]),
            BeamType::Wash
        );
        assert_eq!(
            infer_beam_type_from_categories(&["Blinder".to_string()]),
            BeamType::Wash
        );
        assert_eq!(
            infer_beam_type_from_categories(&["Strobe".to_string()]),
            BeamType::Wash
        );
        assert_eq!(
            infer_beam_type_from_categories(&["Effect".to_string()]),
            BeamType::Wash
        );
        assert_eq!(
            infer_beam_type_from_categories(&["Matrix".to_string()]),
            BeamType::Wash
        );
        assert_eq!(
            infer_beam_type_from_categories(&["Pixel Bar".to_string()]),
            BeamType::Wash
        );
    }

    #[test]
    fn test_infer_beam_type_spot() {
        assert_eq!(
            infer_beam_type_from_categories(&["Spot".to_string()]),
            BeamType::Spot
        );
        assert_eq!(
            infer_beam_type_from_categories(&["Profile".to_string()]),
            BeamType::Spot
        );
        assert_eq!(
            infer_beam_type_from_categories(&["Moving Head".to_string(), "Gobo".to_string()]),
            BeamType::Spot
        );
    }

    #[test]
    fn test_infer_beam_type_fresnel() {
        assert_eq!(
            infer_beam_type_from_categories(&["Fresnel".to_string()]),
            BeamType::Fresnel
        );
    }

    #[test]
    fn test_infer_beam_type_pc() {
        assert_eq!(
            infer_beam_type_from_categories(&["PC".to_string()]),
            BeamType::Pc
        );
        assert_eq!(
            infer_beam_type_from_categories(&["Plano-Convex".to_string()]),
            BeamType::Pc
        );
    }

    #[test]
    fn test_infer_beam_type_case_insensitive() {
        assert_eq!(
            infer_beam_type_from_categories(&["WASH".to_string()]),
            BeamType::Wash
        );
        assert_eq!(
            infer_beam_type_from_categories(&["spot".to_string()]),
            BeamType::Spot
        );
        assert_eq!(
            infer_beam_type_from_categories(&["FrEsNeL".to_string()]),
            BeamType::Fresnel
        );
    }

    #[test]
    fn test_matrix_fixture_conversion() {
        use open_fixture_library::OflFixture;

        use super::super::ofl::*;

        // Create a simple matrix fixture JSON
        let matrix_fixture_json = r#"{
            "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
            "name": "Test Matrix 4x1",
            "categories": ["Matrix", "Pixel Bar"],
            "meta": {
                "authors": ["Test"],
                "createDate": "2024-01-01",
                "lastModifyDate": "2024-01-01"
            },
            "matrix": {
                "pixelKeys": [
                    [["1", "2", "3", "4"]]
                ]
            },
            "templateChannels": {
                "$pixelKey Red": {
                    "name": "Red",
                    "capabilities": [
                        {
                            "type": "ColorIntensity",
                            "color": "Red",
                            "dmxRange": [0, 255]
                        }
                    ]
                },
                "$pixelKey Green": {
                    "name": "Green",
                    "capabilities": [
                        {
                            "type": "ColorIntensity",
                            "color": "Green",
                            "dmxRange": [0, 255]
                        }
                    ]
                },
                "$pixelKey Blue": {
                    "name": "Blue",
                    "capabilities": [
                        {
                            "type": "ColorIntensity",
                            "color": "Blue",
                            "dmxRange": [0, 255]
                        }
                    ]
                }
            },
            "availableChannels": {
                "Master Dimmer": {
                    "capabilities": [
                        {
                            "type": "Intensity",
                            "dmxRange": [0, 255]
                        }
                    ]
                }
            },
            "modes": [
                {
                    "name": "4-channel",
                    "channels": [
                        "Master Dimmer",
                        "1 Red", "1 Green", "1 Blue",
                        "2 Red", "2 Green", "2 Blue",
                        "3 Red", "3 Green", "3 Blue",
                        "4 Red", "4 Green", "4 Blue"
                    ]
                }
            ]
        }"#;

        let ofl = OflFixture::from_json(matrix_fixture_json)
            .expect("Failed to parse matrix fixture JSON");
        let (fixture, _geometry) =
            convert_ofl_to_fixture(&ofl, "4-channel", 1).expect("Failed to convert matrix fixture");

        // Should have 5 elements: 1 master + 4 pixels
        assert_eq!(fixture.elements.len(), 5);

        // First element should be the master
        assert_eq!(fixture.elements[0].label, "Master");
        assert_eq!(fixture.elements[0].parameters.len(), 1);
        assert_eq!(
            fixture.elements[0].parameters[0].attribute,
            Attribute::Intensity
        );
        assert_eq!(
            fixture.elements[0].parameters[0].merge_type,
            MergeStrategy::HTP
        );

        // Next 4 elements should be pixels
        for (i, element) in fixture.elements.iter().enumerate().skip(1).take(4) {
            assert_eq!(element.label, format!("Pixel {}", i));
            assert_eq!(element.parameters.len(), 3); // R, G, B

            // Check that we have RGB parameters
            let has_red = element
                .parameters
                .iter()
                .any(|p| p.attribute == Attribute::Red);
            let has_green = element
                .parameters
                .iter()
                .any(|p| p.attribute == Attribute::Green);
            let has_blue = element
                .parameters
                .iter()
                .any(|p| p.attribute == Attribute::Blue);

            assert!(has_red, "Pixel {} missing Red", i);
            assert!(has_green, "Pixel {} missing Green", i);
            assert!(has_blue, "Pixel {} missing Blue", i);
            assert!(
                element
                    .parameters
                    .iter()
                    .all(|p| p.merge_type == MergeStrategy::LTP),
                "Pixel {} color channels should merge LTP",
                i
            );
        }
    }

    #[test]
    fn test_non_matrix_fixture_single_element() {
        use open_fixture_library::OflFixture;

        use super::super::ofl::*;

        // Create a simple non-matrix fixture JSON
        let fixture_json = r#"{
            "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
            "name": "Test Par",
            "categories": ["Dimmer"],
            "meta": {
                "authors": ["Test"],
                "createDate": "2024-01-01",
                "lastModifyDate": "2024-01-01"
            },
            "availableChannels": {
                "Dimmer": {
                    "capabilities": [
                        {
                            "type": "Intensity",
                            "dmxRange": [0, 255]
                        }
                    ]
                }
            },
            "modes": [
                {
                    "name": "1-channel",
                    "channels": ["Dimmer"]
                }
            ]
        }"#;

        let ofl = OflFixture::from_json(fixture_json).expect("Failed to parse fixture JSON");
        let (fixture, _geometry) =
            convert_ofl_to_fixture(&ofl, "1-channel", 1).expect("Failed to convert fixture");

        // Should have only 1 element labeled "Main"
        assert_eq!(fixture.elements.len(), 1);
        assert_eq!(fixture.elements[0].label, "Main");
        assert_eq!(fixture.elements[0].parameters.len(), 1);
        assert_eq!(
            fixture.elements[0].parameters[0].attribute,
            Attribute::Intensity
        );
        assert_eq!(
            fixture.elements[0].parameters[0].native_unit,
            ParameterUnit::Percent
        );
        // A profile without a physical block still gets the backend's photometry defaults.
        let physical = fixture.physical.expect("default photometry");
        assert_eq!((physical.beam_angle, physical.field_angle), (15.0, 40.0));
        assert_eq!(physical.lumens, DEFAULT_LUMENS);
    }

    /// Verifies a colorless OFL Color Intensity channel imports as the dimmer when it is the only
    /// one, and as a custom "Color Intensity" next to a real dimmer, so no element has two
    /// `Intensity` parameters.
    #[test]
    fn test_colorless_color_intensity_imports_as_dimmer_unless_one_exists() {
        use open_fixture_library::OflFixture;

        use super::super::ofl::*;

        let fixture_json = r#"{
            "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
            "name": "Test Wash",
            "categories": ["Color Changer"],
            "meta": {
                "authors": ["Test"],
                "createDate": "2024-01-01",
                "lastModifyDate": "2024-01-01"
            },
            "availableChannels": {
                "Dimmer": { "capabilities": [{ "type": "Intensity", "dmxRange": [0, 255] }] },
                "Color Level": { "capabilities": [{ "type": "ColorIntensity", "dmxRange": [0, 255] }] },
                "Red": { "capabilities": [{ "type": "ColorIntensity", "color": "Red", "dmxRange": [0, 255] }] }
            },
            "modes": [
                { "name": "with-dimmer", "channels": ["Dimmer", "Color Level", "Red"] },
                { "name": "without-dimmer", "channels": ["Color Level", "Red"] }
            ]
        }"#;

        let ofl = OflFixture::from_json(fixture_json).expect("fixture JSON should parse");
        let attributes = |mode: &str| -> Vec<Attribute> {
            let (fixture, _) = convert_ofl_to_fixture(&ofl, mode, 1).expect("mode should convert");
            fixture.elements[0]
                .parameters
                .iter()
                .map(|parameter| parameter.attribute.clone())
                .collect()
        };

        assert_eq!(
            attributes("with-dimmer"),
            vec![
                Attribute::Intensity,
                Attribute::Custom {
                    label: "Color Intensity".to_string()
                },
                Attribute::Red,
            ]
        );
        assert_eq!(
            attributes("without-dimmer"),
            vec![Attribute::Intensity, Attribute::Red]
        );
    }

    /// Verifies OFL channels without a `precedence` field merge HTP for intensity and LTP
    /// otherwise, while an explicit `precedence` still overrides the attribute default.
    #[test]
    fn test_missing_precedence_defaults_by_attribute() {
        use open_fixture_library::OflFixture;

        use super::super::ofl::*;

        let fixture_json = r#"{
            "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
            "name": "Test RGB Par",
            "categories": ["Color Changer"],
            "meta": {
                "authors": ["Test"],
                "createDate": "2024-01-01",
                "lastModifyDate": "2024-01-01"
            },
            "availableChannels": {
                "Dimmer": {
                    "capabilities": [{ "type": "Intensity", "dmxRange": [0, 255] }]
                },
                "Red": {
                    "capabilities": [{ "type": "ColorIntensity", "color": "Red", "dmxRange": [0, 255] }]
                },
                "Green": {
                    "precedence": "HTP",
                    "capabilities": [{ "type": "ColorIntensity", "color": "Green", "dmxRange": [0, 255] }]
                },
                "Master": {
                    "precedence": "LTP",
                    "capabilities": [{ "type": "Intensity", "dmxRange": [0, 255] }]
                }
            },
            "modes": [{
                "name": "4-channel",
                "channels": ["Dimmer", "Red", "Green", "Master"]
            }]
        }"#;

        let ofl = OflFixture::from_json(fixture_json).expect("fixture JSON should parse");
        let (fixture, _) =
            convert_ofl_to_fixture(&ofl, "4-channel", 1).expect("fixture should convert");
        let merge_types: Vec<_> = fixture.elements[0]
            .parameters
            .iter()
            .map(|parameter| (parameter.attribute.clone(), parameter.merge_type.clone()))
            .collect();

        assert_eq!(
            merge_types,
            vec![
                (Attribute::Intensity, MergeStrategy::HTP),
                (Attribute::Red, MergeStrategy::LTP),
                (Attribute::Green, MergeStrategy::HTP),
                (Attribute::Intensity, MergeStrategy::LTP),
            ]
        );
    }

    /// Verifies Pan and Tilt take their degree range from the capabilities' angles, a
    /// reversed range inverts the parameter, and percentage angles stay unitless.
    #[test]
    fn position_channels_use_capability_angles() {
        use open_fixture_library::OflFixture;

        use super::super::ofl::*;

        let fixture_json = r#"{
            "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
            "name": "Test Moving Head",
            "categories": ["Moving Head"],
            "meta": { "authors": ["Test"], "createDate": "2024-01-01", "lastModifyDate": "2024-01-01" },
            "availableChannels": {
                "Pan": {
                    "fineChannelAliases": ["Pan fine"],
                    "dmxValueResolution": "16bit",
                    "capability": { "type": "Pan", "angleStart": "0deg", "angleEnd": "540deg" }
                },
                "Tilt": {
                    "fineChannelAliases": ["Tilt fine"],
                    "capabilities": [
                        { "dmxRange": [0, 32767], "type": "Tilt", "angleStart": "270deg", "angleEnd": "135deg" },
                        { "dmxRange": [32768, 65535], "type": "Tilt", "angleStart": "135deg", "angleEnd": "0deg" }
                    ]
                },
                "Pan 2": {
                    "capability": { "type": "Pan", "angleStart": "0%", "angleEnd": "100%" }
                }
            },
            "modes": [{
                "name": "16-bit",
                "channels": ["Pan", "Pan fine", "Tilt", "Tilt fine", "Pan 2"]
            }]
        }"#;

        let ofl = OflFixture::from_json(fixture_json).expect("fixture JSON should parse");
        let (fixture, _) =
            convert_ofl_to_fixture(&ofl, "16-bit", 1).expect("fixture should convert");
        let [pan, tilt, relative_pan] = &fixture.elements[0].parameters[..] else {
            panic!("expected three parameters");
        };

        assert_eq!(pan.native_unit, ParameterUnit::Degrees);
        assert_eq!(pan.resolution, DmxValueResolution::Fine);
        assert_eq!(pan.logical_min(), -270.0);
        assert_eq!(pan.logical_max(), 270.0);
        assert!(!pan.is_inverted);
        assert_eq!(tilt.native_unit, ParameterUnit::Degrees);
        assert_eq!(tilt.logical_min(), -135.0);
        assert_eq!(tilt.logical_max(), 135.0);
        assert!(tilt.is_inverted);
        assert_eq!(relative_pan.native_unit, ParameterUnit::Percent);
    }

    /// Verifies a channel with a single `capability` takes its attribute from it, and that
    /// declared default and highlight values reach the parameter at the mode's width.
    #[test]
    fn single_capability_and_default_values_convert() {
        use open_fixture_library::OflFixture;

        let fixture_json = r#"{
            "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
            "name": "Test Par",
            "categories": ["Color Changer"],
            "meta": { "authors": ["Test"], "createDate": "2024-01-01", "lastModifyDate": "2024-01-01" },
            "availableChannels": {
                "Ch A": {
                    "fineChannelAliases": ["Ch A fine"],
                    "defaultValue": 32768,
                    "highlightValue": "100%",
                    "capability": { "type": "ColorIntensity", "color": "Red" }
                },
                "Ch B": { "capability": { "type": "Intensity" } }
            },
            "modes": [
                { "name": "16-bit", "channels": ["Ch A", "Ch A fine", "Ch B"] },
                { "name": "8-bit", "channels": ["Ch A", "Ch B"] }
            ]
        }"#;
        let ofl = OflFixture::from_json(fixture_json).expect("fixture JSON should parse");

        let (fixture, _) = convert_ofl_to_fixture(&ofl, "16-bit", 1).expect("16-bit mode");
        let red = &fixture.elements[0].parameters[0];
        assert_eq!(red.attribute, Attribute::Red);
        assert_eq!(red.default_dmx, Some(32768));
        assert_eq!(red.highlight_dmx, Some(65535));
        let dimmer = &fixture.elements[0].parameters[1];
        assert_eq!(dimmer.attribute, Attribute::Intensity);
        assert_eq!((dimmer.default_dmx, dimmer.highlight_dmx), (None, None));

        let (fixture, _) = convert_ofl_to_fixture(&ofl, "8-bit", 1).expect("8-bit mode");
        let red = &fixture.elements[0].parameters[0];
        assert_eq!(red.default_dmx, Some(128));
        assert_eq!(red.highlight_dmx, Some(255));
    }

    /// Verifies switching channel aliases become parameters of the channel their trigger
    /// selects by default, falling back to the first channel when the default selects
    /// none, and that a fine alias listed beside a switching alias widens it.
    #[test]
    fn switching_aliases_resolve_to_their_default_channel() {
        use open_fixture_library::OflFixture;

        let fixture_json = r#"{
            "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
            "name": "Test Mover",
            "categories": ["Moving Head"],
            "meta": { "authors": ["Test"], "createDate": "2024-01-01", "lastModifyDate": "2024-01-01" },
            "availableChannels": {
                "Mode": {
                    "capabilities": [
                        { "dmxRange": [0, 127], "type": "Generic", "switchChannels": { "Red / Speed": "Red", "Macro": null } },
                        { "dmxRange": [128, 255], "type": "Generic", "switchChannels": { "Red / Speed": "Speed", "Macro": "Shutter" } }
                    ]
                },
                "Red": {
                    "fineChannelAliases": ["Red fine"],
                    "capability": { "type": "ColorIntensity", "color": "Red" }
                },
                "Speed": { "capability": { "type": "Speed" } },
                "Shutter": { "capability": { "type": "ShutterStrobe" } }
            },
            "modes": [{ "name": "5-channel", "channels": ["Mode", "Red / Speed", "Red fine", "Macro", "Shutter"] }]
        }"#;
        let ofl = OflFixture::from_json(fixture_json).expect("fixture JSON should parse");
        let (fixture, _) = convert_ofl_to_fixture(&ofl, "5-channel", 1).expect("mode");
        let main = "Main".to_string();
        assert_eq!(
            slot_layout(&fixture),
            vec![
                (
                    main.clone(),
                    Attribute::Custom {
                        label: "Mode".into()
                    },
                    vec![1]
                ),
                (main.clone(), Attribute::Red, vec![2, 3]),
                (main.clone(), Attribute::StrobeShutter, vec![4]),
                (main, Attribute::StrobeShutter, vec![5]),
            ]
        );
    }

    /// Verifies a template-only matrix built from `pixelCount` and `matrixChannels`
    /// inserts converts to one element per pixel and per pixel group, on the addresses
    /// the inserts lay out.
    #[test]
    fn matrix_inserts_create_pixel_and_group_elements() {
        use open_fixture_library::OflFixture;

        let fixture_json = r#"{
            "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
            "name": "Test Panel",
            "categories": ["Matrix"],
            "meta": { "authors": ["Test"], "createDate": "2024-01-01", "lastModifyDate": "2024-01-01" },
            "matrix": {
                "pixelCount": [2, 2, 1],
                "pixelGroups": { "Top": { "y": ["=1"] } }
            },
            "templateChannels": {
                "Dimmer $pixelKey": { "capability": { "type": "Intensity" } },
                "Red $pixelKey": { "capability": { "type": "ColorIntensity", "color": "Red" } }
            },
            "modes": [{
                "name": "Grid",
                "channels": [
                    { "insert": "matrixChannels", "repeatFor": "eachPixelGroup", "channelOrder": "perPixel", "templateChannels": ["Dimmer $pixelKey"] },
                    { "insert": "matrixChannels", "repeatFor": "eachPixelYXZ", "channelOrder": "perChannel", "templateChannels": ["Red $pixelKey", null] }
                ]
            }]
        }"#;
        let ofl = OflFixture::from_json(fixture_json).expect("fixture JSON should parse");
        let (fixture, _) = convert_ofl_to_fixture(&ofl, "Grid", 1).expect("grid mode");
        assert_eq!(
            slot_layout(&fixture),
            vec![
                ("Pixel 1-1".into(), Attribute::Red, vec![2]),
                ("Pixel 1-2".into(), Attribute::Red, vec![4]),
                ("Pixel 2-1".into(), Attribute::Red, vec![3]),
                ("Pixel 2-2".into(), Attribute::Red, vec![5]),
                ("Top".into(), Attribute::Intensity, vec![1]),
            ]
        );
    }

    /// Returns each parameter's attribute and explicit footprint slots, element by element.
    fn slot_layout(fixture: &Fixture) -> Vec<(String, Attribute, Vec<u16>)> {
        fixture
            .elements
            .iter()
            .flat_map(|element| {
                element.parameters.iter().map(|parameter| {
                    let DmxSlots::Explicit { offsets, .. } = &parameter.dmx_slots else {
                        panic!("OFL parameters should have explicit slots");
                    };
                    (
                        element.label.clone(),
                        parameter.attribute.clone(),
                        offsets.clone(),
                    )
                })
            })
            .collect()
    }

    /// Verifies fine aliases widen their coarse channel and, like `null` slots, keep
    /// every later channel on the address the fixture uses.
    #[test]
    fn fine_aliases_and_null_slots_keep_channel_addresses() {
        use open_fixture_library::OflFixture;

        let fixture_json = r#"{
            "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
            "name": "Test Mover",
            "categories": ["Moving Head"],
            "meta": { "authors": ["Test"], "createDate": "2024-01-01", "lastModifyDate": "2024-01-01" },
            "availableChannels": {
                "Pan": {
                    "fineChannelAliases": ["Pan fine"],
                    "capabilities": [{ "type": "Pan", "dmxRange": [0, 255] }]
                },
                "Tilt": {
                    "fineChannelAliases": ["Tilt fine"],
                    "capabilities": [{ "type": "Tilt", "dmxRange": [0, 255] }]
                },
                "Dimmer": {
                    "capabilities": [{ "type": "Intensity", "dmxRange": [0, 255] }]
                },
                "Red": {
                    "capabilities": [{ "type": "ColorIntensity", "color": "Red", "dmxRange": [0, 255] }]
                }
            },
            "modes": [
                { "name": "16-bit", "channels": ["Pan", "Pan fine", "Tilt", "Tilt fine", "Dimmer", null, "Red"] },
                { "name": "8-bit", "channels": ["Pan", "Tilt", "Dimmer"] }
            ]
        }"#;
        let ofl = OflFixture::from_json(fixture_json).expect("fixture JSON should parse");

        let (fixture, _) = convert_ofl_to_fixture(&ofl, "16-bit", 1).expect("16-bit mode");
        let main = "Main".to_string();
        assert_eq!(
            slot_layout(&fixture),
            vec![
                (main.clone(), Attribute::Pan, vec![1, 2]),
                (main.clone(), Attribute::Tilt, vec![3, 4]),
                (main.clone(), Attribute::Intensity, vec![5]),
                (main.clone(), Attribute::Red, vec![7]),
            ]
        );
        let pan = &fixture.elements[0].parameters[0];
        assert_eq!(pan.resolution, DmxValueResolution::Fine);
        assert_eq!(pan.max, 65_535.0);

        let (fixture, _) = convert_ofl_to_fixture(&ofl, "8-bit", 1).expect("8-bit mode");
        let pan = &fixture.elements[0].parameters[0];
        assert_eq!(pan.resolution, DmxValueResolution::Coarse);
        assert_eq!(
            slot_layout(&fixture),
            vec![
                (main.clone(), Attribute::Pan, vec![1]),
                (main.clone(), Attribute::Tilt, vec![2]),
                (main, Attribute::Intensity, vec![3]),
            ]
        );
    }

    /// Verifies matrix pixels take their channel order from the mode, not from the
    /// template map, and that a master channel listed last stays on the last address.
    #[test]
    fn matrix_channels_follow_mode_order() {
        use open_fixture_library::OflFixture;

        let fixture_json = r#"{
            "$schema": "https://raw.githubusercontent.com/OpenLightingProject/open-fixture-library/master/schemas/fixture.json",
            "name": "Test Bar",
            "categories": ["Pixel Bar"],
            "meta": { "authors": ["Test"], "createDate": "2024-01-01", "lastModifyDate": "2024-01-01" },
            "matrix": { "pixelKeys": [[["1", "2"]]] },
            "templateChannels": {
                "Red $pixelKey": { "capabilities": [{ "type": "ColorIntensity", "color": "Red", "dmxRange": [0, 255] }] },
                "Green $pixelKey": { "capabilities": [{ "type": "ColorIntensity", "color": "Green", "dmxRange": [0, 255] }] },
                "Blue $pixelKey": {
                    "fineChannelAliases": ["Blue $pixelKey fine"],
                    "capabilities": [{ "type": "ColorIntensity", "color": "Blue", "dmxRange": [0, 255] }]
                }
            },
            "availableChannels": {
                "Dimmer": { "capabilities": [{ "type": "Intensity", "dmxRange": [0, 255] }] }
            },
            "modes": [{
                "name": "8-channel",
                "channels": ["Blue 1", "Blue 1 fine", "Red 1", "Green 1", "Blue 2", "Red 2", "Green 2", "Dimmer"]
            }]
        }"#;
        // HashMap iteration order varies between maps, so parse and convert repeatedly.
        for _ in 0..8 {
            let ofl = OflFixture::from_json(fixture_json).expect("fixture JSON should parse");
            let (fixture, _) = convert_ofl_to_fixture(&ofl, "8-channel", 1).expect("matrix mode");
            let (master, pixel_1, pixel_2) = (
                "Master".to_string(),
                "Pixel 1".to_string(),
                "Pixel 2".to_string(),
            );
            assert_eq!(
                slot_layout(&fixture),
                vec![
                    (master, Attribute::Intensity, vec![8]),
                    (pixel_1.clone(), Attribute::Blue, vec![1, 2]),
                    (pixel_1.clone(), Attribute::Red, vec![3]),
                    (pixel_1, Attribute::Green, vec![4]),
                    (pixel_2.clone(), Attribute::Blue, vec![5]),
                    (pixel_2.clone(), Attribute::Red, vec![6]),
                    (pixel_2, Attribute::Green, vec![7]),
                ]
            );
        }
    }
}
