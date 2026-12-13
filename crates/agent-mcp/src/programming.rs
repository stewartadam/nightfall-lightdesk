// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Programming through the desk's command line, and compact views of the programmer.
//!
//! Agents program the way an operator types: each command line statement is checked with the
//! same parser the command input uses, classified by the scope it needs, and run through the
//! `desk.eval` action. Statements that act on the app rather than the show, such as saving or
//! quitting, are refused.

use std::collections::BTreeMap;

use bevy_ecs::prelude::World;
use bevy_ecs::system::SystemState;
use nightfall::prelude::{Blueprint, Group, HasIdentifiers, Macro, ValueSource};
use nightfall_cmd_parse::ast::{CommandAst, GeneralCommandAst, ObjectTypeAst};
use nightfall_cmd_parse::autocomplete::{ParseStatus, complete_command, validate_command};
use nightfall_cmd_parse::conv::simple_identifier_ast_to_single_id;
use nightfall_cmd_parse::{generate_ast, split_command_statements};
use nightfall_engine::prelude::DataProvider;
use nightfall_fixtures::prelude::{ConsoleDmxUniverses, FixtureDataProviderExt};
use nightfall_programming::prelude::Programmer;
use nightfall_programming::websocket::programmer_values;
use nightfall_selection_runtime::SpatialSelectionResolver;
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::access::AgentScope;

/// Every scope that allows a change, which statements that can do anything need.
const ALL_WRITE: &[AgentScope] = &[AgentScope::Control, AgentScope::Program, AgentScope::Patch];

/// How deep macros may start other macros before the check gives up.
const MACRO_DEPTH: usize = 4;

/// Looks up a macro's command text by number: what it runs on start and on release.
pub type MacroLookup<'a> = &'a dyn Fn(u32) -> Option<(String, String)>;

/// Returns a lookup of the show's macros by number.
pub fn show_macros(world: &World) -> impl Fn(u32) -> Option<(String, String)> + '_ {
    move |number| {
        world
            .get_resource::<DataProvider<Macro>>()?
            .iter()
            .find(|entry| entry.value().identifiers.id == number)
            .map(|entry| {
                let found = entry.value();
                (found.commands.clone(), found.release_commands.clone())
            })
    }
}

/// Checks a command line and returns the scopes running it needs.
///
/// Every statement must parse and be one agents may run. Programming always needs the program
/// scope, and statements that play back, patch or run macros add their own. A macro an agent
/// starts is checked the same way, so a macro cannot run what an agent may not.
pub fn command_scopes(text: &str, macros: MacroLookup) -> Result<Vec<AgentScope>, String> {
    let mut scopes = vec![AgentScope::Program];
    classify(text, macros, 0, &mut scopes)?;
    scopes.sort();
    Ok(scopes)
}

/// Checks the stored commands of macro `number` as an agent starting it, returning the scopes
/// starting it needs.
pub fn macro_scopes(number: u32, macros: MacroLookup) -> Result<Vec<AgentScope>, String> {
    let mut scopes = ALL_WRITE.to_vec();
    check_macro(number, macros, 0, &mut scopes)?;
    scopes.sort();
    Ok(scopes)
}

/// Parses `text` and adds the scopes each statement needs to `scopes`.
fn classify(
    text: &str,
    macros: MacroLookup,
    depth: usize,
    scopes: &mut Vec<AgentScope>,
) -> Result<(), String> {
    let statements = split_command_statements(text);
    if statements.is_empty() {
        return if depth == 0 {
            Err("The command is empty".into())
        } else {
            Ok(())
        };
    }
    let validation = validate_command(text);
    if validation.status == ParseStatus::Error {
        let mut message = format!(
            "The command does not parse at character {}",
            validation.furthest_pos
        );
        if let Some(detail) = &validation.message {
            message.push_str(&format!(": {detail}"));
        } else if !validation.expected_tokens.is_empty() {
            message.push_str(&format!(
                ". Expected one of: {}",
                validation.expected_tokens.join(", ")
            ));
        }
        return Err(message);
    }
    for statement in statements {
        let needed = match statement_scopes(statement)? {
            Needs::Scopes(needed) => needed,
            Needs::Macro(number) => {
                check_macro(number, macros, depth, scopes)?;
                ALL_WRITE
            }
        };
        for scope in needed {
            if !scopes.contains(scope) {
                scopes.push(*scope);
            }
        }
    }
    Ok(())
}

