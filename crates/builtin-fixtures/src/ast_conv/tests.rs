// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Tests of converting typed `store fix` commands into built-in fixtures.

use nightfall_cmd_parse::generate_ast;
use nightfall_engine::prelude::*;
use nightfall_fixtures::FixtureCommand;

use super::BuiltinFixtureAstConverter;

/// Verifies a typed store command creates the 12-segment RGBW bar with its make, model and twelve pixels.
#[test]
fn test_store_fixture_rgbw_bar_conversion() {
    let ast = generate_ast("store fix 1 \"Generic\" \"12-segment RGBW Bar\" Segments")
        .expect("Failed to parse 'store fix 1 \"Generic\" \"12-segment RGBW Bar\" Segments'");
    let commands = BuiltinFixtureAstConverter::convert(&ast).expect("Failed to convert AST");

    assert_eq!(commands.len(), 1);
    let cmd = commands[0].as_any().downcast_ref::<FixtureCommand>();
    assert!(cmd.is_some(), "Command is not a FixtureCommand");

    match cmd.unwrap() {
        FixtureCommand::StoreFixture(fixture) => {
            assert_eq!(
                fixture.identifiers.id, 1,
                "Expected fixture ID 1, got {}",
                fixture.identifiers.id
            );
            assert_eq!(
                fixture.make, "Generic",
                "Expected make 'Generic', got {}",
                fixture.make
            );
            assert_eq!(
                fixture.model, "12-segment RGBW Bar",
                "Expected model '12-segment RGBW Bar', got {}",
                fixture.model
            );
            assert_eq!(
                fixture.elements.len(),
                12,
                "Expected 12 elements for RGBW bar, got {}",
                fixture.elements.len()
            );
        }
        other => panic!("Expected StoreFixture command, got {:?}", other),
    }
}

/// Verifies fixture store ranges instantiate the requested fixture for each ID.
#[test]
fn test_store_fixture_range_conversion() {
    let ast = generate_ast("store fix 1>3 \"Generic\" \"12-segment RGBW Bar\" Segments")
        .expect("Failed to parse fixture store range");
    let commands = BuiltinFixtureAstConverter::convert(&ast).expect("Failed to convert AST");

    let ids = commands
        .iter()
        .map(|command| {
            let command = command
                .as_any()
                .downcast_ref::<FixtureCommand>()
                .expect("Command is not a FixtureCommand");
            let FixtureCommand::StoreFixture(fixture) = command else {
                panic!("Expected StoreFixture command, got {command:?}");
            };
            fixture.identifiers.id
        })
        .collect::<Vec<_>>();

    assert_eq!(ids, vec![1, 2, 3]);
}

/// Verifies the 180-channel pixel tape is created with one element per RGB pixel.
#[test]
fn test_store_fixture_rgb_bar_conversion() {
    let ast = generate_ast("store fix 2 \"Generic\" \"RGBPixelTape 180ch\" RGB")
        .expect("Failed to parse 'store fix 2 \"Generic\" \"RGBPixelTape 180ch\" RGB'");
    let commands = BuiltinFixtureAstConverter::convert(&ast).expect("Failed to convert AST");

    assert_eq!(commands.len(), 1);
    let cmd = commands[0].as_any().downcast_ref::<FixtureCommand>();
    assert!(cmd.is_some(), "Command is not a FixtureCommand");

    match cmd.unwrap() {
        FixtureCommand::StoreFixture(fixture) => {
            assert_eq!(
                fixture.identifiers.id, 2,
                "Expected fixture ID 2, got {}",
                fixture.identifiers.id
            );
            assert_eq!(
                fixture.elements.len(),
                60,
                "Expected 60 elements for RGB bar, got {}",
                fixture.elements.len()
            );
        }
        other => panic!("Expected StoreFixture command, got {:?}", other),
    }
}

