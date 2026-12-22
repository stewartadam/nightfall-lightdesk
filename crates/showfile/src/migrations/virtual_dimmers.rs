// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Schema 29 → 30: `VirtualIntensity` parameters become virtual `Intensity` dimmers.
//!
//! Schema 29 stored virtual dimmers as a separate attribute that the console applied to every
//! color on its element. Schema 30 stores them as `Intensity` parameters with no DMX slot and a
//! `Multiply` relation from each color function on the element, as GDTF models them. Saved
//! fixtures are rewritten to that shape, keeping the full default and the dimming curve the old
//! attribute implied, and references to the old attribute elsewhere in the show name
//! `Intensity` instead.

use nightfall_dmx::DmxValueResolution;
use nightfall_dmx::prelude::Attribute;
use nightfall_fixtures::library::virtual_dimmer::{
    VIRTUAL_DIMMER_TARGETS, full_range_color_function, virtual_dimmer_function,
    virtual_dimmer_relation,
};
use serde_json::{Map, Value, json};

/// Name the old attribute serialized as, in attribute objects, map keys and command text.
const OLD_NAME: &str = "VirtualIntensity";

/// Name the old attribute's references take.
const NEW_NAME: &str = "Intensity";

/// Label of the custom attribute a virtual dimmer takes when its element already has a dimmer.
const COLOR_INTENSITY: &str = "Color Intensity";

/// Rewrites saved virtual dimmers and renames every reference to the old attribute.
///
/// A `VirtualIntensity` parameter without explicit DMX slots becomes a virtual `Intensity`
/// dimmer, starting and highlighting at full unless the show set otherwise, and dimming through
/// the built-in curve unless its functions already carry a DMX profile; each color on its
/// element gains a `Multiply` relation to it. One with explicit slots was a real channel that
/// an import misread, so it becomes a plain `Intensity` parameter on those slots. When the
/// element already has a dimmer, either kind takes a custom "Color Intensity" attribute instead,
/// so no element has two `Intensity` parameters.
///
/// Elsewhere, attribute values naming the old attribute name `Intensity`, map entries keyed by
/// it move to the `Intensity` key unless one exists already (the existing entry is kept and the
/// drop is logged), strings that are exactly the old name name `Intensity`, and command text
/// names `Intensity` wherever it named the old attribute as a word.
pub(super) fn migrate_v29_to_v30(showfile: &mut Value) -> Result<(), String> {
    match showfile.get_mut("fixtures") {
        None | Some(Value::Null) => {}
        Some(Value::Array(fixtures)) => {
            for fixture in fixtures {
                migrate_fixture(fixture)?;
            }
        }
        Some(_) => return Err("showfile fixtures must be an array".to_string()),
    }
    rename_references(showfile, false);
    Ok(())
}

/// Rewrites the virtual dimmers of one saved fixture and links them to their colors.
fn migrate_fixture(fixture: &mut Value) -> Result<(), String> {
    let Some(elements) = fixture.get_mut("elements") else {
        return Ok(());
    };
    let Some(elements) = elements.as_array_mut() else {
        return Err("showfile fixture elements must be an array".to_string());
    };
    for (index, element) in elements.iter_mut().enumerate() {
        let Some(parameters) = element.get_mut("parameters").and_then(Value::as_array_mut) else {
            continue;
        };
        let mut has_dimmer = parameters
            .iter()
            .any(|parameter| attribute_type(parameter) == Some(NEW_NAME));
        let mut master: Option<Attribute> = None;
        for parameter in parameters.iter_mut() {
            if attribute_type(parameter) != Some(OLD_NAME) {
                continue;
            }
            let attribute = if has_dimmer {
                tracing::warn!(
                    element = index + 1,
                    "showfile migration: a virtual dimmer shares its element with a dimmer and \
                     becomes \"{COLOR_INTENSITY}\""
                );
                Attribute::Custom {
                    label: COLOR_INTENSITY.to_string(),
                }
            } else {
                Attribute::Intensity
            };
            has_dimmer = true;
            if has_explicit_slots(parameter) {
                parameter["attribute"] = to_value(&attribute)?;
                continue;
            }
            convert_virtual_dimmer(parameter, &attribute)?;
            master.get_or_insert(attribute);
        }
        if let Some(master) = master {
            for parameter in parameters.iter_mut() {
                link_color(parameter, index as u32, &master)?;
            }
        }
    }
    Ok(())
}