/// Checks both command lists of macro `number`, refusing what agents may not run.
fn check_macro(
    number: u32,
    macros: MacroLookup,
    depth: usize,
    scopes: &mut Vec<AgentScope>,
) -> Result<(), String> {
    if depth >= MACRO_DEPTH {
        return Err(format!(
            "Macro {number} starts macros more than {MACRO_DEPTH} deep, so agents cannot run it"
        ));
    }
    let Some((commands, release)) = macros(number) else {
        return Ok(());
    };
    for text in [commands, release] {
        classify(&text, macros, depth + 1, scopes)
            .map_err(|error| format!("Macro {number} cannot be run by agents: {error}"))?;
    }
    Ok(())
}

/// What a statement needs before an agent may run it.
enum Needs {
    /// These scopes, on top of program.
    Scopes(&'static [AgentScope]),
    /// Starting this macro, whose own commands must be checked.
    Macro(u32),
}

/// Returns what one statement needs, or why agents may not run it.
///
/// Every kind of command is listed, so a new kind fails to compile here rather than slip
/// through with too little scope.
fn statement_scopes(statement: &str) -> Result<Needs, String> {
    use GeneralCommandAst as General;
    const NONE: &[AgentScope] = &[];
    const CONTROL: &[AgentScope] = &[AgentScope::Control];
    const PATCH: &[AgentScope] = &[AgentScope::Patch];
    let ast = generate_ast(statement).map_err(|error| format!("{statement}: {error}"))?;
    let refused = |reason: &str| Err(format!("`{}` {reason}", statement.trim()));
    Ok(Needs::Scopes(match ast {
        CommandAst::General(general) => match general {
            General::NewShowfile(_)
            | General::Save(_)
            | General::Load(_)
            | General::Quit(_)
            | General::Debug(_)
            | General::SetFps(_)
            | General::Log(_) => {
                return refused("acts on the app, not the show, so agents cannot run it");
            }
            General::Undo(_) | General::Redo(_) => {
                return refused("is not available here. Use the undo and redo tools");
            }
            General::StoreFixture(_) | General::StoreFixtureOffset(_) => PATCH,
            General::Delete(command) if is_patch_object(&command.object_type) => PATCH,
            General::Rename(command) if is_patch_object(&command.object_type) => PATCH,
            General::SetObjectProperty(command) if is_patch_object(&command.object_type) => PATCH,
            _ => NONE,
        },
        // Stopping a running macro moves it on to its release commands, so both starting and
        // stopping check the macro's stored commands.
        CommandAst::Macro(command) => {
            let number = simple_identifier_ast_to_single_id(&command.macro_id)
                .ok_or_else(|| format!("`{}` must name one macro", statement.trim()))?;
            return Ok(Needs::Macro(number));
        }
        CommandAst::Flow(_)
        | CommandAst::FxModule(_)
        | CommandAst::Fx(_)
        | CommandAst::Clip(_)
        | CommandAst::Timecode(_)
        | CommandAst::Timeline(_)
        | CommandAst::Tempo(_) => CONTROL,
        CommandAst::PatchAdd(_) | CommandAst::RmPatch(_) | CommandAst::FixturePlacement(_) => PATCH,
        CommandAst::Park(_)
        | CommandAst::Channel(_)
        | CommandAst::Selection(_)
        | CommandAst::Attribute(_)
        | CommandAst::ActiveSelectionAttribute(_) => NONE,
    }))
}

/// Returns whether commands on objects of this type change the patch.
fn is_patch_object(object_type: &ObjectTypeAst) -> bool {
    matches!(
        object_type,
        ObjectTypeAst::Fixture | ObjectTypeAst::Parameter
    )
}

/// Lists what the command line accepts at the end of `text`, as the command input suggests it.
pub fn completions(text: &str) -> Vec<Value> {
    complete_command(text, text.len())
        .candidates
        .into_iter()
        .map(|candidate| {
            let mut entry = json!({ "insert": candidate.insert_text });
            if candidate.label != candidate.insert_text {
                entry["label"] = json!(candidate.label);
            }
            if let Some(detail) = candidate.detail.filter(|detail| detail != "Expected token") {
                entry["detail"] = json!(detail);
            }
            entry
        })
        .collect()
}

/// Builds the command line that sets attribute values on fixtures.
///
/// `fixtures` takes command line fixture syntax, such as `1`, `1>4` or `1.2`. Values are
/// percentages, and an `intensity` value is written as the plain `@` form.
pub fn set_attribute_command(
    fixtures: &str,
    values: &BTreeMap<String, f64>,
) -> Result<String, String> {
    if values.is_empty() {
        return Err("Give at least one attribute value".into());
    }
    let fixtures = fixtures.trim();
    if fixtures.is_empty() {
        return Err("Name the fixtures, such as 1 or 1>4".into());
    }
    let is_intensity = |attribute: &str| {
        attribute.eq_ignore_ascii_case("intensity") || attribute.eq_ignore_ascii_case("dimmer")
    };
    let mut intensity = values
        .iter()
        .filter(|(attribute, _)| is_intensity(attribute.trim()));
    let mut command = format!("fixture {fixtures}");
    if let Some((_, value)) = intensity.next() {
        if intensity.next().is_some() {
            return Err("Give intensity or dimmer, not both".into());
        }
        command.push_str(&format!(" @ {}", format_number(*value)));
    }
    for (attribute, value) in values {
        let attribute = attribute.trim();
        if attribute.is_empty() || attribute.contains(char::is_whitespace) {
            return Err(format!("`{attribute}` is not an attribute name"));
        }
        if !is_intensity(attribute) {
            command.push_str(&format!(" {attribute} @ {}", format_number(*value)));
        }
    }
    Ok(command)
}

/// How storing a cue treats programming already in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum StoreMode {
    /// Replace the cue's programming with the programmer's.
    Replace,
    /// Add the programmer's values, overwriting matching attributes.
    Merge,
    /// Update attributes the cue already has, without adding new ones.
    Update,
    /// Remove the programmer's attributes from the cue.
    Remove,
}

