// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Schema 33 → 34: go-to-cue actions name their cue instead of a step position.
//!
//! Schema 33 stored `clip.goto` with `cue_index`, the one-based position of a step in the
//! clip's sequence, so reordering a sequence silently moved every saved jump to another cue.
//! Schema 34 stores `cue`, the UID of the cue itself. Each saved jump becomes the cue that
//! sits at its position today, so saved shows keep jumping to the same cues.
//!
//! Command text changes meaning too: `clip 1 goto 2` meant step 2 and now means cue 2. Stored
//! `desk.eval` commands and macro text are rewritten to the number of the cue at that step,
//! or to `goto step 2` when no cue number can be found, so every line keeps its old target.

use std::collections::HashMap;

use nightfall_cmd_parse::lexicon::aliases::canonicalize_alias_any_scope;
use nightfall_cmd_parse::statement_ranges;
use serde_json::{Map, Value};
use uuid::Uuid;

/// Replaces `cue_index` on every stored `clip.goto` reference with the UID of the cue at
/// that position in the clip's sequence.
///
/// References are found wherever they are nested (timelines, controller mappings, boards),
/// so no persisted location is missed. A jump whose clip, sequence or position no longer
/// resolves gets the nil UID, which binding diagnostics report as a missing cue instead of
/// the jump landing somewhere else. References already in the v34 shape pass through.
pub(super) fn migrate_v33_to_v34(showfile: &mut Value) -> Result<(), String> {
    let steps_by_clip = sequence_steps_by_clip(showfile);
    let command_text = CommandTextGotos::new(showfile);
    migrate_nested(showfile, &steps_by_clip, &command_text);
    if let Some(Value::Array(macros)) = showfile.get_mut("macros") {
        for macro_value in macros {
            for field in ["commands", "release_commands"] {
                if let Some(Value::String(text)) = macro_value.get_mut(field) {
                    *text = command_text.rewrite_lines(text);
                }
            }
        }
    }
    Ok(())
}

/// Rewrites `clip <id> goto <position>` in command text to the number of the cue at that
/// position, since the command now names a cue number, or to `goto step <position>`.
struct CommandTextGotos {
    /// Step cue UIDs of the sequence each clip plays, keyed by clip number.
    steps_by_clip_id: HashMap<u64, Vec<Uuid>>,
    /// Cue numbers keyed by cue UID.
    cue_numbers: HashMap<Uuid, u64>,
}

impl CommandTextGotos {
    /// Indexes the clips, sequences and cues that command text can name.
    fn new(showfile: &Value) -> Self {
        let steps_by_clip_uid = sequence_steps_by_clip(showfile);
        let steps_by_clip_id = array(showfile, "clips")
            .filter_map(|clip| {
                let identifiers = clip.get("identifiers")?;
                let steps = steps_by_clip_uid.get(&parse_uid(identifiers.get("uid")?)?)?;
                Some((identifiers.get("id")?.as_u64()?, steps.clone()))
            })
            .collect();
        let cue_numbers = array(showfile, "cues")
            .filter_map(|cue| {
                let identifiers = cue.get("identifiers")?;
                Some((
                    parse_uid(identifiers.get("uid")?)?,
                    identifiers.get("id")?.as_u64()?,
                ))
            })
            .collect();
        Self {
            steps_by_clip_id,
            cue_numbers,
        }
    }

