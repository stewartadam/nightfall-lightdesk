// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Upgrades showfile JSON written by released builds to the current schema.
//!
//! Each step rewrites the raw JSON of one schema version into the next, so persisted
//! data that no longer has a runtime type can still be read and converted.

mod action_references;
mod assertion_sets;
mod builtin_rotations;
mod cue_tracking_modes;
mod fixture_types;
mod fx_waveform_fractions;
mod goto_cues;
mod intensity_master_flag;
mod legacy_layouts;
mod midi_devices;
mod part_lookahead;
mod profile_fixups;
mod retired_builtin_models;
mod saved_cues;
mod settings_sections;
mod snake_case_names;
mod speed_names;
mod virtual_dimmers;

use nightfall_fixtures::routes::{DmxRange, OutputSource};
use serde_json::Value;

use crate::CURRENT_SHOWFILE_VERSION;

/// Inflates a schema 19 copy of the browser demo show, stored gzip-compressed, into JSON.
///
/// The copy is a real show saved by an older build, frozen at schema 19 so migration tests check
/// every step against data a person made rather than hand-written fragments. The packaged demo
/// itself is re-saved as built-ins move to new revisions, so it no longer covers old schemas.
#[cfg(test)]
pub(crate) fn demo_showfile() -> Value {
    use std::io::Read;

    let mut json = String::new();
    flate2::read::GzDecoder::new(&include_bytes!("../tests/data/demo-show-v19.json.gz")[..])
        .read_to_string(&mut json)
        .expect("demo showfile should be valid gzip-compressed UTF-8");
    serde_json::from_str(&json).expect("demo showfile should be valid JSON")
}

/// Returns the fixtures of a current-schema showfile as whole fixture objects, the shape
/// schemas before 35 saved, so tests can inspect migrated profile data per fixture.
#[cfg(test)]
pub(crate) fn whole_fixtures(showfile: &Value) -> Value {
    let stored: nightfall_fixtures::prelude::FixturesByType =
        serde_json::from_value(showfile["fixtures"].clone())
            .expect("fixtures should be in the shared-type shape");
    serde_json::to_value(
        stored
            .into_fixtures()
            .expect("every fixture type should exist"),
    )
    .expect("fixtures should serialize")
}

/// Serializes `snapshot` as a showfile of an older schema `version`, with fixtures in the
/// whole-fixture shape schemas before 35 used and the camelCase names schemas before 38 used.
#[cfg(test)]
pub(crate) fn legacy_showfile_json(snapshot: &crate::ShowfileSnapshot, version: u32) -> Value {
    let mut showfile = serde_json::to_value(snapshot).expect("snapshot should serialize");
    showfile["fixtures"] =
        serde_json::to_value(&snapshot.fixtures).expect("fixtures should serialize");
    snake_case_names::restore_legacy_names(&mut showfile);
    showfile["metadata"]["showfileVersion"] = version.into();
    showfile
}

/// Oldest schema version that can still be upgraded to [`CURRENT_SHOWFILE_VERSION`].
pub(crate) const OLDEST_MIGRATABLE_SHOWFILE_VERSION: u32 = 17;

/// Upgrades showfile JSON from `version` to [`CURRENT_SHOWFILE_VERSION`] in place.
///
/// Applies every migration step after `version` in order and stamps the current schema
/// version into the metadata. Callers reject versions outside the migratable range first.
pub(crate) fn migrate_showfile_json(showfile: &mut Value, version: u32) -> Result<(), String> {
    let mut version = version;
    while version < CURRENT_SHOWFILE_VERSION {
        match version {
            17 => remove_output_disabled_bindings(showfile)?,
            18 => action_references::migrate_v18_to_v19(showfile)?,
            19 => control_assignments_to_slots(showfile)?,
            20 => bindings_to_routes(showfile)?,
            21 => speed_names::migrate_v21_to_v22(showfile)?,
            22 => control_slots_to_faders(showfile)?,
            23 => assertion_sets::migrate_v23_to_v24(showfile)?,
            24 => settings_sections::migrate_v24_to_v25(showfile)?,
            25 => retired_builtin_models::migrate_v25_to_v26(showfile)?,
            26 => fx_waveform_fractions::migrate_v26_to_v27(showfile)?,
            27 => midi_devices::migrate_v27_to_v28(showfile)?,
            28 => intensity_master_flag::migrate_v28_to_v29(showfile)?,
            29 => virtual_dimmers::migrate_v29_to_v30(showfile)?,
            30 => cue_tracking_modes::migrate_v30_to_v31(showfile)?,
            31 => part_lookahead::migrate_v31_to_v32(showfile)?,
            32 => profile_fixups::migrate_v32_to_v33(showfile)?,
            33 => goto_cues::migrate_v33_to_v34(showfile)?,
            34 => fixture_types::migrate_v34_to_v35(showfile)?,
            35 => legacy_layouts::migrate_v35_to_v36(showfile)?,
            36 => builtin_rotations::migrate_v36_to_v37(showfile)?,
            37 => snake_case_names::migrate_v37_to_v38(showfile),
            _ => return Err(format!("no migration from showfile version {version}")),
        }
        version += 1;
    }
    showfile["metadata"]["showfile_version"] = Value::from(CURRENT_SHOWFILE_VERSION);
    Ok(())
}