/// Builds the command line that stores the programmer into a cue.
pub fn record_cue_command(cue: &str, mode: Option<StoreMode>) -> Result<String, String> {
    let cue = cue.trim();
    if cue.is_empty() || cue.contains(char::is_whitespace) {
        return Err("Name the cue as sequence.cue, such as 1.2".into());
    }
    let flag = match mode {
        None | Some(StoreMode::Replace) => "",
        Some(StoreMode::Merge) => " /merge",
        Some(StoreMode::Update) => " /update",
        Some(StoreMode::Remove) => " /remove",
    };
    Ok(format!("store cue {cue}{flag}"))
}

/// Writes a number without a trailing `.0`, as an operator would type it.
fn format_number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        value.to_string()
    }
}

/// One fixture element's values in the programmer.
#[derive(Debug, Serialize, PartialEq)]
pub struct ProgrammerRow {
    /// Fixture number, with the element as `fixture.element` for multi-element fixtures.
    /// Values set on a whole multi-element fixture apply to its first element, so they show
    /// as `fixture.1`, as the Programmer panel shows them.
    pub fixture: String,
    /// Attribute values as the command line writes them, by attribute name.
    pub values: BTreeMap<String, String>,
    /// Blueprints that supplied values, by attribute name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub blueprints: BTreeMap<String, String>,
}

