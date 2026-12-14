// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Locates the cues and cue parts a showfile saves, for migrations that rewrite them.
//!
//! JSON objects carry no type tag, so migrations reach cues by the paths the showfile stores
//! them at instead of guessing from an object's keys: the top-level `cues` list and the
//! `setup_cue` and `release_cue` of every sequence. Cue parts only live in a cue's `parts`.

use serde_json::{Map, Value};

/// Keys of the cues every saved sequence owns.
const SEQUENCE_CUE_KEYS: [&str; 2] = ["setup_cue", "release_cue"];

/// Calls `visit` on every saved sequence object.
pub(super) fn for_each_sequence(
    showfile: &mut Value,
    mut visit: impl FnMut(&mut Map<String, Value>),
) {
    if let Some(Value::Array(sequences)) = showfile.get_mut("sequences") {
        sequences
            .iter_mut()
            .filter_map(Value::as_object_mut)
            .for_each(&mut visit);
    }
}

/// Calls `visit` on every saved cue: each entry of the cue list and each sequence's setup and
/// release cue.
pub(super) fn for_each_cue(showfile: &mut Value, mut visit: impl FnMut(&mut Map<String, Value>)) {
    if let Some(Value::Array(cues)) = showfile.get_mut("cues") {
        cues.iter_mut()
            .filter_map(Value::as_object_mut)
            .for_each(&mut visit);
    }
    for_each_sequence(showfile, |sequence| {
        for key in SEQUENCE_CUE_KEYS {
            if let Some(cue) = sequence.get_mut(key).and_then(Value::as_object_mut) {
                visit(cue);
            }
        }
    });
}

/// Returns the part objects saved in a cue's `parts` list.
pub(super) fn cue_parts(
    cue: &mut Map<String, Value>,
) -> impl Iterator<Item = &mut Map<String, Value>> {
    cue.get_mut("parts")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Checks that every saved cue is visited once, including sequence setup and release cues,
    /// and that objects elsewhere that merely look like cues are left alone.
    #[test]
    fn visits_cue_list_and_sequence_cues_only() {
        let mut showfile = json!({
            "cues": [{ "id": "listed" }],
            "sequences": [{
                "setup_cue": { "id": "setup" },
                "release_cue": { "id": "release" }
            }],
            "timelines": [{ "instructions": [], "parts": [], "id": "lookalike" }]
        });
        let mut visited = Vec::new();
        for_each_cue(&mut showfile, |cue| {
            visited.push(cue["id"].as_str().unwrap_or_default().to_string());
        });
        assert_eq!(visited, ["listed", "setup", "release"]);
    }

    /// Checks that a cue's parts are returned and a cue without parts yields none.
    #[test]
    fn returns_parts_of_a_cue() {
        let mut cue = json!({ "parts": [{ "id": 1 }, { "id": 2 }] });
        let cue = cue.as_object_mut().unwrap();
        assert_eq!(cue_parts(cue).count(), 2);
        assert_eq!(cue_parts(&mut Map::new()).count(), 0);
    }
}
