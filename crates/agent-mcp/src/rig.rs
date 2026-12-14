// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Rig setup for agents: finding fixture types, patching, repatching and removing fixtures,
//! and importing MVR rig files.
//!
//! Patch changes go through [`FixtureCommand::PatchRig`], which checks every fixture ID and
//! address before it changes anything, so a conflict leaves the show as it was and the
//! command's error names what is in the way.

use std::path::Path;

use bevy_ecs::prelude::World;
use nightfall_fixture_library::manager::FixtureLibraryManager;
use nightfall_fixtures::prelude::{DmxRange, Fixture, FixtureDataProviderExt};
use nightfall_fixtures::wire_layout::WireLayout;
use nightfall_fixtures::{FixtureCommand, PatchRoute, RigFixtureUpdate, RouteEndpoint};
use nightfall_mvr_import::prelude::{RigImportPreview, RigImportSessions};
use nightfall_mvr_import::rig::read_rig_file;
use serde_json::{Value, json};
use uuid::Uuid;

/// Most fixture types a search returns.
const SEARCH_LIMIT: usize = 25;

/// Channels in one DMX universe.
const UNIVERSE_SIZE: u16 = 512;

/// Lists library fixture types whose make or model contain every word of `query`.
pub fn search_fixture_types(world: &World, query: &str) -> Result<Value, String> {
    let library = world
        .get_resource::<FixtureLibraryManager>()
        .ok_or("The fixture library is unavailable")?;
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut profiles: Vec<_> = library
        .list_fixtures()
        .into_iter()
        .filter(|profile| {
            let text = format!("{} {}", profile.make, profile.model).to_lowercase();
            words.iter().all(|word| text.contains(word))
        })
        .collect();
    profiles.sort_by(|a, b| (&a.make, &a.model).cmp(&(&b.make, &b.model)));
    profiles.dedup_by(|a, b| a.make == b.make && a.model == b.model);
    let mut matches: Vec<Value> = profiles
        .into_iter()
        .map(|profile| {
            json!({
                "make": profile.make,
                "model": profile.model,
                "modes": profile.mode_names(),
            })
        })
        .collect();
    let total = matches.len();
    matches.truncate(SEARCH_LIMIT);
    let mut result = json!({ "fixture_types": matches });
    if total > SEARCH_LIMIT {
        result["more"] = json!(format!(
            "{} more match. Narrow the search.",
            total - SEARCH_LIMIT
        ));
    }
    Ok(result)
}

/// Returns how many DMX channels a fixture's first break uses.
pub fn footprint(fixture: &Fixture) -> u16 {
    WireLayout::for_break(
        fixture
            .elements
            .iter()
            .flat_map(|element| element.parameters.iter().map(|metadata| ((), metadata))),
        1,
    )
    .footprint()
}

/// Refuses fixtures wired over more than one DMX break, which these tools patch only at one
/// address. The patch panel and MVR import handle them.
fn require_one_break(fixture: &Fixture) -> Result<(), String> {
    let mut breaks: Vec<u16> = fixture
        .elements
        .iter()
        .flat_map(|element| element.parameters.iter())
        .filter_map(|metadata| metadata.dmx_break())
        .collect();
    breaks.sort_unstable();
    breaks.dedup();
    if breaks.len() > 1 {
        return Err(format!(
            "Fixture {} is wired over {} DMX breaks, which these tools cannot patch. Use the patch panel or an MVR file.",
            fixture.identifiers.id,
            breaks.len()
        ));
    }
    Ok(())
}

/// Where to patch new fixtures: the first one's console universe and address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatchStart {
    /// Console universe of the first fixture.
    pub universe: u16,
    /// DMX address of the first fixture.
    pub address: u16,
}

