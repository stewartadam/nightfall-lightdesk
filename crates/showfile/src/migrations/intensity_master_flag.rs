// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Schema 28 → 29: the parameter `use_grandmaster` flag becomes `scaled_by_intensity_masters`.
//!
//! Nightfall has no separate grand master: every intensity master, whatever it targets,
//! scales the parameters that carry this flag. The new name says so.

use serde_json::{Map, Value};

/// The parameter metadata key used before schema 29.
const LEGACY_KEY: &str = "use_grandmaster";

/// The parameter metadata key used from schema 29.
const KEY: &str = "scaled_by_intensity_masters";

/// Renames the intensity master flag on every saved parameter.
///
/// Parameter metadata is found wherever it is nested, recognised by the legacy flag next to a
/// `merge_type`, so parameters stored outside the patched fixtures are converted too.
pub(super) fn migrate_v28_to_v29(showfile: &mut Value) -> Result<(), String> {
    rename_nested(showfile);
    Ok(())
}

/// Recursively renames the flag in `value` and everything nested in it.
fn rename_nested(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if is_parameter_metadata(object)
                && let Some(flag) = object.remove(LEGACY_KEY)
            {
                object.insert(KEY.to_string(), flag);
            }
            object.values_mut().for_each(rename_nested);
        }
        Value::Array(items) => items.iter_mut().for_each(rename_nested),
        _ => {}
    }
}

/// Returns whether `object` has the shape of persisted parameter metadata.
fn is_parameter_metadata(object: &Map<String, Value>) -> bool {
    object.contains_key(LEGACY_KEY) && object.contains_key("merge_type")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Checks that patched fixture parameters get the new flag name with their value kept,
    /// and that an unrelated object with the legacy key is left alone.
    #[test]
    fn parameter_flag_is_renamed() {
        let mut showfile = json!({
            "fixtures": [{
                "elements": [{
                    "parameters": [
                        { "merge_type": "HTP", "use_grandmaster": true },
                        { "merge_type": "LTP", "use_grandmaster": false }
                    ]
                }]
            }],
            "unrelated": { "use_grandmaster": true }
        });
        migrate_v28_to_v29(&mut showfile).unwrap();

        let parameters = &showfile["fixtures"][0]["elements"][0]["parameters"];
        assert_eq!(
            parameters[0],
            json!({ "merge_type": "HTP", "scaled_by_intensity_masters": true })
        );
        assert_eq!(
            parameters[1],
            json!({ "merge_type": "LTP", "scaled_by_intensity_masters": false })
        );
        assert_eq!(showfile["unrelated"], json!({ "use_grandmaster": true }));
    }
}
