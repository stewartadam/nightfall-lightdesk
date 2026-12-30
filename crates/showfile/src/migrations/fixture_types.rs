// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Schema 34 → 35: each fixture type is saved once and patched fixtures refer to it.
//!
//! Schema 34 saved every patched fixture with its own full copy of its parsed profile.
//! Schema 35 saves `fixtures` as `{ types, patch }`: one entry per distinct type and, per
//! fixture, its identity, type index, placement, rig source and the offsets that are its own.
//! Built-in profile fixes that loading used to apply on every open are applied here once,
//! since a saved type is now never changed behind the show's back.

use nightfall_fixtures::prelude::{Fixture, FixturesByType};
use serde_json::Value;

use self::builtin_fixups::normalize_fixture_profile;
use super::legacy_layouts::LegacyLayout;
use super::snake_case_names::rename_fixture_fields;

mod builtin_fixups;

/// Replaces the `fixtures` array with the shared-type form, after applying the built-in
/// profile fixes loading used to apply and dropping the layouts schema 36 drops.
///
/// Fails when a stored fixture doesn't read as a schema 34 fixture, so a damaged show isn't
/// silently loaded without it.
pub(super) fn migrate_v34_to_v35(showfile: &mut Value) -> Result<(), String> {
    let Some(fixtures) = showfile.get_mut("fixtures") else {
        return Ok(());
    };
    let Value::Array(entries) = fixtures.take() else {
        return Err("fixtures must be an array in schema 34".to_string());
    };
    let mut parsed = Vec::with_capacity(entries.len());
    for mut entry in entries {
        let layout = LegacyLayout::take(&mut entry);
        rename_fixture_fields(&mut entry);
        let mut fixture: Fixture = serde_json::from_value(entry)
            .map_err(|error| format!("could not read a saved fixture: {error}"))?;
        normalize_fixture_profile(&mut fixture, layout);
        if let Some(layout) = layout {
            layout.write_wired_offsets(&mut fixture.elements);
        }
        parsed.push(fixture);
    }
    let stored = FixturesByType::from_fixtures(&parsed);
    tracing::info!(
        fixtures = stored.patch.len(),
        types = stored.types.len(),
        "Migrated patched fixtures to shared fixture types"
    );
    *fixtures = serde_json::to_value(stored).map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migrations::{demo_showfile, migrate_showfile_json};

    /// Checks that the packaged demo show, a real show saved by an older build, migrates to
    /// one type per distinct profile and loads back with every fixture.
    #[test]
    fn demo_show_stores_each_type_once() {
        let mut showfile = demo_showfile();
        let version = showfile["metadata"]["showfileVersion"].as_u64().unwrap() as u32;
        let fixtures = showfile["fixtures"].as_array().unwrap();
        let fixture_count = fixtures.len();
        let models: std::collections::BTreeSet<_> = fixtures
            .iter()
            .map(|fixture| (fixture["model"].to_string(), fixture["mode"].to_string()))
            .collect();

        migrate_showfile_json(&mut showfile, version).unwrap();

        let stored: FixturesByType = serde_json::from_value(showfile["fixtures"].clone()).unwrap();
        assert_eq!(stored.patch.len(), fixture_count);
        assert_eq!(stored.types.len(), models.len());
        assert_eq!(stored.into_fixtures().unwrap().len(), fixture_count);
    }

    /// Checks that the strobe bar and wash beam in the packaged demo show, which saved their
    /// wiring only as a layout name, keep the DMX slots that wiring gave them: the strobe bar's
    /// footprint starts at element 48 and ends at element 1, and the wash's beams run backwards.
    #[test]
    fn demo_show_keeps_hardware_wiring() {
        let mut showfile = demo_showfile();
        let version = showfile["metadata"]["showfileVersion"].as_u64().unwrap() as u32;
        migrate_showfile_json(&mut showfile, version).unwrap();
        let stored: FixturesByType = serde_json::from_value(showfile["fixtures"].clone()).unwrap();
        let fixtures = stored.into_fixtures().unwrap();
        let order = |model: &str| {
            fixtures
                .iter()
                .find(|fixture| fixture.model == model)
                .unwrap()
                .element_ids_in_dmx_order()
        };

        let strobe: Vec<u32> = (25..=48)
            .rev()
            .chain(49..=72)
            .chain((1..=24).rev())
            .collect();
        let wash: Vec<u32> = std::iter::once(1)
            .chain((2..=13).rev())
            .chain(14..=37)
            .collect();
        assert_eq!(order("RGB Strobe Bar 168ch"), strobe);
        assert_eq!(order("12-segment Rotating Wash Beam"), wash);
    }

    /// Checks that a show with no fixtures key migrates without inventing one.
    #[test]
    fn show_without_fixtures_is_unchanged() {
        let mut showfile = serde_json::json!({ "cues": [] });
        migrate_v34_to_v35(&mut showfile).unwrap();
        assert!(showfile.get("fixtures").is_none());
    }
}