    /// Rewrites each line of multi-line command text, such as a macro body.
    fn rewrite_lines(&self, text: &str) -> String {
        text.split('\n')
            .map(|line| self.rewrite_command(line))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Rewrites every `;`-separated statement of one command, keeping separators and spacing.
    fn rewrite_command(&self, command: &str) -> String {
        let mut rewritten = String::with_capacity(command.len());
        let mut copied = 0;
        for range in statement_ranges(command) {
            rewritten.push_str(&command[copied..range.start]);
            rewritten.push_str(&self.rewrite_statement(&command[range.start..range.end]));
            copied = range.end;
        }
        rewritten.push_str(&command[copied..]);
        rewritten
    }

    /// Rewrites the position of one `clip <ids> goto <position>` statement, returning any
    /// other statement unchanged.
    ///
    /// A single numbered clip whose step still holds a cue gets that cue's number. Anything
    /// else, such as a clip range or a step past the end of the sequence, gets
    /// `step <position>`, which keeps the old meaning.
    fn rewrite_statement(&self, statement: &str) -> String {
        let words = word_spans(statement);
        let Some((_, keyword)) = words.first() else {
            return statement.to_string();
        };
        let keyword = canonicalize_alias_any_scope(keyword).unwrap_or(keyword);
        if !keyword.eq_ignore_ascii_case("clip") {
            return statement.to_string();
        }
        let Some(goto_index) = words
            .iter()
            .position(|(_, word)| word.eq_ignore_ascii_case("goto"))
        else {
            return statement.to_string();
        };
        let Some(&(start, position)) = words.get(goto_index + 1) else {
            return statement.to_string();
        };
        let Ok(position_value) = position.parse::<usize>() else {
            return statement.to_string();
        };
        let clip_id = match &words[1..goto_index] {
            [(_, clip_id)] => clip_id.parse::<u64>().ok(),
            _ => None,
        };
        let replacement = clip_id
            .and_then(|clip_id| self.steps_by_clip_id.get(&clip_id))
            .and_then(|steps| steps.get(position_value.checked_sub(1)?))
            .and_then(|cue_uid| self.cue_numbers.get(cue_uid))
            .map(u64::to_string)
            .unwrap_or_else(|| {
                tracing::warn!(statement, "Goto step names no cue; keeping it as a step");
                format!("step {position}")
            });
        format!(
            "{}{replacement}{}",
            &statement[..start],
            &statement[start + position.len()..]
        )
    }
}

/// Splits text into whitespace-separated words, each with its byte offset.
fn word_spans(text: &str) -> Vec<(usize, &str)> {
    let mut spans = Vec::new();
    let mut start = None;
    for (index, character) in text.char_indices() {
        match (character.is_whitespace(), start) {
            (true, Some(word_start)) => {
                spans.push((word_start, &text[word_start..index]));
                start = None;
            }
            (false, None) => start = Some(index),
            _ => {}
        }
    }
    if let Some(word_start) = start {
        spans.push((word_start, &text[word_start..]));
    }
    spans
}

/// Maps each clip UID to the step cue UIDs of the sequence it plays, in step order.
fn sequence_steps_by_clip(showfile: &Value) -> HashMap<Uuid, Vec<Uuid>> {
    let steps_by_sequence: HashMap<Uuid, Vec<Uuid>> = array(showfile, "sequences")
        .filter_map(|sequence| {
            let uid = parse_uid(sequence.get("identifiers")?.get("uid")?)?;
            let steps = sequence
                .get("steps")?
                .as_array()?
                .iter()
                .map(|step| parse_uid(step).unwrap_or_else(Uuid::nil))
                .collect();
            Some((uid, steps))
        })
        .collect();
    array(showfile, "clips")
        .filter_map(|clip| {
            let uid = parse_uid(clip.get("identifiers")?.get("uid")?)?;
            let source = clip.get("source")?;
            if source.get("type")?.as_str()? != "Sequence" {
                return None;
            }
            let steps = steps_by_sequence.get(&parse_uid(source.get("data")?)?)?;
            Some((uid, steps.clone()))
        })
        .collect()
}

/// Iterates the entries of a top-level showfile array, or nothing when it is absent.
fn array<'a>(showfile: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    showfile
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// Parses a UID stored in either simple or hyphenated form.
fn parse_uid(value: &Value) -> Option<Uuid> {
    Uuid::parse_str(value.as_str()?).ok()
}

/// Recursively migrates every go-to-cue reference in `value` and everything nested in it.
fn migrate_nested(
    value: &mut Value,
    steps_by_clip: &HashMap<Uuid, Vec<Uuid>>,
    command_text: &CommandTextGotos,
) {
    match value {
        Value::Object(object) => {
            migrate_object(object, steps_by_clip);
            migrate_eval_command(object, command_text);
            for child in object.values_mut() {
                migrate_nested(child, steps_by_clip, command_text);
            }
        }
        Value::Array(items) => {
            for item in items {
                migrate_nested(item, steps_by_clip, command_text);
            }
        }
        _ => {}
    }
}

/// Rewrites goto statements in the command text of a `desk.eval` reference.
fn migrate_eval_command(object: &mut Map<String, Value>, command_text: &CommandTextGotos) {
    if object.get("id").and_then(Value::as_str) != Some("desk.eval") {
        return;
    }
    if let Some(Value::String(command)) = object
        .get_mut("arguments")
        .and_then(|arguments| arguments.get_mut("command"))
    {
        *command = command_text.rewrite_command(command);
    }
}

/// Converts one object when it is a `clip.goto` reference that still stores a position.
fn migrate_object(object: &mut Map<String, Value>, steps_by_clip: &HashMap<Uuid, Vec<Uuid>>) {
    if object.get("id").and_then(Value::as_str) != Some("clip.goto") {
        return;
    }
    let Some(Value::Object(arguments)) = object.get_mut("arguments") else {
        return;
    };
    let Some(position) = arguments.remove("cue_index") else {
        return;
    };
    let cue = arguments
        .get("clip")
        .and_then(parse_uid)
        .and_then(|clip| steps_by_clip.get(&clip))
        .zip(position.as_u64())
        .and_then(|(steps, position)| {
            let index = usize::try_from(position.checked_sub(1)?).ok()?;
            steps.get(index).copied()
        })
        .unwrap_or_else(|| {
            tracing::warn!(
                ?arguments,
                %position,
                "Go-to-cue position no longer names a cue; the jump is left without one"
            );
            Uuid::nil()
        });
    arguments.insert("cue".to_string(), Value::from(cue.to_string()));
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const CLIP: &str = "cd19c920ae7c4d998ff431fade6dfa69";
    const SEQUENCE: &str = "5f0c2f6cb0e04f53a7d7a2a41a0f0e11";
    const CUE_A: &str = "0b1f4c7e9a3d4f2b8c6e1a2d3f4b5c6d";
    const CUE_B: &str = "1c2d3e4f5a6b4c7d8e9f0a1b2c3d4e5f";

    /// Builds a showfile whose clip plays a two-step sequence, with `reference` stored on a
    /// timeline action and on a MIDI mapping.
    fn showfile_with(reference: Value) -> Value {
        json!({
            "clips": [{
                "identifiers": {"id": 1, "uid": CLIP, "label": ""},
                "source": {"type": "Sequence", "data": SEQUENCE}
            }],
            "sequences": [{
                "identifiers": {"id": 1, "uid": SEQUENCE, "label": ""},
                "steps": [CUE_A, CUE_B]
            }],
            "cues": [
                {"identifiers": {"id": 7, "uid": CUE_A, "label": ""}},
                {"identifiers": {"id": 3, "uid": CUE_B, "label": ""}}
            ],
            "timelines": [{"tracks": [{"actions": [{"action": reference.clone()}]}]}],
            "midiMappings": [{"action": reference}]
        })
    }

    /// Checks that a saved jump to position 2 becomes the cue at that step, wherever it is
    /// stored, and drops the position.
    #[test]
    fn positions_become_the_cue_at_that_step() {
        let mut showfile = showfile_with(json!({
            "id": "clip.goto",
            "arguments": {"clip": CLIP, "cue_index": 2}
        }));
        migrate_v33_to_v34(&mut showfile).unwrap();

        let expected = json!({
            "id": "clip.goto",
            "arguments": {
                "clip": CLIP,
                "cue": Uuid::parse_str(CUE_B).unwrap().to_string()
            }
        });
        assert_eq!(
            showfile["timelines"][0]["tracks"][0]["actions"][0]["action"],
            expected
        );
        assert_eq!(showfile["midiMappings"][0]["action"], expected);
    }

    /// Checks that `clip 1 goto 2` in eval commands and macro text becomes the number of the
    /// cue at step 2, and that steps with no cue number, including clip ranges, become
    /// `goto step N` so they keep their old target.
    #[test]
    fn goto_command_text_names_the_cue_number() {
        let mut showfile = showfile_with(json!({
            "id": "desk.eval",
            "arguments": {"command": "clip 1 go; exec 1 goto 2 ;clip 1 goto 9; clip 1+2  goto 1 /x"}
        }));
        showfile["macros"] = json!([{
            "commands": "clip 1 goto 1\nclip 2 goto 1",
            "release_commands": "clip 1 goto 2"
        }]);
        migrate_v33_to_v34(&mut showfile).unwrap();

        assert_eq!(
            showfile["midiMappings"][0]["action"]["arguments"]["command"],
            json!("clip 1 go; exec 1 goto 3 ;clip 1 goto step 9; clip 1+2  goto step 1 /x")
        );
        assert_eq!(
            showfile["macros"][0]["commands"],
            json!("clip 1 goto 7\nclip 2 goto step 1")
        );
        assert_eq!(
            showfile["macros"][0]["release_commands"],
            json!("clip 1 goto 3")
        );
    }

    /// Checks that a position past the end of the sequence gets the nil cue rather than
    /// another cue, and that the step is idempotent.
    #[test]
    fn unresolvable_positions_name_no_cue() {
        let mut showfile = showfile_with(json!({
            "id": "clip.goto",
            "arguments": {"clip": CLIP, "cue_index": 3}
        }));
        migrate_v33_to_v34(&mut showfile).unwrap();
        let migrated = showfile.clone();
        migrate_v33_to_v34(&mut showfile).unwrap();

        assert_eq!(
            showfile["midiMappings"][0]["action"]["arguments"]["cue"],
            json!(Uuid::nil().to_string())
        );
        assert_eq!(showfile, migrated);
    }
}