/// Verifies the 308ch strobe matrix mode is created with its pixels, strobe dimmers and control elements.
#[test]
fn test_store_fixture_strobe_conversion() {
    let ast = generate_ast("store fix 3 \"Generic\" \"Strobe Matrix\" 308ch")
        .expect("Failed to parse 'store fix 3 \"Generic\" \"Strobe Matrix\" 308ch'");
    let commands = BuiltinFixtureAstConverter::convert(&ast).expect("Failed to convert AST");

    assert_eq!(commands.len(), 1);
    let cmd = commands[0].as_any().downcast_ref::<FixtureCommand>();
    assert!(cmd.is_some(), "Command is not a FixtureCommand");

    match cmd.unwrap() {
        FixtureCommand::StoreFixture(fixture) => {
            assert_eq!(
                fixture.identifiers.id, 3,
                "Expected fixture ID 3, got {}",
                fixture.identifiers.id
            );
            assert_eq!(
                fixture.elements.len(),
                115,
                "Expected 115 elements for strobe (96 RGB + 16 white + 3 control), got {}",
                fixture.elements.len()
            );
        }
        other => panic!("Expected StoreFixture command, got {:?}", other),
    }
}

/// Verifies the 316-channel strobe profile is available through fixture commands.
#[test]
fn test_store_fixture_strobe_316ch_conversion() {
    let ast = generate_ast("store fix 4 \"Generic\" \"Strobe Matrix\" 316ch")
        .expect("Failed to parse the 316-channel strobe store command");
    let commands = BuiltinFixtureAstConverter::convert(&ast).expect("Failed to convert AST");

    assert_eq!(commands.len(), 1);
    let cmd = commands[0].as_any().downcast_ref::<FixtureCommand>();
    assert!(cmd.is_some(), "Command is not a FixtureCommand");

    match cmd.unwrap() {
        FixtureCommand::StoreFixture(fixture) => {
            assert_eq!(fixture.identifiers.id, 4);
            assert_eq!(fixture.elements.len(), 123);
            assert_eq!(fixture.elements[22].label, "Strobe Dimmer 20");
            assert_eq!(fixture.elements[23].label, "RGB Pixel 1");
            assert_eq!(fixture.elements[119].label, "White Strobe");
            assert_eq!(fixture.elements[122].label, "RGB Strobe Duration");
        }
        other => panic!("Expected StoreFixture command, got {:?}", other),
    }
}

/// Verifies store-fixture commands written for the retired 312ch strobe model create the
/// Strobe Matrix in its 312ch mode, so saved macros and typed commands keep working.
#[test]
fn test_store_fixture_retired_strobe_model_conversion() {
    let ast = generate_ast("store fix 6 \"Generic\" \"Strobe Matrix 312ch\" Strobe")
        .expect("Failed to parse the retired 312-channel strobe store command");
    let commands = BuiltinFixtureAstConverter::convert(&ast).expect("Failed to convert AST");

    assert_eq!(commands.len(), 1);
    match commands[0].as_any().downcast_ref::<FixtureCommand>() {
        Some(FixtureCommand::StoreFixture(fixture)) => {
            assert_eq!(fixture.identifiers.id, 6);
            assert_eq!(fixture.model, "Strobe Matrix");
            assert_eq!(fixture.mode, "312ch");
            assert_eq!(fixture.elements.len(), 119);
        }
        other => panic!("Expected StoreFixture command, got {:?}", other),
    }
}

/// Verifies the RGB strobe bar is created with its white, top RGB and bottom RGB segments in label order.
#[test]
fn test_store_fixture_rgb_strobe_bar_conversion() {
    let ast = generate_ast("store fix 5 \"Generic\" \"RGB Strobe Bar 168ch\" Strobe")
        .expect("Failed to parse 'store fix 5 \"Generic\" \"RGB Strobe Bar 168ch\" Strobe'");
    let commands = BuiltinFixtureAstConverter::convert(&ast).expect("Failed to convert AST");

    assert_eq!(commands.len(), 1);
    let cmd = commands[0].as_any().downcast_ref::<FixtureCommand>();
    assert!(cmd.is_some(), "Command is not a FixtureCommand");

    match cmd.unwrap() {
        FixtureCommand::StoreFixture(fixture) => {
            assert_eq!(
                fixture.identifiers.id, 5,
                "Expected fixture ID 5, got {}",
                fixture.identifiers.id
            );
            assert_eq!(
                fixture.elements.len(),
                72,
                "Expected 72 elements for RGB strobe bar, got {}",
                fixture.elements.len()
            );
            assert_eq!(fixture.elements[0].label, "White Segment 1");
            assert_eq!(fixture.elements[24].label, "Top RGB Segment 1");
            assert_eq!(fixture.elements[48].label, "Bottom RGB Segment 1");
        }
        other => panic!("Expected StoreFixture command, got {:?}", other),
    }
}

