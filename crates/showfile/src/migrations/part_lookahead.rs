// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Schema 31 → 32: an unset cue part `lookahead` inherits its cue's lookahead.
//!
//! Schema 31 treated a part without `lookahead` as lookahead off. Schema 32 makes it follow
//! the cue. To keep saved shows playing the same, a part that left `lookahead` unset under a
//! cue with lookahead on gets an explicit `false`. Under any other cue, inheriting already
//! gives off, so the part stays unset and follows the cue from now on.

use serde_json::{Map, Value};

/// Turns lookahead off explicitly on unset parts of cues that have lookahead on.
///
/// Cues are found wherever they are nested, recognised by `instructions` next to a `parts`
/// array, so sequence setup and release cues are converted too.
pub(super) fn migrate_v31_to_v32(showfile: &mut Value) -> Result<(), String> {
    migrate_nested(showfile);
    Ok(())
}

/// Recursively finds cues in `value` and pins their unset parts' lookahead.
fn migrate_nested(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if is_cue_with_lookahead(object)
                && let Some(Value::Array(parts)) = object.get_mut("parts")
            {
                parts
                    .iter_mut()
                    .filter_map(Value::as_object_mut)
                    .filter(|part| part.get("lookahead").is_none_or(Value::is_null))
                    .for_each(|part| {
                        part.insert("lookahead".to_string(), Value::Bool(false));
                    });
            }
            object.values_mut().for_each(migrate_nested);
        }
        Value::Array(items) => items.iter_mut().for_each(migrate_nested),
        _ => {}
    }
}

/// Returns whether `object` is a persisted cue whose own lookahead is on.
fn is_cue_with_lookahead(object: &Map<String, Value>) -> bool {
    object.contains_key("instructions") && object.get("lookahead") == Some(&Value::Bool(true))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Checks that unset parts under a lookahead cue turn off explicitly, while explicit parts
    /// and parts of cues without lookahead stay as they were.
    #[test]
    fn unset_parts_under_lookahead_cues_stay_off() {
        let mut showfile = json!({
            "cues": [
                {
                    "instructions": [],
                    "lookahead": true,
                    "parts": [
                        { "instructions": [] },
                        { "instructions": [], "lookahead": null },
                        { "instructions": [], "lookahead": true }
                    ]
                },
                {
                    "instructions": [],
                    "lookahead": false,
                    "parts": [{ "instructions": [] }]
                }
            ]
        });
        migrate_v31_to_v32(&mut showfile).unwrap();

        let parts = &showfile["cues"][0]["parts"];
        assert_eq!(parts[0]["lookahead"], json!(false));
        assert_eq!(parts[1]["lookahead"], json!(false));
        assert_eq!(parts[2]["lookahead"], json!(true));
        assert!(showfile["cues"][1]["parts"][0].get("lookahead").is_none());
    }
}