/// Lays out `count` fixtures of `footprint` channels one after another from `start`, moving
/// to the next universe when a fixture would run past its last channel. Fails when the first
/// fixture does not fit at its address, or the fixtures run past the last universe.
pub fn layout(start: PatchStart, footprint: u16, count: u32) -> Result<Vec<PatchStart>, String> {
    let footprint = footprint.clamp(1, UNIVERSE_SIZE);
    if u32::from(start.address) + u32::from(footprint) - 1 > u32::from(UNIVERSE_SIZE) {
        return Err(format!(
            "A {footprint}-channel fixture does not fit at address {}: the last address it fits at is {}",
            start.address,
            UNIVERSE_SIZE - footprint + 1
        ));
    }
    let mut next = start;
    (0..count)
        .map(|_| {
            if u32::from(next.address) + u32::from(footprint) - 1 > u32::from(UNIVERSE_SIZE) {
                next.universe = next
                    .universe
                    .checked_add(1)
                    .ok_or("The fixtures run past the last universe")?;
                next.address = 1;
            }
            let placed = next;
            next.address += footprint;
            Ok(placed)
        })
        .collect()
}

/// Returns the route patching a whole fixture's first break at a console address.
fn console_route(number: u32, at: PatchStart) -> PatchRoute {
    PatchRoute {
        source: RouteEndpoint::Fixture {
            ids: vec![number],
            element: None,
            param: None,
        },
        target: RouteEndpoint::Console {
            universe: Some(DmxRange::single(at.universe)),
            address: Some(at.address),
        },
    }
}

/// What patching new fixtures asks for.
pub struct NewFixtures<'a> {
    /// Manufacturer, as the library names it.
    pub make: &'a str,
    /// Model, as the library names it.
    pub model: &'a str,
    /// DMX mode.
    pub mode: &'a str,
    /// How many fixtures to add.
    pub count: u32,
    /// Fixture number of the first; the rest follow on.
    pub first_number: u32,
    /// Where to patch the first fixture, or `None` to add them unpatched.
    pub start: Option<PatchStart>,
    /// Label for the fixtures, numbered when there are several.
    pub label: Option<&'a str>,
}

/// New fixtures ready to add, with where each one goes.
pub struct PlannedPatch {
    /// The change that adds and patches them.
    pub command: FixtureCommand,
    /// Each fixture's number, footprint and address, for the agent.
    pub described: Vec<Value>,
    /// Each fixture's UID and number, to name them in errors.
    pub numbers: Vec<(Uuid, u32)>,
}

/// Builds the command that adds and patches new library fixtures, and describes where each
/// one goes.
pub fn patch_new_fixtures(world: &World, request: &NewFixtures) -> Result<PlannedPatch, String> {
    if request.count == 0 || request.count > 512 {
        return Err("count must be from 1 to 512".into());
    }
    if let Some(start) = request.start
        && !(1..=UNIVERSE_SIZE).contains(&start.address)
    {
        return Err("address must be from 1 to 512".into());
    }
    let library = world
        .get_resource::<FixtureLibraryManager>()
        .ok_or("The fixture library is unavailable")?;
    let mut fixtures = Vec::with_capacity(request.count as usize);
    for index in 0..request.count {
        let number = request
            .first_number
            .checked_add(index)
            .ok_or("Fixture numbers run out of range")?;
        let (mut fixture, _geometry) = library
            .create_fixture(request.make, request.model, request.mode, number)
            .map_err(|error| {
                format!(
                    "Could not build {} {} in mode {}: {error}. Use search_fixture_types for exact names.",
                    request.make, request.model, request.mode
                )
            })?;
        if let Some(label) = request.label {
            fixture.identifiers.label = if request.count > 1 {
                format!("{label} {}", index + 1)
            } else {
                label.to_string()
            };
        }
        fixtures.push(fixture);
    }
    if let Some(first) = fixtures.first() {
        require_one_break(first)?;
    }
    let footprint = fixtures.first().map(footprint).unwrap_or(1);
    let placements = request
        .start
        .map(|start| layout(start, footprint, request.count))
        .transpose()?
        .unwrap_or_default();
    let routes: Vec<PatchRoute> = fixtures
        .iter()
        .zip(&placements)
        .map(|(fixture, at)| console_route(fixture.identifiers.id, *at))
        .collect();
    let described = fixtures
        .iter()
        .enumerate()
        .map(|(index, fixture)| {
            let mut row = json!({
                "number": fixture.identifiers.id,
                "channels": footprint,
            });
            if let Some(at) = placements.get(index) {
                row["universe"] = json!(at.universe);
                row["address"] = json!(at.address);
            }
            row
        })
        .collect();
    let new = fixtures
        .iter()
        .map(|fixture| (fixture.identifiers.uid, fixture.identifiers.id))
        .collect();
    Ok(PlannedPatch {
        command: FixtureCommand::PatchRig {
            add: fixtures,
            update: Vec::new(),
            routes,
            remove: Vec::new(),
        },
        described,
        numbers: new,
    })
}