/// Returns the `type` tag of a saved parameter's attribute.
fn attribute_type(parameter: &Value) -> Option<&str> {
    parameter.get("attribute")?.get("type")?.as_str()
}

/// Returns true when a saved parameter places its bytes on explicit footprint slots.
fn has_explicit_slots(parameter: &Value) -> bool {
    parameter
        .get("dmx_slots")
        .and_then(|slots| slots.get("type"))
        .and_then(Value::as_str)
        == Some("Explicit")
}

/// Returns the resolution a saved parameter records, defaulting like the parameter type does.
fn resolution(parameter: &Value) -> Result<DmxValueResolution, String> {
    match parameter.get("resolution") {
        None | Some(Value::Null) => Ok(DmxValueResolution::default()),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|error| format!("invalid parameter resolution: {error}")),
    }
}

/// Returns true when a saved function has a non-empty DMX profile.
fn has_profile(function: &Value) -> bool {
    function
        .get("profile")
        .and_then(Value::as_array)
        .is_some_and(|profile| !profile.is_empty())
}

/// Turns a saved `VirtualIntensity` parameter into a virtual dimmer named `attribute`.
///
/// Its functions are replaced by the built-in dimmer function unless one of them carries a
/// DMX profile, because the old attribute always dimmed through the built-in curve.
fn convert_virtual_dimmer(parameter: &mut Value, attribute: &Attribute) -> Result<(), String> {
    let dmx_max = resolution(parameter)?.dmx_max();
    let Some(object) = parameter.as_object_mut() else {
        return Err("showfile fixture parameter must be an object".to_string());
    };
    object.insert("attribute".to_string(), to_value(attribute)?);
    object.insert("dmx_slots".to_string(), json!({ "type": "Virtual" }));
    object.insert(
        "native_unit".to_string(),
        to_value(attribute.native_unit())?,
    );
    object.insert(
        "value_polarity".to_string(),
        to_value(attribute.value_polarity())?,
    );
    for key in ["default_dmx", "highlight_dmx"] {
        if object.get(key).is_none_or(Value::is_null) {
            object.insert(key.to_string(), Value::from(dmx_max));
        }
    }
    let keeps_functions = object
        .get("functions")
        .and_then(Value::as_array)
        .is_some_and(|functions| functions.iter().any(has_profile));
    if !keeps_functions {
        object.insert(
            "functions".to_string(),
            Value::Array(vec![to_value(virtual_dimmer_function(dmx_max))?]),
        );
    }
    Ok(())
}

/// Relates every function of a saved color parameter to the virtual dimmer `master` of
/// element `element`, first giving a function-less color one spanning its range.
fn link_color(parameter: &mut Value, element: u32, master: &Attribute) -> Result<(), String> {
    let Some(attribute) = parameter
        .get("attribute")
        .and_then(|attribute| serde_json::from_value::<Attribute>(attribute.clone()).ok())
    else {
        return Ok(());
    };
    if !VIRTUAL_DIMMER_TARGETS.contains(&attribute) {
        return Ok(());
    }
    let resolution = resolution(parameter)?;
    let mut relation = virtual_dimmer_relation(element);
    relation.master.attribute = master.clone();
    let relation = to_value(relation)?;
    let Some(object) = parameter.as_object_mut() else {
        return Err("showfile fixture parameter must be an object".to_string());
    };
    let functions = object
        .entry("functions")
        .or_insert_with(|| Value::Array(Vec::new()));
    let Some(functions) = functions.as_array_mut() else {
        return Err("showfile parameter functions must be an array".to_string());
    };
    if functions.is_empty() {
        functions.push(to_value(full_range_color_function(&attribute, resolution))?);
    }
    for function in functions {
        let Some(function) = function.as_object_mut() else {
            return Err("showfile parameter function must be an object".to_string());
        };
        let relations = function
            .entry("relations")
            .or_insert_with(|| Value::Array(Vec::new()));
        let Some(relations) = relations.as_array_mut() else {
            return Err("showfile function relations must be an array".to_string());
        };
        if !relations.contains(&relation) {
            relations.push(relation.clone());
        }
    }
    Ok(())
}

/// Serializes a value for the showfile, reporting failures as migration errors.
fn to_value(value: impl serde::Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| format!("failed to serialize: {error}"))
}