/// Schema 17 → 18: drops output disabled rules while keeping what they silenced unsent.
///
/// Schema 17 could disable outputs with `Output` entries in `bindings.disabled` and with
/// output bindings targeting `Disabled`. Both acted as filters that skipped every output
/// binding whose source they matched, regardless of priority. Outputs can no longer be
/// disabled, so the filters are removed together with the output bindings they matched.
fn remove_output_disabled_bindings(showfile: &mut Value) -> Result<(), String> {
    let Some(bindings) = showfile.get_mut("bindings") else {
        return Ok(());
    };

    let mut filters = Vec::new();
    if let Some(Value::Array(disabled)) = bindings.get_mut("disabled") {
        let mut retained = Vec::with_capacity(disabled.len());
        for rule in disabled.drain(..) {
            if rule["type"] == "Output" {
                filters.push(legacy_output_source(&rule["data"]["source"])?);
            } else {
                retained.push(rule);
            }
        }
        *disabled = retained;
    }

    let Some(Value::Array(outputs)) = bindings.get_mut("output") else {
        return Ok(());
    };
    let mut retained = Vec::with_capacity(outputs.len());
    let mut sources = Vec::with_capacity(outputs.len());
    for binding in outputs.drain(..) {
        let source = legacy_output_source(&binding["source"])?;
        if binding["target"]["type"] == "Disabled" {
            filters.push(source);
        } else {
            sources.push(source);
            retained.push(binding);
        }
    }

    let removed_rules = filters.len();
    let mut removed_routes = 0;
    *outputs = retained
        .into_iter()
        .zip(sources)
        .filter_map(|(binding, source)| {
            if filters
                .iter()
                .any(|filter| legacy_filter_matches(&source, filter))
            {
                removed_routes += 1;
                None
            } else {
                Some(binding)
            }
        })
        .collect();

    if removed_rules > 0 {
        tracing::info!(
            removed_rules,
            removed_routes,
            "Migrated output disabled rules out of showfile"
        );
    }
    Ok(())
}

/// Schema 19 → 20: control slots gain a button mode next to their assignment.
///
/// Each `controlAssignments` entry (an assignment or `null`) becomes a `controlSlots` entry
/// holding that assignment and the Go button every slot had before modes existed.
fn control_assignments_to_slots(showfile: &mut Value) -> Result<(), String> {
    let Some(object) = showfile.as_object_mut() else {
        return Err("showfile root is not an object".to_string());
    };
    let Some(assignments) = object.remove("controlAssignments") else {
        return Ok(());
    };
    let Value::Array(assignments) = assignments else {
        return Err(format!(
            "controlAssignments must be an array, found {assignments}"
        ));
    };
    let slots = assignments
        .into_iter()
        .map(|assignment| serde_json::json!({ "assignment": assignment, "buttonMode": "Go" }))
        .collect();
    object.insert("controlSlots".to_string(), Value::Array(slots));
    Ok(())
}

/// Schema 20 → 21: patch bindings are saved as DMX routes under `routes`.
///
/// The `bindings` object moves to `routes` unchanged; its input, output and disabled lists
/// already have the shape the current schema reads.
fn bindings_to_routes(showfile: &mut Value) -> Result<(), String> {
    let Some(object) = showfile.as_object_mut() else {
        return Err("showfile root is not an object".to_string());
    };
    if let Some(bindings) = object.remove("bindings") {
        object.insert("routes".to_string(), bindings);
    }
    Ok(())
}