/// Finds a fixture's UID by number.
fn fixture_uid(world: &World, number: u32) -> Result<Uuid, String> {
    world
        .get_resource::<FixtureDataProviderExt>()
        .ok_or("The patch is unavailable")?
        .inner
        .iter()
        .find(|entry| entry.value().identifiers.id == number)
        .map(|entry| *entry.key())
        .ok_or_else(|| format!("Fixture {number} does not exist"))
}

/// Builds the command that repatches fixtures to new console addresses as one change.
pub fn repatch_fixtures(
    world: &World,
    moves: &[(u32, PatchStart)],
) -> Result<FixtureCommand, String> {
    if moves.is_empty() {
        return Err("Give at least one fixture to move".into());
    }
    let mut update = Vec::with_capacity(moves.len());
    let mut routes = Vec::with_capacity(moves.len());
    for (number, at) in moves {
        if !(1..=UNIVERSE_SIZE).contains(&at.address) {
            return Err(format!("Fixture {number}: address must be from 1 to 512"));
        }
        let uid = fixture_uid(world, *number)?;
        if let Some(fixture) = world
            .get_resource::<FixtureDataProviderExt>()
            .and_then(|fixtures| fixtures.inner.get(uid).ok())
        {
            require_one_break(&fixture)?;
        }
        update.push(RigFixtureUpdate {
            uid,
            label: None,
            placement: None,
            repatch: true,
        });
        routes.push(console_route(*number, *at));
    }
    Ok(FixtureCommand::PatchRig {
        add: Vec::new(),
        update,
        routes,
        remove: Vec::new(),
    })
}

/// Builds the command that removes fixtures and their patch from the show as one change.
pub fn remove_fixtures(world: &World, numbers: &[u32]) -> Result<FixtureCommand, String> {
    if numbers.is_empty() {
        return Err("Give at least one fixture to remove".into());
    }
    let remove = numbers
        .iter()
        .map(|number| fixture_uid(world, *number))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(FixtureCommand::PatchRig {
        add: Vec::new(),
        update: Vec::new(),
        routes: Vec::new(),
        remove,
    })
}

/// Rewrites fixture UIDs in a desk error as fixture numbers, which is how agents and operators
/// name fixtures. `extra` names fixtures the failed change would have added.
pub fn name_fixtures(world: &World, message: &str, extra: &[(Uuid, u32)]) -> String {
    let fixtures = world.get_resource::<FixtureDataProviderExt>();
    let number = |uid: Uuid| {
        extra
            .iter()
            .find(|(candidate, _)| *candidate == uid)
            .map(|(_, number)| *number)
            .or_else(|| {
                fixtures.and_then(|fixtures| fixtures.inner.get(uid).ok().map(|f| f.identifiers.id))
            })
    };
    let mut named = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(start) = rest.find(|c: char| c.is_ascii_hexdigit()) {
        named.push_str(&rest[..start]);
        rest = &rest[start..];
        let candidate = rest.get(..36).and_then(|text| Uuid::parse_str(text).ok());
        match candidate.and_then(number) {
            Some(number) => {
                let already_named = ["fixture ", "fixtures ", "and "]
                    .iter()
                    .any(|prefix| named.to_ascii_lowercase().ends_with(prefix));
                if already_named {
                    named.push_str(&number.to_string());
                } else {
                    named.push_str(&format!("fixture {number}"));
                }
                rest = &rest[36..];
            }
            None => {
                let skip = rest
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                    .unwrap_or(rest.len())
                    .max(1);
                named.push_str(&rest[..skip]);
                rest = &rest[skip..];
            }
        }
    }
    named.push_str(rest);
    named
}