/// The programmer as agents read it: the selection in order and the values it holds.
#[derive(Debug, Serialize, PartialEq)]
pub struct ProgrammerView {
    /// Selected fixtures in selection order, as `fixture` or `fixture.element`.
    pub selection: Vec<String>,
    /// Values per fixture element, ordered by fixture number.
    pub values: Vec<ProgrammerRow>,
}

/// Reads the programmer's selection and values.
pub fn programmer(world: &mut World) -> Result<ProgrammerView, String> {
    let mut state: SystemState<SpatialSelectionResolver> = SystemState::new(world);
    let resolver = state
        .get(world)
        .map_err(|error| format!("Selections are unavailable: {error}"))?;
    let programmer = world
        .get_resource::<Programmer>()
        .ok_or("The programmer is unavailable")?;
    let fixtures = world
        .get_resource::<FixtureDataProviderExt>()
        .ok_or("The patch is unavailable")?;
    let number = |uid: Uuid| fixtures.inner.get(uid).ok().map(|f| f.identifiers.id);
    let element_count = |uid: Uuid| {
        fixtures
            .inner
            .get(uid)
            .map(|fixture| fixture.elements.len())
            .unwrap_or(1)
    };
    let address = |uid: Uuid, element: usize| {
        let number = number(uid)?;
        Some(if element_count(uid) > 1 {
            format!("{number}.{}", element + 1)
        } else {
            number.to_string()
        })
    };

    let selected = resolver
        .resolve(&programmer.active_spatial_selection())
        .into_value();
    let mut picks: Vec<SelectedFixture> = Vec::new();
    for fixture in selected.canonical_fixtures() {
        let Some(number) = number(fixture.fixture_uid) else {
            continue;
        };
        match picks.last_mut() {
            Some(last) if last.number == number => match fixture.index {
                Some(index) => last.elements.push(index),
                None => last.whole = true,
            },
            _ => picks.push(SelectedFixture {
                number,
                whole: fixture.index.is_none(),
                elements: fixture.index.into_iter().collect(),
                element_count: element_count(fixture.fixture_uid),
            }),
        }
    }
    let selection = compact_selection(&picks);

    let blueprints = world.get_resource::<DataProvider<Blueprint>>();
    let mut values: Vec<(u32, usize, ProgrammerRow)> =
        programmer_values(programmer, &resolver, fixtures, blueprints)
            .into_iter()
            .flat_map(|(uid, elements)| {
                elements
                    .into_iter()
                    .filter_map(move |(element, (parameters, sources))| {
                        Some((uid, element, parameters, sources))
                    })
            })
            .filter_map(|(uid, element, parameters, sources)| {
                if parameters.is_empty() {
                    return None;
                }
                Some((
                    number(uid)?,
                    element,
                    ProgrammerRow {
                        fixture: address(uid, element)?,
                        values: parameters
                            .iter()
                            .map(|(attribute, value)| (attribute.to_string(), describe(value)))
                            .collect(),
                        blueprints: sources
                            .iter()
                            .map(|(attribute, source)| {
                                (
                                    attribute.to_string(),
                                    format!("{} {}", source.blueprint_id, source.blueprint_label),
                                )
                            })
                            .collect(),
                    },
                ))
            })
            .collect();
    values.sort_by_key(|(number, element, _)| (*number, *element));
    Ok(ProgrammerView {
        selection,
        values: values.into_iter().map(|(_, _, row)| row).collect(),
    })
}

/// One fixture in a selection, with the 1-based elements picked in order.
struct SelectedFixture {
    /// Fixture number.
    number: u32,
    /// Whether the selection names the fixture as a whole.
    whole: bool,
    /// Elements picked one by one, in selection order.
    elements: Vec<u32>,
    /// How many elements the fixture has.
    element_count: usize,
}

impl SelectedFixture {
    /// Returns whether the selection covers the whole fixture in element order.
    fn is_whole(&self) -> bool {
        self.whole
            || self
                .elements
                .iter()
                .copied()
                .eq(1..=self.element_count as u32)
    }
}