/// Schema 22 → 23: control slots are saved as faders.
///
/// `controlSlots` moves to `faders` unchanged, and every persisted action reference to a
/// `control.level`, `control.go` or `control.button` action becomes the matching `fader.*`
/// action with its `control_index` argument renamed to `fader_index`. References are found
/// wherever they are stored (controller mappings, timelines, boards), so the whole document
/// is walked.
fn control_slots_to_faders(showfile: &mut Value) -> Result<(), String> {
    let Some(object) = showfile.as_object_mut() else {
        return Err("showfile root is not an object".to_string());
    };
    if let Some(slots) = object.remove("controlSlots") {
        object.insert("faders".to_string(), slots);
    }
    rename_control_action_references(showfile);
    Ok(())
}

/// Recursively rewrites schema 22 control action references to fader action references.
///
/// Only objects shaped like a control action reference, a control action ID next to an
/// `arguments` object holding `control_index`, are rewritten, so unrelated objects that
/// happen to use the same `id` string are left alone.
fn rename_control_action_references(value: &mut Value) {
    match value {
        Value::Object(object) => {
            let renamed = match object.get("id").and_then(Value::as_str) {
                Some("control.level") => Some("fader.level"),
                Some("control.go") => Some("fader.go"),
                Some("control.button") => Some("fader.button"),
                _ => None,
            };
            if let Some(renamed) = renamed
                && let Some(Value::Object(arguments)) = object.get_mut("arguments")
                && let Some(index) = arguments.remove("control_index")
            {
                arguments.insert("fader_index".to_string(), index);
                object.insert("id".to_string(), Value::from(renamed));
            }
            object
                .values_mut()
                .for_each(rename_control_action_references);
        }
        Value::Array(items) => items.iter_mut().for_each(rename_control_action_references),
        _ => {}
    }
}

/// Reads a persisted output binding source.
fn legacy_output_source(source: &Value) -> Result<OutputSource, String> {
    serde_json::from_value(source.clone())
        .map_err(|error| format!("invalid output binding source in showfile: {error}"))
}

/// Returns whether a schema 17 output disabled filter silenced output from `source`.
///
/// Fixture filters match sources sharing a fixture, narrowed by the filter's element and
/// parameter; a whole-fixture filter also silences that fixture's additional DMX breaks.
/// Console filters match overlapping universes and, when both set one, equal addresses.
fn legacy_filter_matches(source: &OutputSource, filter: &OutputSource) -> bool {
    match (source, filter) {
        (
            OutputSource::Fixture {
                uids,
                element,
                param,
            },
            OutputSource::Fixture {
                uids: filter_uids,
                element: filter_element,
                param: filter_param,
            },
        ) => {
            uids.iter().any(|uid| filter_uids.contains(uid))
                && filter_element.is_none_or(|index| *element == Some(index))
                && filter_param
                    .as_ref()
                    .is_none_or(|name| param.as_ref() == Some(name))
        }
        (
            OutputSource::FixtureBreak { uids, dmx_break },
            OutputSource::FixtureBreak {
                uids: filter_uids,
                dmx_break: filter_break,
            },
        ) => dmx_break == filter_break && uids.iter().any(|uid| filter_uids.contains(uid)),
        (
            OutputSource::FixtureBreak { uids, .. },
            OutputSource::Fixture {
                uids: filter_uids,
                element: None,
                param: None,
            },
        ) => uids.iter().any(|uid| filter_uids.contains(uid)),
        (
            OutputSource::Console { universe, address },
            OutputSource::Console {
                universe: filter_universe,
                address: filter_address,
            },
        ) => {
            ranges_overlap(*universe, *filter_universe)
                && filter_address.is_none_or(|filter| address.is_none_or(|addr| addr == filter))
        }
        _ => false,
    }
}

