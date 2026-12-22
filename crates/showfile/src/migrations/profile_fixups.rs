// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Schema 32 → 33: patched fixtures get the profile fix-ups new patches receive.
//!
//! From schema 33 every fixture is fixed up when it is patched: functions state physical
//! values on one scale per attribute, ranges the profile left out hold the attribute's usual
//! range, color parameters have functions with GDTF attribute names, and additive colors
//! carry an emitter color. Fixtures saved before then are fixed up from the stored model. A
//! saved model no longer records which ranges its profile left out, so for these fixtures
//! only, a range within 0-1 is taken as left out, and they render as a fresh patch of the
//! same profile would.
//!
//! The fix-ups work on the current parameter model. An element whose stored parameters no
//! longer read as that model, as after a later schema change to it, is left as stored for
//! the later migrations, rather than failing the whole show.

use nightfall_fixture_model::prelude::*;
use serde_json::Value;

/// Runs the profile fix-ups on every element of every saved fixture.
pub(super) fn migrate_v32_to_v33(showfile: &mut Value) -> Result<(), String> {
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
            let mut parameters: Vec<ParameterMetadata> = match serde_json::from_value(
                stored.clone(),
            ) {
                Ok(parameters) => parameters,
                Err(error) => {
                    tracing::warn!(%error, "Leaving fixture element parameters without profile fix-ups");
                    continue;
                }
            };
            fix_up_saved_element(&mut parameters);
            *stored = serde_json::to_value(parameters).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use nightfall_dmx::prelude::Attribute;
    use nightfall_fixture_model::prelude::*;
    use serde_json::json;

    use super::migrate_v32_to_v33;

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
        migrate_v32_to_v33(&mut showfile).unwrap();
        let parameters = &showfile["fixtures"][0]["elements"][0]["parameters"];
        assert_eq!(parameters[0]["functions"][0]["attribute"], "ColorAdd_R");
        assert_eq!(parameters[0]["scaled_by_intensity_masters"], true);
        assert_eq!(parameters[1]["functions"][0]["physical_to"], 360.0);
        assert_eq!(showfile["fixtures"][0]["elements"][0]["label"], "Main");
    }

    /// Verifies an element whose parameters don't read as the current model is left as
    /// stored, while the other elements of the show are still fixed up.
    #[test]
    fn unreadable_elements_are_left_as_stored() {
        let unreadable = json!([{ "attribute": { "type": "Red" }, "min": "dark" }]);
        let mut showfile = json!({
            "fixtures": [{
                "elements": [
                    { "parameters": unreadable.clone() },
                    {
                        "parameters": [serde_json::to_value(ParameterMetadata {
                            attribute: Attribute::Red,
                            ..Default::default()
                        })
                        .unwrap()],
                    },
                ],
            }],
        });
        migrate_v32_to_v33(&mut showfile).unwrap();
        let elements = &showfile["fixtures"][0]["elements"];
        assert_eq!(elements[0]["parameters"], unreadable);
        assert_eq!(
            elements[1]["parameters"][0]["functions"][0]["attribute"],
            "ColorAdd_R"
        );
    }

    /// Verifies a show without fixtures migrates without change.
    #[test]
    fn shows_without_fixtures_are_unchanged() {
        let mut showfile = json!({ "metadata": {} });
        migrate_v32_to_v33(&mut showfile).unwrap();
        assert_eq!(showfile, json!({ "metadata": {} }));
    }

    /// Verifies the packaged demo show migrates to the current schema and its built-in LED
    /// colors end up with GDTF functions that carry emitter colors.
    #[test]
    fn demo_show_colors_get_emitter_colors() {
        let mut showfile = crate::migrations::demo_showfile();
        let version = showfile["metadata"]["showfileVersion"].as_u64().unwrap() as u32;
        crate::migrations::migrate_showfile_json(&mut showfile, version).unwrap();
        let fixtures = crate::migrations::whole_fixtures(&showfile);
        let reds: Vec<&serde_json::Value> = fixtures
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
