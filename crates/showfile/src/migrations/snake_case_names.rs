// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Schema 37 → 38: every name Nightfall gives a showfile field is snake_case.
//!
//! Schema 37 mixed both styles: `color_paths` sat next to `sceneObjects`. This step renames
//! the camelCase ones. It visits only the objects listed in [`RENAMED_OBJECTS`], whose keys are
//! all field names, because keys elsewhere can be data that must survive as it is: variable
//! names, attribute names, 3D model names, and the panel layouts Dockview wrote in its own
//! format.

use serde_json::Value;

/// Paths of the objects that held camelCase field names, with `*` for every array element.
///
/// Parents come before their children, so each path names its parents in snake_case.
const RENAMED_OBJECTS: &[&[&str]] = &[
    &[],
    &["metadata"],
    &["settings"],
    &["settings", "panel_layouts", "layouts", "*"],
    &["faders", "*"],
    &["tempo"],
    &["groups", "*", "rig_source"],
    &["scene_objects", "*"],
    &["scene_objects", "*", "rig_source"],
    &["scene_objects", "*", "properties", "data"],
    &["fixtures", "types", "*", "physical"],
    &["fixtures", "patch", "*", "rig_source"],
    &["fixture_geometries", "*", "geometry"],
    &["fixture_geometries", "*", "geometry", "nodes", "*"],
    &["fixture_geometries", "*", "geometry", "nodes", "*", "model"],
    &["fixture_geometries", "*", "geometry", "nodes", "*", "beam"],
    &[
        "fixture_geometries",
        "*",
        "geometry",
        "nodes",
        "*",
        "beam",
        "physical",
    ],
];

/// Paths of the strings that held a camelCase choice, such as `stageElement`.
const RENAMED_VALUES: &[&[&str]] = &[
    &["scene_objects", "*", "object_type"],
    &[
        "fixture_geometries",
        "*",
        "geometry",
        "nodes",
        "*",
        "geometry_type",
    ],
];

/// Renames every camelCase field and choice of a schema 37 showfile to snake_case.
///
/// Names that are snake_case already stay as they are, so a showfile that earlier steps
/// partly wrote with current types converts too.
pub(super) fn migrate_v37_to_v38(showfile: &mut Value) {
    for path in RENAMED_OBJECTS {
        visit(showfile, path, &mut |object| {
            rename_keys(object, to_snake_case)
        });
    }
    for path in RENAMED_VALUES {
        visit(showfile, path, &mut |value| {
            if let Value::String(name) = value {
                *name = to_snake_case(name);
            }
        });
    }
}

/// Renames the camelCase fields of one whole saved fixture, the shape schemas before 35 used,
/// so an earlier step can read it as the current fixture type.
pub(super) fn rename_fixture_fields(fixture: &mut Value) {
    for field in ["physical", "rig_source"] {
        visit(fixture, &[field], &mut |object| {
            rename_keys(object, to_snake_case)
        });
    }
}

/// Gives the top-level collections and the metadata of a current showfile their camelCase names
/// back, so tests can build input for older migration steps from current types.
#[cfg(test)]
pub(super) fn restore_legacy_names(showfile: &mut Value) {
    const SNAKE_CASE_COLLECTIONS: [&str; 2] = ["color_paths", "color_path_defaults"];
    visit(showfile, &["metadata"], &mut |object| {
        rename_keys(object, to_camel_case)
    });
    rename_keys(showfile, |key| {
        if SNAKE_CASE_COLLECTIONS.contains(&key) {
            key.to_string()
        } else {
            to_camel_case(key)
        }
    });
}

/// Calls `edit` on every value that `path` leads to from `value`; a missing step visits nothing.
fn visit(value: &mut Value, path: &[&str], edit: &mut dyn FnMut(&mut Value)) {
    match path {
        [] => edit(value),
        ["*", rest @ ..] => {
            for item in value.as_array_mut().into_iter().flatten() {
                visit(item, rest, edit);
            }
        }
        [key, rest @ ..] => {
            if let Some(child) = value.get_mut(key) {
                visit(child, rest, edit);
            }
        }
    }
}

/// Renames every key of `value` with `rename`, leaving anything but an object unchanged.
fn rename_keys(value: &mut Value, rename: impl Fn(&str) -> String) {
    if let Value::Object(object) = value {
        *object = std::mem::take(object)
            .into_iter()
            .map(|(key, value)| (rename(&key), value))
            .collect();
    }
}

/// Converts a camelCase name to snake_case; a snake_case name is returned unchanged.
fn to_snake_case(name: &str) -> String {
    let mut converted = String::with_capacity(name.len() + 4);
    for character in name.chars() {
        if character.is_ascii_uppercase() {
            converted.push('_');
        }
        converted.push(character.to_ascii_lowercase());
    }
    converted
}