#[test]
/// Verifies store fixture conversion can create the Generic wash beam profile.
fn test_store_fixture_rotating_wash_beam_conversion() {
    let ast = generate_ast("store fix 6 \"Generic\" \"12-segment Rotating Wash Beam\" Beam")
        .expect("Failed to parse 'store fix 6 \"Generic\" \"12-segment Rotating Wash Beam\" Beam'");
    let commands = BuiltinFixtureAstConverter::convert(&ast).expect("Failed to convert AST");

    assert_eq!(commands.len(), 1);
    let cmd = commands[0].as_any().downcast_ref::<FixtureCommand>();
    assert!(cmd.is_some(), "Command is not a FixtureCommand");

    match cmd.unwrap() {
        FixtureCommand::StoreFixture(fixture) => {
            assert_eq!(
                fixture.identifiers.id, 6,
                "Expected fixture ID 6, got {}",
                fixture.identifiers.id
            );
            assert_eq!(
                fixture.elements.len(),
                38,
                "Expected 38 elements for Generic wash beam, got {}",
                fixture.elements.len()
            );
            assert_eq!(fixture.elements[0].label, "Control");
            assert_eq!(fixture.elements[1].label, "Head");
            assert_eq!(fixture.elements[2].label, "Beam 1");
            assert_eq!(fixture.elements[13].label, "Beam 12");
            assert_eq!(fixture.elements[14].label, "Top Strip Pixel 1");
            assert_eq!(fixture.elements[26].label, "Bottom Strip Pixel 1");
        }
        other => panic!("Expected StoreFixture command, got {:?}", other),
    }
}

/// Verifies the RGBW moving head is created in its Spot mode with a head and a yoke element.
#[test]
fn test_store_fixture_moving_spot_conversion() {
    let ast = generate_ast("store fix 4 \"Generic\" \"Moving Head RGBW\" Spot")
        .expect("Failed to parse 'store fix 4 \"Generic\" \"Moving Head RGBW\" Spot'");
    let commands = BuiltinFixtureAstConverter::convert(&ast).expect("Failed to convert AST");

    assert_eq!(commands.len(), 1);
    let cmd = commands[0].as_any().downcast_ref::<FixtureCommand>();
    assert!(cmd.is_some(), "Command is not a FixtureCommand");

    match cmd.unwrap() {
        FixtureCommand::StoreFixture(fixture) => {
            assert_eq!(
                fixture.identifiers.id, 4,
                "Expected fixture ID 4, got {}",
                fixture.identifiers.id
            );
            assert_eq!(
                fixture.elements.len(),
                2,
                "Expected head and yoke elements for moving spot, got {}",
                fixture.elements.len()
            );
            assert!(
                fixture.physical.is_some(),
                "Moving spot should have physical data"
            );
        }
        other => panic!("Expected StoreFixture command, got {:?}", other),
    }
}

/// Verifies a make and model no built-in type has fails with an error naming the unknown fixture.
#[test]
fn test_store_fixture_unknown_model_error() {
    let ast = generate_ast("store fix 1 \"Unknown\" \"Unknown Model\" UnknownMode")
        .expect("Failed to parse 'store fix 1 \"Unknown\" \"Unknown Model\" UnknownMode'");
    let result = BuiltinFixtureAstConverter::convert(&ast);

    assert!(
        result.is_err(),
        "Should fail to convert unknown fixture make/model"
    );
    match result {
        Err(nightfall_engine::prelude::DispatchError::ConversionFailed(msg)) => {
            assert!(
                msg.contains("unknown fixture"),
                "Error message should mention unknown fixture"
            );
        }
        other => panic!("Expected ConversionFailed error, got {:?}", other),
    }
}