/// Writes a selection in command line syntax, in selection order: whole fixtures with
/// consecutive numbers become ranges such as `310>313`, and partial fixtures list their
/// elements, such as `314.2`.
fn compact_selection(picks: &[SelectedFixture]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut run: Option<(u32, u32)> = None;
    let flush = |run: &mut Option<(u32, u32)>, out: &mut Vec<String>| {
        if let Some((first, last)) = run.take() {
            out.push(if first == last {
                first.to_string()
            } else {
                format!("{first}>{last}")
            });
        }
    };
    for pick in picks {
        if pick.is_whole() {
            run = match run {
                Some((first, last)) if pick.number == last + 1 => Some((first, pick.number)),
                _ => {
                    flush(&mut run, &mut out);
                    Some((pick.number, pick.number))
                }
            };
        } else {
            flush(&mut run, &mut out);
            out.extend(
                pick.elements
                    .iter()
                    .map(|element| format!("{}.{element}", pick.number)),
            );
        }
    }
    flush(&mut run, &mut out);
    out
}

/// Writes a programmer value the way the command line shows it.
fn describe(value: &ValueSource) -> String {
    match value {
        ValueSource::Inline(value) => value.to_string(),
        ValueSource::Fanned { values } => values
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" > "),
        ValueSource::Release => "release".into(),
        ValueSource::HoldPosition => "hold position".into(),
    }
}

/// Lists stored groups by number with their names and how many fixtures each selects.
pub fn groups(world: &mut World) -> Vec<Value> {
    let mut state: SystemState<SpatialSelectionResolver> = SystemState::new(world);
    let Ok(resolver) = state.get(world) else {
        return Vec::new();
    };
    let Some(provider) = world.get_resource::<DataProvider<Group>>() else {
        return Vec::new();
    };
    let mut groups: Vec<(u32, Value)> = provider
        .iter()
        .map(|entry| {
            let group = entry.value();
            let identifiers = group.identifiers();
            let fixtures = resolver
                .resolve(&group.selection)
                .into_value()
                .canonical_fixtures()
                .iter()
                .map(|fixture| fixture.fixture_uid)
                .collect::<std::collections::HashSet<_>>()
                .len();
            let mut row = json!({
                "number": identifiers.id,
                "name": identifiers.label,
                "fixtures": fixtures,
            });
            if !group.description.is_empty() {
                row["description"] = json!(group.description);
            }
            (identifiers.id, row)
        })
        .collect();
    groups.sort_by_key(|(number, _)| *number);
    groups.into_iter().map(|(_, row)| row).collect()
}

/// Lists Blueprints by number with their names and the attributes they hold.
pub fn blueprints(world: &World) -> Vec<Value> {
    let Some(provider) = world.get_resource::<DataProvider<Blueprint>>() else {
        return Vec::new();
    };
    let mut blueprints: Vec<(u32, Value)> = provider
        .iter()
        .map(|entry| {
            let blueprint = entry.value();
            let identifiers = blueprint.identifiers();
            let mut attributes: Vec<String> =
                blueprint.values.keys().map(ToString::to_string).collect();
            attributes.sort();
            (
                identifiers.id,
                json!({
                    "number": identifiers.id,
                    "name": identifiers.label,
                    "attributes": attributes,
                }),
            )
        })
        .collect();
    blueprints.sort_by_key(|(number, _)| *number);
    blueprints.into_iter().map(|(_, row)| row).collect()
}