/// Converts a snake_case name to camelCase.
#[cfg(test)]
fn to_camel_case(name: &str) -> String {
    let mut words = name.split('_');
    let mut converted = words.next().unwrap_or_default().to_string();
    for word in words {
        let (first, rest) = word.split_at(1);
        converted.push_str(&first.to_ascii_uppercase());
        converted.push_str(rest);
    }
    converted
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Field names and choices become snake_case at every depth, and keep their values.
    #[test]
    fn camel_case_fields_are_renamed() {
        let physical = json!({ "beamAngle": 10.0, "fieldAngle": 12.0, "beamType": "spot" });
        let mut showfile = json!({
            "metadata": { "nightfallVersion": "0.1.0", "showfileVersion": 37, "lastSavedUnixSec": 5 },
            "faders": [{ "assignment": { "Clip": 3 }, "buttonMode": "Flash" }],
            "tempo": { "bpm": 98.0, "beatsPerBar": 3, "launchQuantize": "Bar" },
            "midiMappings": [],
            "stepFx": [],
            "fxModule": [],
            "groups": [{ "rig_source": { "fileName": "rig.mvr" } }],
            "sceneObjects": [{
                "objectType": "stageElement",
                "rigSource": { "fileName": "rig.mvr" },
                "properties": { "type": "StageElement", "data": { "modelPath": "riser.glb" } }
            }],
            "fixtures": {
                "types": [{ "physical": physical }],
                "patch": [{ "rig_source": { "fileName": "rig.mvr" } }]
            },
            "fixtureGeometries": [{ "geometry": {
                "gdtfRevision": "abc",
                "nodes": [{
                    "geometryType": "filterBeam",
                    "parentIndex": -1,
                    "model": { "primitiveType": "conventional1_1", "meshFile": "Body" },
                    "beam": { "throwRatio": 1.0, "physical": physical }
                }]
            } }]
        });

        migrate_v37_to_v38(&mut showfile);

        let physical = json!({ "beam_angle": 10.0, "field_angle": 12.0, "beam_type": "spot" });
        assert_eq!(
            showfile,
            json!({
                "metadata": { "nightfall_version": "0.1.0", "showfile_version": 37, "last_saved_unix_sec": 5 },
                "faders": [{ "assignment": { "Clip": 3 }, "button_mode": "Flash" }],
                "tempo": { "bpm": 98.0, "beats_per_bar": 3, "launch_quantize": "Bar" },
                "midi_mappings": [],
                "step_fx": [],
                "fx_module": [],
                "groups": [{ "rig_source": { "file_name": "rig.mvr" } }],
                "scene_objects": [{
                    "object_type": "stage_element",
                    "rig_source": { "file_name": "rig.mvr" },
                    "properties": { "type": "StageElement", "data": { "model_path": "riser.glb" } }
                }],
                "fixtures": {
                    "types": [{ "physical": physical }],
                    "patch": [{ "rig_source": { "file_name": "rig.mvr" } }]
                },
                "fixture_geometries": [{ "geometry": {
                    "gdtf_revision": "abc",
                    "nodes": [{
                        "geometry_type": "filter_beam",
                        "parent_index": -1,
                        "model": { "primitive_type": "conventional1_1", "mesh_file": "Body" },
                        "beam": { "throw_ratio": 1.0, "physical": physical }
                    }]
                } }]
            })
        );
        let renamed = showfile.clone();
        migrate_v37_to_v38(&mut showfile);
        assert_eq!(showfile, renamed, "snake_case names stay as they are");
    }

    /// Keys that hold data keep their case: variable names, attributes, 3D model names, and
    /// the layout and panel parameters Dockview wrote.
    #[test]
    fn data_keys_keep_their_case() {
        let layout = json!({ "activeGroup": "1", "panels": { "panel-ClipList": {} } });
        let panels = json!([{ "id": "a", "params": { "initialTimelineUid": "b" } }]);
        let mut showfile = json!({
            "variables": { "houseLevel": { "Float": 1.0 } },
            "blueprints": [{ "values": { "Red": 1.0 } }],
            "settings": { "panelLayouts": { "layouts": [
                { "createdAt": 1, "layout": layout, "panels": panels }
            ] } },
            "fixtureGeometries": [{ "geometry": {
                "meshResources": { "BaseYoke": { "format": "glb" } }
            } }]
        });

        migrate_v37_to_v38(&mut showfile);

        assert_eq!(
            showfile,
            json!({
                "variables": { "houseLevel": { "Float": 1.0 } },
                "blueprints": [{ "values": { "Red": 1.0 } }],
                "settings": { "panel_layouts": { "layouts": [
                    { "created_at": 1, "layout": layout, "panels": panels }
                ] } },
                "fixture_geometries": [{ "geometry": {
                    "mesh_resources": { "BaseYoke": { "format": "glb" } }
                } }]
            })
        );
    }
}