/// Returns whether two optional universe ranges overlap, treating an unset range as any.
fn ranges_overlap(lhs: Option<DmxRange>, rhs: Option<DmxRange>) -> bool {
    match (lhs, rhs) {
        (Some(lhs), Some(rhs)) => lhs.start <= rhs.end && rhs.start <= lhs.end,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const FIXTURE_A: &str = "4ae7db64-12d9-4a7f-982e-268791b84766";
    const FIXTURE_B: &str = "65f290d5-06d9-4809-9e02-f7a5ab73218f";

    /// Builds a schema 17 output binding from a fixture to an sACN universe.
    fn fixture_to_sacn(uid: &str, universe: u16) -> Value {
        json!({
            "source": {"type": "Fixture", "data": {"uids": [uid], "element": null, "param": null}},
            "target": {"type": "Transport", "data": {
                "target": "sacn", "universe": {"start": universe, "end": universe}, "address": 1
            }},
            "priority": 0,
            "clone": false
        })
    }

    /// Builds a schema 17 whole-fixture output disabled rule.
    fn disabled_fixture(uid: &str) -> Value {
        json!({"type": "Output", "data": {
            "source": {"type": "Fixture", "data": {"uids": [uid], "element": null, "param": null}},
            "priority": 0,
            "clone": false
        }})
    }

    /// Builds a schema 17 input disabled rule for an sACN universe.
    fn disabled_sacn_input() -> Value {
        json!({"type": "Input", "data": {
            "source": {"type": "Transport", "data": {
                "transport": "sacn", "universe": {"start": 3, "end": 3}, "address": null
            }},
            "priority": 0,
            "clone": false
        }})
    }

    /// Output disabled rules are dropped together with the output bindings they silenced, the
    /// rest move to `routes`, input rules and unaffected outputs survive, and the version is
    /// stamped.
    #[test]
    fn schema_17_disabled_rules_drop_the_outputs_they_silenced() {
        let mut showfile = json!({
            "metadata": {"showfileVersion": 17},
            "bindings": {
                "input": [],
                "output": [fixture_to_sacn(FIXTURE_A, 1), fixture_to_sacn(FIXTURE_B, 2)],
                "disabled": [disabled_fixture(FIXTURE_A), disabled_sacn_input()]
            }
        });

        migrate_showfile_json(&mut showfile, 17).expect("migrate");

        assert_eq!(
            showfile["metadata"]["showfile_version"],
            CURRENT_SHOWFILE_VERSION
        );
        assert_eq!(
            showfile["routes"]["output"],
            json!([fixture_to_sacn(FIXTURE_B, 2)])
        );
        assert_eq!(
            showfile["routes"]["disabled"],
            json!([disabled_sacn_input()])
        );
    }

    /// An output binding targeting `Disabled` silenced its source's other output bindings.
    #[test]
    fn schema_17_disabled_targets_drop_the_outputs_they_silenced() {
        let disabled_target = json!({
            "source": {"type": "Fixture", "data": {"uids": [FIXTURE_A], "element": null, "param": null}},
            "target": {"type": "Disabled"},
            "priority": 5,
            "clone": false
        });
        let mut showfile = json!({
            "metadata": {"showfileVersion": 17},
            "bindings": {
                "input": [],
                "output": [fixture_to_sacn(FIXTURE_A, 1), disabled_target, fixture_to_sacn(FIXTURE_B, 2)],
                "disabled": []
            }
        });

        migrate_showfile_json(&mut showfile, 17).expect("migrate");

        assert_eq!(
            showfile["routes"]["output"],
            json!([fixture_to_sacn(FIXTURE_B, 2)])
        );
    }

    /// A whole-fixture filter silenced additional breaks, but element filters did not.
    #[test]
    fn legacy_filters_match_breaks_and_respect_element_scope() {
        let uid = FIXTURE_A.parse().unwrap();
        let fixture = |element| OutputSource::Fixture {
            uids: vec![uid],
            element,
            param: None,
        };
        let second_break = OutputSource::FixtureBreak {
            uids: vec![uid],
            dmx_break: 2,
        };

        assert!(legacy_filter_matches(&second_break, &fixture(None)));
        assert!(!legacy_filter_matches(&second_break, &fixture(Some(1))));
        assert!(legacy_filter_matches(&fixture(Some(1)), &fixture(Some(1))));
        assert!(!legacy_filter_matches(&fixture(None), &fixture(Some(1))));
    }

    /// Console filters matched overlapping universes and equal or unset addresses.
    #[test]
    fn legacy_console_filters_match_overlapping_universes() {
        let console = |start, end, address| OutputSource::Console {
            universe: Some(DmxRange { start, end }),
            address,
        };

        assert!(legacy_filter_matches(
            &console(1, 2, Some(5)),
            &console(2, 3, None)
        ));
        assert!(legacy_filter_matches(
            &console(1, 1, None),
            &console(1, 1, Some(5))
        ));
        assert!(!legacy_filter_matches(
            &console(1, 1, Some(4)),
            &console(1, 1, Some(5))
        ));
        assert!(!legacy_filter_matches(
            &console(1, 1, None),
            &console(2, 2, None)
        ));
    }

    /// Schema 19 assignments, empty slots included, become slots with the Go button.
    #[test]
    fn schema_19_control_assignments_become_go_slots() {
        let mut showfile = json!({"controlAssignments": [{"Clip": 3}, null, {"Master": 2}]});

        control_assignments_to_slots(&mut showfile).unwrap();

        assert_eq!(
            showfile,
            json!({"controlSlots": [
                {"assignment": {"Clip": 3}, "buttonMode": "Go"},
                {"assignment": null, "buttonMode": "Go"},
                {"assignment": {"Master": 2}, "buttonMode": "Go"}
            ]})
        );
    }

    /// A schema 19 showfile without control assignments is left as it is.
    #[test]
    fn schema_19_without_control_assignments_is_unchanged() {
        let mut showfile = json!({"variables": {}});

        control_assignments_to_slots(&mut showfile).unwrap();

        assert_eq!(showfile, json!({"variables": {}}));
    }

    /// Schema 20 bindings move to `routes` with their lists untouched.
    #[test]
    fn schema_20_bindings_become_routes() {
        let bindings = json!({"input": [], "output": [fixture_to_sacn("a", 1)], "disabled": []});
        let mut showfile = json!({"bindings": bindings.clone(), "variables": {}});

        bindings_to_routes(&mut showfile).unwrap();

        assert_eq!(showfile, json!({"routes": bindings, "variables": {}}));
    }

    /// Schema 22 control slots move to `faders`, and control action references in mappings
    /// and timelines become fader actions with a `fader_index` argument, while unrelated
    /// action references and other objects using a control action ID are left alone.
    #[test]
    fn schema_22_control_slots_become_faders() {
        let slots = json!([{"assignment": {"Clip": 3}, "buttonMode": "Flash"}]);
        let mut showfile = json!({
            "controlSlots": slots.clone(),
            "midiMappings": [
                {"action": {"id": "control.level", "arguments": {"control_index": 1}}},
                {"action": {"id": "master.level", "arguments": {"master": "abc"}}}
            ],
            "oscMappings": [
                {"action": {"id": "control.button", "arguments": {"control_index": 2}}}
            ],
            "panel": {"id": "control.go"},
            "timelines": [{"tracks": [{"actions": [
                {"kind": {"id": "control.go", "arguments": {"control_index": 4}}}
            ]}]}]
        });

        control_slots_to_faders(&mut showfile).unwrap();

        assert_eq!(
            showfile,
            json!({
                "faders": slots,
                "midiMappings": [
                    {"action": {"id": "fader.level", "arguments": {"fader_index": 1}}},
                    {"action": {"id": "master.level", "arguments": {"master": "abc"}}}
                ],
                "oscMappings": [
                    {"action": {"id": "fader.button", "arguments": {"fader_index": 2}}}
                ],
                "panel": {"id": "control.go"},
                "timelines": [{"tracks": [{"actions": [
                    {"kind": {"id": "fader.go", "arguments": {"fader_index": 4}}}
                ]}]}]
            })
        );
    }

    /// A schema 19 showfile carries its control assignments through every later step into
    /// `faders`, keeping the Go button mode the schema 20 step added.
    #[test]
    fn schema_19_control_assignments_reach_faders() {
        let mut showfile = json!({
            "metadata": {"showfileVersion": 19},
            "controlAssignments": [{"Clip": 3}]
        });

        migrate_showfile_json(&mut showfile, 19).expect("migrate");

        assert_eq!(
            showfile["faders"],
            json!([{"assignment": {"Clip": 3}, "button_mode": "Go"}])
        );
        assert!(showfile.get("controlSlots").is_none());
    }
}