/// Renames every reference to the old attribute under `value` to `Intensity`.
///
/// Attribute objects change their tag and map entries keyed by the old name move to the new
/// key unless it is taken. A string that is exactly the old name, in any letter case, becomes
/// `Intensity`, so route parameters and attribute lists keep resolving. Inside command text
/// (`in_command`, set under `command` and `commands` keys) the old name is also replaced where
/// it stands as a word. Labels, notes and paths that merely contain the name are left alone.
fn rename_references(value: &mut Value, in_command: bool) {
    match value {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some(OLD_NAME) {
                map.insert("type".to_string(), Value::from(NEW_NAME));
            }
            rename_key(map);
            for (key, child) in map.iter_mut() {
                rename_references(child, key == "command" || key == "commands");
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| rename_references(item, in_command)),
        Value::String(text) => {
            if text.eq_ignore_ascii_case(OLD_NAME) {
                *text = NEW_NAME.to_string();
            } else if in_command && let Some(renamed) = rename_in_command(text) {
                *text = renamed;
            }
        }
        _ => {}
    }
}

/// Moves a map entry keyed by the old attribute name to the `Intensity` key. When that key
/// already has an entry, the existing one is kept and the dropped entry is logged.
fn rename_key(map: &mut Map<String, Value>) {
    let Some(entry) = map.remove(OLD_NAME) else {
        return;
    };
    if map.contains_key(NEW_NAME) {
        tracing::warn!(
            dropped = %entry,
            "showfile migration: kept the Intensity entry over a VirtualIntensity entry in the \
             same map"
        );
    } else {
        map.insert(NEW_NAME.to_string(), entry);
    }
}

