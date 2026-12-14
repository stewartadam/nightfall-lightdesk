// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Schema 30 → 31: cues and cue parts keep their tracking in a required `tracking_mode`.
//!
//! Schema 30 stored a `tracking_flags` bit set on every cue and cue part next to an optional
//! cue `tracking_mode`, and a cue without a mode tracked by its flags. Schema 31 drops the flag
//! fields and the unused `FX` bit (4), makes the cue mode required, gives cue parts a mode of
//! their own, and removes the sequence `release_on_start` flag, which nothing read.
//!
//! The rewrite keeps playback unchanged: a cue without a mode gets its old flags as an
//! explicit mode, and a cue part, whose flags playback never read, inherits from its cue.

use serde_json::{Map, Value, json};

/// Bits that schema 31 tracking flags can hold: `HTP` (1) and `LTP` (2).
const TRACKING_FLAG_MASK: u64 = 3;

/// Rewrites tracking on every saved cue and cue part and drops `release_on_start`.
///
/// Cues are found wherever they are nested, recognised by `tracking_flags` next to
/// `instructions`, so sequence setup and release cues and cues stored outside the cue list are
/// converted too. Objects inside a `parts` array are cue parts.
pub(super) fn migrate_v30_to_v31(showfile: &mut Value) -> Result<(), String> {
    migrate_nested(showfile, false);
    Ok(())
}

/// Recursively migrates `value`, where `in_parts` says it sits directly in a `parts` array.
fn migrate_nested(value: &mut Value, in_parts: bool) {
    match value {
        Value::Object(object) => {
            if is_cue_like(object) {
                migrate_tracking(object, in_parts);
            }
            if object.contains_key("steps") {
                object.remove("release_on_start");
            }
            if let Some(mode) = object.get_mut("tracking_mode") {
                mask_mode_flags(mode);
            }
            for (key, child) in object.iter_mut() {
                match child {
                    Value::Array(items) if key == "parts" => {
                        items.iter_mut().for_each(|item| migrate_nested(item, true));
                    }
                    _ => migrate_nested(child, false),
                }
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| migrate_nested(item, false)),
        _ => {}
    }
}

/// Returns whether `object` has the shape of a persisted cue or cue part.
fn is_cue_like(object: &Map<String, Value>) -> bool {
    object.contains_key("tracking_flags") && object.contains_key("instructions")
}

/// Replaces a cue or cue part's `tracking_flags` with the `tracking_mode` that keeps its
/// playback: a part inherits, and a cue without a mode gets its flags as an explicit mode.
fn migrate_tracking(object: &mut Map<String, Value>, is_part: bool) {
    let flags = object.remove("tracking_flags").unwrap_or(Value::Null);
    let has_mode = object
        .get("tracking_mode")
        .is_some_and(|mode| !mode.is_null());
    if is_part {
        object.insert("tracking_mode".to_string(), json!({ "type": "Inherit" }));
    } else if !has_mode {
        object.insert(
            "tracking_mode".to_string(),
            json!({ "type": "Flags", "data": masked_flags(&flags) }),
        );
    }
}

/// Drops the retired `FX` bit from the flags of an explicit `Flags` tracking mode.
fn mask_mode_flags(mode: &mut Value) {
    if mode["type"] == "Flags" {
        let flags = masked_flags(&mode["data"]);
        mode["data"] = flags;
    }
}

/// Returns `flags` as a composed bit set without the retired `FX` bit.
///
/// Flags serialize as a variant name for a single flag and as `{"__Composed__": bits}`
/// otherwise. Anything unreadable becomes the default of intensity and attributes.
fn masked_flags(flags: &Value) -> Value {
    let bits = match flags {
        Value::String(name) => match name.as_str() {
            "HTP" => 1,
            "LTP" => 2,
            _ => 0,
        },
        Value::Object(object) => object
            .get("__Composed__")
            .and_then(Value::as_u64)
            .unwrap_or(TRACKING_FLAG_MASK),
        _ => TRACKING_FLAG_MASK,
    };
    json!({ "__Composed__": bits & TRACKING_FLAG_MASK })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Checks that a cue without a mode keeps its old flags as an explicit mode without the
    /// `FX` bit, that its parts inherit, and that the sequence loses `release_on_start`.
    #[test]
    fn cue_flags_become_modes_and_parts_inherit() {
        let mut showfile = json!({
            "cues": [{
                "instructions": [],
                "tracking_flags": { "__Composed__": 5 },
                "tracking_mode": null,
                "parts": [{
                    "instructions": [],
                    "tracking_flags": "LTP"
                }]
            }],
            "sequences": [{
                "steps": [],
                "release_on_start": false,
                "tracking_mode": { "type": "Flags", "data": { "__Composed__": 7 } },
                "setup_cue": {
                    "instructions": [],
                    "tracking_flags": { "__Composed__": 7 },
                    "tracking_mode": { "type": "Inherit" }
                }
            }]
        });
        migrate_v30_to_v31(&mut showfile).unwrap();

        let cue = &showfile["cues"][0];
        assert_eq!(
            cue["tracking_mode"],
            json!({ "type": "Flags", "data": { "__Composed__": 1 } })
        );
        assert!(cue.get("tracking_flags").is_none());
        assert_eq!(
            cue["parts"][0],
            json!({ "instructions": [], "tracking_mode": { "type": "Inherit" } })
        );

        let sequence = &showfile["sequences"][0];
        assert!(sequence.get("release_on_start").is_none());
        assert_eq!(
            sequence["tracking_mode"],
            json!({ "type": "Flags", "data": { "__Composed__": 3 } })
        );
        assert_eq!(
            sequence["setup_cue"],
            json!({ "instructions": [], "tracking_mode": { "type": "Inherit" } })
        );
    }

    /// Checks that the packaged demo show, saved by an older build, has no cue flags,
    /// missing cue modes or `release_on_start` left after the migration.
    #[test]
    fn demo_showfile_has_no_legacy_tracking_left() {
        let mut showfile = crate::migrations::demo_showfile();
        migrate_v30_to_v31(&mut showfile).unwrap();
        let text = showfile.to_string();
        assert!(!text.contains("tracking_flags"));
        assert!(!text.contains("release_on_start"));
        assert!(!text.contains("\"tracking_mode\":null"));
    }
}