/// Reads an MVR file from this computer into an import session.
///
/// Only files ending in `.mvr` are read, so an agent cannot point the desk at other files.
pub fn read_rig(path: &Path, sessions: &RigImportSessions) -> Result<Uuid, String> {
    let is_mvr = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mvr"));
    if !is_mvr {
        return Err("Give the path of an .mvr file".into());
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("rig.mvr");
    let rig = read_rig_file(path, file_name)
        .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
    Ok(sessions.insert(rig))
}

/// Summarizes an import preview for agents: counts, fixture types and how they resolve,
/// groups, fixtures the file no longer has, and warnings. Fixture rows are left out; their
/// number is in the counts.
pub fn summarize_preview(preview: &RigImportPreview) -> Value {
    let fixture_types: Vec<Value> = preview
        .fixture_types
        .iter()
        .map(|fixture_type| {
            json!({
                "spec": fixture_type.spec,
                "make": fixture_type.make,
                "model": fixture_type.model,
                "status": fixture_type.status,
                "fixtures": fixture_type.fixture_count,
            })
        })
        .collect();
    let groups: Vec<Value> = preview
        .groups
        .iter()
        .map(|group| {
            json!({
                "number": group.group_id,
                "name": group.name,
                "fixtures": group.fixture_count,
                "existing": group.existing,
            })
        })
        .collect();
    json!({
        "session": preview.session.simple().to_string(),
        "file": preview.file_name,
        "fixtures_in_file": preview.fixtures.len(),
        "new_fixtures": preview.new_fixtures,
        "updated_fixtures": preview.updated_fixtures,
        "fixture_types": fixture_types,
        "groups": groups,
        "scenery_changes": preview.scenery_changes,
        "no_longer_in_file": preview.dropped,
        "removed": preview.removed,
        "warnings": preview.warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies fixtures pack one after another and wrap to the next universe whole.
    #[test]
    fn lays_out_fixtures_across_universes() {
        let start = PatchStart {
            universe: 1,
            address: 500,
        };
        assert_eq!(
            layout(start, 8, 3).unwrap(),
            [
                PatchStart {
                    universe: 1,
                    address: 500
                },
                PatchStart {
                    universe: 2,
                    address: 1
                },
                PatchStart {
                    universe: 2,
                    address: 9
                },
            ]
        );
    }

    /// Verifies a first fixture that does not fit, or fixtures that run past the last
    /// universe, are refused instead of wrapping.
    #[test]
    fn refuses_layouts_that_do_not_fit() {
        let late = PatchStart {
            universe: 1,
            address: 510,
        };
        assert!(
            layout(late, 16, 1)
                .unwrap_err()
                .contains("last address it fits at is 497")
        );
        let last = PatchStart {
            universe: u16::MAX,
            address: 505,
        };
        assert!(layout(last, 8, 2).unwrap_err().contains("last universe"));
    }

    /// Verifies UIDs in desk errors become fixture numbers, and other text is kept.
    #[test]
    fn names_fixtures_in_errors() {
        let world = World::new();
        let uid = Uuid::new_v4();
        let message = format!(
            "overlap at universe 10 address 1 (fixtures {} and {uid})",
            Uuid::new_v4().hyphenated()
        );
        let named = name_fixtures(&world, &message, &[(uid, 903)]);
        assert!(named.ends_with("and 903)"), "{named}");
        let lone = name_fixtures(&world, &format!("{uid} is in the way"), &[(uid, 903)]);
        assert_eq!(lone, "fixture 903 is in the way");
        let leading = name_fixtures(&world, &format!("Fixture {uid} is shared"), &[(uid, 903)]);
        assert_eq!(leading, "Fixture 903 is shared");
        assert!(named.starts_with("overlap at universe 10 address 1 (fixtures "));
    }

    /// Verifies only MVR files are read.
    #[test]
    fn reads_only_mvr_files() {
        let sessions = RigImportSessions::default();
        let refused = read_rig(Path::new("/etc/passwd"), &sessions).unwrap_err();
        assert!(refused.contains(".mvr"));
        let missing = read_rig(Path::new("/nonexistent/rig.mvr"), &sessions).unwrap_err();
        assert!(missing.contains("Could not read"));
    }
}