/// Reads console DMX values on one universe from `start` for `count` channels, leaving out
/// channels at zero.
pub fn output(world: &World, universe: u16, start: u16, count: u16) -> Result<Value, String> {
    let universes = world
        .get_resource::<ConsoleDmxUniverses>()
        .ok_or("DMX output is unavailable")?;
    if !universes.has_universe(universe) {
        return Err(format!(
            "The desk has no output on console universe {universe}"
        ));
    }
    if !(1..=512).contains(&start) {
        return Err("start must be a DMX address from 1 to 512".into());
    }
    let end = start.saturating_add(count.max(1) - 1).min(512);
    let channels: BTreeMap<u16, u8> = (start..=end)
        .filter_map(|address| {
            let value = universes.get_value(universe, address)?;
            (value > 0).then_some((address, value))
        })
        .collect();
    Ok(json!({
        "universe": universe,
        "range": [start, end],
        "channels": channels,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies programming needs the program scope, playback and patch statements add theirs,
    /// and statements that act on the app are refused.
    #[test]
    fn classifies_command_scopes() {
        let macros = |number: u32| match number {
            3 => Some(("fixture 1 @ 100".to_string(), String::new())),
            4 => Some(("macro 3 start".to_string(), "save".to_string())),
            5 => Some(("macro 5 start".to_string(), String::new())),
            _ => None,
        };
        let scopes = |text: &str| command_scopes(text, &macros);
        assert_eq!(scopes("fixture 1>4 @ 100").unwrap(), [AgentScope::Program]);
        assert_eq!(
            scopes("fixture 1 @ 50; clip 1 go").unwrap(),
            [AgentScope::Control, AgentScope::Program]
        );
        assert_eq!(
            scopes("flow 1 go").unwrap(),
            [AgentScope::Control, AgentScope::Program]
        );
        assert_eq!(
            scopes("macro 3 start").unwrap(),
            [AgentScope::Control, AgentScope::Program, AgentScope::Patch]
        );
        assert!(
            scopes("macro 4 start")
                .unwrap_err()
                .contains("acts on the app")
        );
        assert!(scopes("macro 5 start").unwrap_err().contains("deep"));
        assert_eq!(
            scopes("macro 3 stop").unwrap(),
            [AgentScope::Control, AgentScope::Program, AgentScope::Patch],
            "stopping runs the release commands, so it needs what starting needs"
        );
        assert!(
            scopes("macro 4 stop")
                .unwrap_err()
                .contains("acts on the app")
        );
        assert!(scopes("save").unwrap_err().contains("acts on the app"));
        assert!(scopes("undo").unwrap_err().contains("undo and redo tools"));
        assert!(scopes("fixture @@").unwrap_err().contains("does not parse"));
        assert!(scopes("  ").is_err());
    }

    /// Verifies selections collapse whole fixtures into ranges in order and keep partial
    /// fixtures as elements.
    #[test]
    fn compacts_selections() {
        let pick = |number, elements: Vec<u32>, element_count| SelectedFixture {
            number,
            whole: elements.is_empty(),
            elements,
            element_count,
        };
        let picks = [
            pick(310, (1..=4).collect(), 4),
            pick(311, vec![], 1),
            pick(312, vec![], 1),
            pick(314, vec![2, 1], 4),
            pick(5, vec![], 1),
        ];
        assert_eq!(
            compact_selection(&picks),
            ["310>312", "314.2", "314.1", "5"]
        );
    }

    /// Verifies structured programming builds the command line an operator would type.
    #[test]
    fn builds_programming_commands() {
        let values = BTreeMap::from([
            ("blue".to_string(), 10.0),
            ("intensity".to_string(), 100.0),
            ("red".to_string(), 12.5),
        ]);
        let command = set_attribute_command("1>4", &values).unwrap();
        assert_eq!(command, "fixture 1>4 @ 100 blue @ 10 red @ 12.5");
        assert_eq!(validate_command(&command).status, ParseStatus::Ok);
        let both = BTreeMap::from([("dimmer".to_string(), 1.0), ("intensity".to_string(), 1.0)]);
        assert!(set_attribute_command("1", &both).is_err());
        assert!(set_attribute_command("1", &BTreeMap::new()).is_err());
        assert_eq!(
            record_cue_command("1.2", Some(StoreMode::Merge)).unwrap(),
            "store cue 1.2 /merge"
        );
        assert_eq!(record_cue_command("1.2", None).unwrap(), "store cue 1.2");
        assert!(record_cue_command("1 2", None).is_err());
    }
}