/// Returns command `text` with every whole-word occurrence of the old attribute name, in any
/// letter case, replaced by `Intensity`, or `None` when it has none.
fn rename_in_command(text: &str) -> Option<String> {
    let mut changed = false;
    let renamed = text
        .split(' ')
        .map(|word| {
            if word.eq_ignore_ascii_case(OLD_NAME) {
                changed = true;
                NEW_NAME
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    changed.then_some(renamed)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Returns a saved built-in pixel with a virtual dimmer and red and blue colors.
    fn saved_pixel() -> Value {
        json!({
            "label": "Pixel 1",
            "parameters": [
                {
                    "dmx_slots": { "type": "Sequential" },
                    "resolution": "Coarse",
                    "attribute": { "type": "VirtualIntensity" },
                    "native_unit": "Percent",
                    "max": 255.0,
                    "merge_type": "HTP",
                    "scaled_by_intensity_masters": true
                },
                {
                    "dmx_slots": { "type": "Sequential" },
                    "resolution": "Coarse",
                    "attribute": { "type": "Red" }
                },
                {
                    "dmx_slots": { "type": "Sequential" },
                    "resolution": "Coarse",
                    "attribute": { "type": "Pan" }
                }
            ]
        })
    }

    /// Verifies a slotless virtual dimmer becomes a full-default virtual Intensity dimmer with
    /// the built-in curve, and that colors on its element gain a relation to their own element.
    #[test]
    fn virtual_dimmers_become_linked_virtual_intensity() {
        let mut showfile = json!({ "fixtures": [{ "elements": [saved_pixel(), saved_pixel()] }] });
        migrate_v29_to_v30(&mut showfile).unwrap();

        for (index, element) in showfile["fixtures"][0]["elements"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let dimmer = &element["parameters"][0];
            assert_eq!(dimmer["attribute"], json!({ "type": "Intensity" }));
            assert_eq!(dimmer["dmx_slots"], json!({ "type": "Virtual" }));
            assert_eq!(dimmer["default_dmx"], json!(255));
            assert_eq!(dimmer["highlight_dmx"], json!(255));
            assert_eq!(
                dimmer["functions"],
                json!([to_value(virtual_dimmer_function(255)).unwrap()])
            );
            let red = &element["parameters"][1];
            assert_eq!(
                red["functions"][0]["relations"],
                json!([to_value(virtual_dimmer_relation(index as u32)).unwrap()])
            );
            assert!(element["parameters"][2].get("functions").is_none());
        }
    }

    /// Verifies a VirtualIntensity on explicit slots, a misread real channel, keeps its slots
    /// as Intensity, or becomes a custom attribute when its element already has a dimmer.
    #[test]
    fn explicit_slot_virtual_intensity_becomes_a_real_channel() {
        let explicit = || {
            json!({
                "dmx_slots": { "type": "Explicit", "data": { "dmx_break": 1, "offsets": [3] } },
                "attribute": { "type": "VirtualIntensity" }
            })
        };
        let dimmer = json!({ "attribute": { "type": "Intensity" } });
        let mut showfile = json!({ "fixtures": [{ "elements": [
            { "label": "A", "parameters": [explicit()] },
            { "label": "B", "parameters": [dimmer, explicit()] }
        ] }] });
        migrate_v29_to_v30(&mut showfile).unwrap();

        let elements = &showfile["fixtures"][0]["elements"];
        assert_eq!(
            elements[0]["parameters"][0]["attribute"],
            json!({ "type": "Intensity" })
        );
        assert_eq!(
            elements[0]["parameters"][0]["dmx_slots"]["type"],
            json!("Explicit")
        );
        assert_eq!(
            elements[1]["parameters"][1]["attribute"],
            json!({ "type": "Custom", "data": { "label": "Color Intensity" } })
        );
    }

    /// Verifies references outside fixtures are renamed: attribute objects, map keys (keeping
    /// an existing Intensity entry), exact attribute names, and command words in any letter case,
    /// while labels and paths that merely contain the name are kept.
    #[test]
    fn references_name_intensity() {
        let mut showfile = json!({
            "fx": [{ "attributes": { "VirtualIntensity": { "width": 1.0 } } }],
            "cues": [{ "transitions_by_attribute": {
                "Intensity": { "fade": 1 },
                "VirtualIntensity": { "fade": 2 }
            } }],
            "stepFx": [{ "lanes": [{ "attribute": { "type": "VirtualIntensity" } }] }],
            "macros": [{ "command": "fixture 1 virtualintensity 50" }],
            "routes": [{ "param": "virtualIntensity" }],
            "cuesLabels": [{ "label": "VirtualIntensity check", "path": "/shows/VirtualIntensity-demo.wav" }]
        });
        migrate_v29_to_v30(&mut showfile).unwrap();

        assert_eq!(
            showfile["fx"][0]["attributes"],
            json!({ "Intensity": { "width": 1.0 } })
        );
        assert_eq!(
            showfile["cues"][0]["transitions_by_attribute"],
            json!({ "Intensity": { "fade": 1 } })
        );
        assert_eq!(
            showfile["stepFx"][0]["lanes"][0]["attribute"],
            json!({ "type": "Intensity" })
        );
        assert_eq!(
            showfile["macros"][0]["command"],
            json!("fixture 1 Intensity 50")
        );
        assert_eq!(showfile["routes"][0]["param"], json!("Intensity"));
        assert_eq!(
            showfile["cuesLabels"][0],
            json!({ "label": "VirtualIntensity check", "path": "/shows/VirtualIntensity-demo.wav" })
        );
    }

    /// Verifies a slotless virtual dimmer next to a dimmer becomes a virtual "Color Intensity"
    /// that its element's colors follow, so the element keeps one `Intensity` parameter.
    #[test]
    fn virtual_dimmer_next_to_a_dimmer_becomes_color_intensity() {
        let mut showfile = json!({ "fixtures": [{ "elements": [{ "parameters": [
            { "attribute": { "type": "Intensity" } },
            { "attribute": { "type": "VirtualIntensity" } },
            { "attribute": { "type": "Red" } }
        ] }] }] });
        migrate_v29_to_v30(&mut showfile).unwrap();

        let parameters = &showfile["fixtures"][0]["elements"][0]["parameters"];
        let color_intensity = json!({ "type": "Custom", "data": { "label": "Color Intensity" } });
        assert_eq!(parameters[1]["attribute"], color_intensity);
        assert_eq!(parameters[1]["dmx_slots"], json!({ "type": "Virtual" }));
        assert_eq!(
            parameters[2]["functions"][0]["relations"][0]["master"]["attribute"],
            color_intensity
        );
    }

    /// Verifies a second virtual dimmer on an element that gained a dimmer from an explicit-slot
    /// one becomes "Color Intensity", and that profile-less functions take the built-in curve.
    #[test]
    fn later_virtual_dimmers_and_linear_functions_are_normalized() {
        let mut showfile = json!({ "fixtures": [{ "elements": [{ "parameters": [
            {
                "dmx_slots": { "type": "Explicit", "data": { "dmx_break": 1, "offsets": [1] } },
                "attribute": { "type": "VirtualIntensity" }
            },
            {
                "attribute": { "type": "VirtualIntensity" },
                "functions": [{ "name": "Dimmer", "attribute": "Dimmer", "dmx_from": 0, "dmx_to": 255 }]
            }
        ] }] }] });
        migrate_v29_to_v30(&mut showfile).unwrap();

        let parameters = &showfile["fixtures"][0]["elements"][0]["parameters"];
        assert_eq!(parameters[0]["attribute"], json!({ "type": "Intensity" }));
        assert_eq!(
            parameters[1]["attribute"],
            json!({ "type": "Custom", "data": { "label": "Color Intensity" } })
        );
        assert_eq!(
            parameters[1]["functions"],
            json!([to_value(virtual_dimmer_function(255)).unwrap()])
        );
    }

    /// Returns every element of every fixture in a showfile, with its index in its fixture.
    fn elements(showfile: &Value) -> Vec<(u32, &Value)> {
        showfile["fixtures"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|fixture| {
                fixture["elements"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .zip(0u32..)
                    .map(|(element, index)| (index, element))
            })
            .collect()
    }

    /// Returns the parameters of a saved element.
    fn parameters(element: &Value) -> impl Iterator<Item = &Value> {
        element["parameters"].as_array().into_iter().flatten()
    }

    /// Migrates the packaged demo show, saved by an older build with thousands of built-in
    /// virtual dimmers, through every schema step. Each old dimmer must become one slotless
    /// dimmer that every color on its element follows, no reference to the old attribute may
    /// survive anywhere in the show, and a save of the result must reload to the same show.
    #[test]
    fn demo_show_migrates_every_virtual_dimmer() {
        let original = crate::migrations::demo_showfile();
        let old_dimmers = elements(&original)
            .into_iter()
            .filter(|(_, element)| {
                parameters(element)
                    .any(|parameter| parameter["attribute"]["type"] == json!(OLD_NAME))
            })
            .count();
        assert!(old_dimmers > 0, "the demo show has no virtual dimmers");

        let migrated = crate::parse_showfile_snapshot_json(&original.to_string(), "demo").unwrap();
        let saved = crate::serialize_showfile_snapshot_json(&migrated).unwrap();
        assert!(
            !saved.contains(OLD_NAME),
            "the migrated show still names {OLD_NAME}"
        );

        let saved: Value = serde_json::from_str(&saved).unwrap();
        let mut whole = saved.clone();
        whole["fixtures"] = crate::migrations::whole_fixtures(&saved);
        let color_types: Vec<Value> = VIRTUAL_DIMMER_TARGETS
            .iter()
            .map(|attribute| to_value(attribute).unwrap())
            .collect();
        let mut new_dimmers = 0;
        let mut linked_colors = 0;
        for (index, element) in elements(&whole) {
            let virtual_dimmers: Vec<&Value> = parameters(element)
                .filter(|parameter| parameter["dmx_slots"]["type"] == json!("Virtual"))
                .collect();
            let [dimmer] = virtual_dimmers[..] else {
                assert!(
                    virtual_dimmers.is_empty(),
                    "an element has {} virtual dimmers",
                    virtual_dimmers.len()
                );
                continue;
            };
            new_dimmers += 1;
            assert_eq!(dimmer["default_dmx"], json!(255));
            let master = json!({ "element": index, "attribute": dimmer["attribute"] });
            for color in parameters(element)
                .filter(|parameter| color_types.contains(&parameter["attribute"]))
            {
                linked_colors += 1;
                for function in color["functions"].as_array().unwrap() {
                    assert!(
                        function["relations"]
                            .as_array()
                            .is_some_and(|relations| relations
                                .iter()
                                .any(|relation| relation["master"] == master)),
                        "a color does not follow its element's virtual dimmer: {color}"
                    );
                }
            }
        }
        assert_eq!(new_dimmers, old_dimmers);
        assert!(
            linked_colors >= new_dimmers,
            "the demo dimmers have no colors to follow them"
        );

        let reloaded = crate::parse_showfile_snapshot_json(&saved.to_string(), "saved").unwrap();
        let resaved: Value =
            serde_json::from_str(&crate::serialize_showfile_snapshot_json(&reloaded).unwrap())
                .unwrap();
        assert_eq!(resaved, saved);
    }
}
