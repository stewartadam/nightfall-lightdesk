// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Schema 30 → 31: patched fixtures get the profile fix-ups new patches receive.
//!
//! From schema 31 every fixture is fixed up when it is patched: functions state physical
//! values on one scale per attribute, ranges GDTF left unauthored take the attribute's
//! default, color parameters have functions with GDTF attribute names, and additive colors
//! carry an emitter color. Fixtures saved before then are fixed up from the stored model, the
//! same way, so they render as a fresh patch of the same profile would.

use nightfall_fixture_model::prelude::*;
use serde_json::Value;

/// Runs the profile fix-ups on every element of every saved fixture.
pub(super) fn migrate_v30_to_v31(showfile: &mut Value) -> Result<(), String> {
    let fixtures = match showfile.get_mut("fixtures") {
        None | Some(Value::Null) => return Ok(()),
        Some(Value::Array(fixtures)) => fixtures,
        Some(_) => return Err("showfile fixtures must be an array".to_string()),
    };
    for fixture in fixtures {
        let Some(elements) = fixture.get_mut("elements").and_then(Value::as_array_mut) else {
            continue;
        };
        for element in elements {
            let Some(stored) = element.get_mut("parameters") else {
                continue;
            };
            let mut parameters: Vec<ParameterMetadata> = serde_json::from_value(stored.clone())
                .map_err(|error| format!("showfile fixture parameters are invalid: {error}"))?;
            fix_up_element(&mut parameters);
            *stored = serde_json::to_value(parameters).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use nightfall_fixture_model::prelude::*;
    use serde_json::json;

    use super::migrate_v30_to_v31;

    /// Verifies saved fixtures are fixed up: a bare color gains its GDTF function and a hue
    /// function authored as 0-1 moves to degrees, while other parameter fields are kept.
    #[test]
    fn saved_fixtures_are_fixed_up() {
        let parameter = |attribute: serde_json::Value, functions: serde_json::Value| {
            let mut parameter = serde_json::to_value(ParameterMetadata {
                scaled_by_intensity_masters: true,
                ..Default::default()
            })
            .unwrap();
            parameter["attribute"] = attribute;
            parameter["functions"] = functions;
            parameter
        };
        let mut showfile = json!({
            "fixtures": [{
                "elements": [{
                    "label": "Main",
                    "parameters": [
                        parameter(json!({ "type": "Red" }), json!([])),
                        parameter(
                            json!({ "type": "Custom", "data": { "label": "Hue" } }),
                            json!([{
                                "name": "Hue",
                                "attribute": "HSB_Hue",
                                "dmx_from": 0,
                                "dmx_to": 255,
                                "physical_from": 0.0,
                                "physical_to": 1.0,
                            }]),
                        ),
                    ],
                }],
            }],
        });
        migrate_v30_to_v31(&mut showfile).unwrap();
        let parameters = &showfile["fixtures"][0]["elements"][0]["parameters"];
        assert_eq!(parameters[0]["functions"][0]["attribute"], "ColorAdd_R");
        assert_eq!(parameters[0]["scaled_by_intensity_masters"], true);
        assert_eq!(parameters[1]["functions"][0]["physical_to"], 360.0);
        assert_eq!(showfile["fixtures"][0]["elements"][0]["label"], "Main");
    }

    /// Verifies a show without fixtures migrates without change.
    #[test]
    fn shows_without_fixtures_are_unchanged() {
        let mut showfile = json!({ "metadata": {} });
        migrate_v30_to_v31(&mut showfile).unwrap();
        assert_eq!(showfile, json!({ "metadata": {} }));
    }

    /// Verifies the packaged demo show migrates to the current schema and its built-in LED
    /// colors end up with GDTF functions that carry emitter colors.
    #[test]
    fn demo_show_colors_get_emitter_colors() {
        let mut showfile = crate::migrations::demo_showfile();
        let version = showfile["metadata"]["showfileVersion"].as_u64().unwrap() as u32;
        crate::migrations::migrate_showfile_json(&mut showfile, version).unwrap();
        let reds: Vec<&serde_json::Value> = showfile["fixtures"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|fixture| fixture["elements"].as_array().unwrap())
            .flat_map(|element| element["parameters"].as_array().unwrap())
            .filter(|parameter| parameter["attribute"]["type"] == "Red")
            .collect();
        assert!(!reds.is_empty());
        for red in reds {
            let function = &red["functions"][0];
            assert_eq!(function["attribute"], "ColorAdd_R");
            assert!(function["emitter_color"].is_object());
        }
    }
}
