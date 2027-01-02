// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Portable showfile serialization and runtime materialization.
//!
//! Storage adapters own where bytes come from. This crate owns the versioned JSON
//! contract, deterministic domain application, and world snapshots.

#![warn(missing_docs)]

mod apply;
mod ast_conv;
mod command;
mod contributors;
mod migrations;
mod selection_refs;
pub mod settings;
mod snapshot;
mod world;

pub use apply::{
    ShowfileApplyState, ShowfileLoadDomain, ShowfileLoadPhase, apply_showfile_snapshot,
    apply_showfile_snapshot_to_world, initialize_showfile_resources, ordered_showfile_load_domains,
};
/// Current schema version written into newly saved showfile metadata.
pub const CURRENT_SHOWFILE_VERSION: u32 = 38;
pub use ast_conv::ShowfileAstConverter;
pub use command::{
    DeletedShowfileRestore, LibrarySelection, NewShowfileOptions, ShowfileCommand,
    ShowfileImportOptions, ShowfileImportPolicy, ShowfileRepair, ShowfileRevisionSelection,
    reject_disk_storage_commands,
};
pub use selection_refs::stabilize_showfile_group_refs;
pub use settings::{
    DEFAULT_SHOWFILE_BACKUP_RETENTION, ShowfileSettings, ShowfileSettingsCommand,
    apply_showfile_settings_command,
};

/// Registers the showfile requests and the [`ShowfileSettings`] section, in every host.
///
/// Hosts that store shows on disk answer [`ShowfileCommand`]s themselves. Without disk storage
/// this plugin fails them, so the caller is never left waiting.
pub struct ShowfilePlugin;

impl bevy_app::Plugin for ShowfilePlugin {
    /// Registers [`ShowfileCommand`] and its words, the disk storage guard, and the settings
    /// section with the handler for [`ShowfileSettingsCommand`].
    fn build(&self, app: &mut bevy_app::App) {
        use bevy_ecs::prelude::*;
        use nightfall_engine::prelude::*;

        register_client_command::<ShowfileCommand>(app, Undo::Skipped);
        nightfall_engine::protocol::dispatch_ast::register_converter::<ShowfileAstConverter>();
        app.add_systems(
            ApplyCommands,
            reject_disk_storage_commands
                .run_if(not(disk_storage_available))
                .in_set(EventHandling),
        );
        app.register_settings_section(ShowfileSettings::SECTION);
        app.add_settings_command(apply_showfile_settings_command);
    }
}
pub use snapshot::{
    RoutesSnapshot, SavedFixtureGeometry, ShowfileMetadata, ShowfileSnapshot,
    current_showfile_metadata, validate_showfile_asset_versions,
};
pub use world::{ShowfileSaveState, snapshot_from_save_state, snapshot_from_world};

/// Parse a showfile, upgrading one written by an older supported schema to the current one.
///
/// Current-version showfiles are deserialized without transforming their persisted data.
pub fn parse_showfile_snapshot_json(json: &str, source: &str) -> Result<ShowfileSnapshot, String> {
    /// Schema version of a showfile, under the name schemas before 38 or later ones gave it.
    #[derive(serde::Deserialize)]
    struct SchemaVersion {
        #[serde(default, alias = "showfileVersion")]
        showfile_version: u32,
    }

    /// The part of a showfile that says how to read the rest.
    #[derive(serde::Deserialize)]
    struct VersionedShowfile {
        metadata: SchemaVersion,
    }

    let header: VersionedShowfile =
        serde_json::from_str(json).map_err(|error| showfile_parse_error(source, &error))?;
    let version = header.metadata.showfile_version;
    if !(migrations::OLDEST_MIGRATABLE_SHOWFILE_VERSION..=CURRENT_SHOWFILE_VERSION)
        .contains(&version)
    {
        return Err(format!(
            "unsupported showfile version {version} in {source}; this nightfall build requires version {CURRENT_SHOWFILE_VERSION}"
        ));
    }
    if version == CURRENT_SHOWFILE_VERSION {
        return serde_json::from_str(json).map_err(|error| showfile_parse_error(source, &error));
    }

    let mut showfile: serde_json::Value =
        serde_json::from_str(json).map_err(|error| showfile_parse_error(source, &error))?;
    migrations::migrate_showfile_json(&mut showfile, version)
        .map_err(|error| showfile_parse_error(source, &error))?;
    tracing::info!(
        filename = source,
        from = version,
        to = CURRENT_SHOWFILE_VERSION,
        "Migrated showfile schema"
    );
    serde_json::from_value(showfile).map_err(|error| showfile_parse_error(source, &error))
}

/// Serialize a canonical showfile snapshot as stable, human-readable JSON.
pub fn serialize_showfile_snapshot_json(snapshot: &ShowfileSnapshot) -> Result<String, String> {
    serde_json::to_string_pretty(snapshot)
        .map_err(|error| format!("failed to serialize showfile json: {error}"))
}

/// Validate showfile JSON against the supported version and runtime schema.
pub fn validate_showfile_snapshot_json(json: &str, source: &str) -> Result<(), String> {
    parse_showfile_snapshot_json(json, source).map(|_| ())
}

/// Build one consistent parse error for every showfile storage adapter.
fn showfile_parse_error(source: &str, error: &dyn std::fmt::Display) -> String {
    tracing::error!(filename = source, %error, "Failed to parse showfile");
    format!("failed to parse showfile {source}: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verify current snapshots retain their data through the public JSON boundary.
    #[test]
    fn current_showfile_round_trips() {
        let mut snapshot = contributors::collect_save_contributions(&[]);
        assert_eq!(snapshot.metadata.showfile_version, CURRENT_SHOWFILE_VERSION);
        snapshot.metadata.last_saved_unix_sec = 123;
        let json = serialize_showfile_snapshot_json(&snapshot).expect("serialize snapshot");
        let parsed = parse_showfile_snapshot_json(&json, "current").expect("parse snapshot");
        assert_eq!(serialize_showfile_snapshot_json(&parsed).unwrap(), json);
    }

    /// Verifies a save records each fixture type's library geometry once, without the archive
    /// location, and that opening the show restores it as the show's own geometry.
    #[test]
    fn fixture_geometry_is_saved_once_per_type_and_restored() {
        use bevy_ecs::prelude::World;
        use nightfall_fixtures::prelude::*;

        /// Library stand-in that knows one geometry for every fixture.
        struct Library;
        impl GeometryProvider for Library {
            /// Returns a one-root geometry read from a machine-specific archive path.
            fn get_geometry(&self, _fixture: &Fixture) -> Option<FixtureGeometry> {
                Some(FixtureGeometry {
                    roots: vec![0],
                    gdtf_path: Some("/library/spot.gdtf".into()),
                    ..Default::default()
                })
            }
        }

        let mut world = World::new();
        initialize_showfile_resources(&mut world);
        world.insert_resource(GeometryProviderResource::new(Library));
        for id in [1, 2] {
            let fixture = Fixture {
                identifiers: nightfall::prelude::Identifiers {
                    id,
                    uid: uuid::Uuid::new_v4(),
                    label: String::new(),
                },
                make: "Acme".into(),
                model: "Spot".into(),
                mode: "Standard".into(),
                ..Default::default()
            };
            world
                .resource_mut::<FixtureDataProviderExt>()
                .inner
                .add(fixture)
                .unwrap();
        }

        let snapshot = snapshot_from_world(&mut world).unwrap();
        assert_eq!(snapshot.fixture_geometries.len(), 1);
        assert_eq!(snapshot.fixture_geometries[0].geometry.gdtf_path, None);

        let json = serialize_showfile_snapshot_json(&snapshot).unwrap();
        let parsed = parse_showfile_snapshot_json(&json, "geometry").unwrap();
        let mut opened = World::new();
        initialize_showfile_resources(&mut opened);
        apply_showfile_snapshot_to_world(&mut opened, parsed).unwrap();
        let key = FixtureTypeKey::of(&snapshot.fixtures[0]);
        assert_eq!(
            opened.resource::<ShowFixtureGeometries>().get(&key),
            Some(&snapshot.fixture_geometries[0].geometry)
        );
    }

    /// Preserve clip, master, and empty faders with their button modes through JSON, and replace
    /// a previous bank on load.
    #[test]
    fn faders_round_trip_and_replace_existing_bank() {
        use bevy_ecs::prelude::World;
        use nightfall_controls::prelude::{FaderAssignment, FaderButtonMode, FaderConfig, Faders};

        let mut world = World::new();
        initialize_showfile_resources(&mut world);
        let faders = Faders::from_configs(&[
            FaderConfig {
                assignment: Some(FaderAssignment::Clip(28)),
                button_mode: FaderButtonMode::Toggle,
            },
            FaderConfig {
                assignment: None,
                button_mode: FaderButtonMode::Release,
            },
            FaderConfig::assigned(FaderAssignment::Master(7)),
        ]);
        let expected = faders.fader_configs();
        world.insert_resource(faders);
        let snapshot = snapshot_from_world(&mut world).unwrap();
        let json = serialize_showfile_snapshot_json(&snapshot).unwrap();
        let parsed = parse_showfile_snapshot_json(&json, "faders").unwrap();
        world.insert_resource(Faders::from_configs(&[FaderConfig::assigned(
            FaderAssignment::Clip(99),
        )]));
        apply_showfile_snapshot_to_world(&mut world, parsed).unwrap();
        assert_eq!(world.resource::<Faders>().fader_configs(), expected);

        apply_showfile_snapshot_to_world(&mut world, ShowfileSnapshot::default()).unwrap();
        assert!(
            world
                .resource::<Faders>()
                .fader_configs()
                .iter()
                .all(|config| *config == FaderConfig::default())
        );
    }

    /// Reject schemas older than the oldest migratable one and future schemas before
    /// deserializing their data.
    #[test]
    fn unsupported_showfile_versions_are_rejected() {
        for version in (0..migrations::OLDEST_MIGRATABLE_SHOWFILE_VERSION)
            .chain([CURRENT_SHOWFILE_VERSION + 1])
        {
            let json = serde_json::json!({"metadata": {"showfileVersion": version}}).to_string();
            let error = parse_showfile_snapshot_json(&json, "unsupported").unwrap_err();
            assert!(
                error.contains(&format!("unsupported showfile version {version}")),
                "{error}"
            );
        }
    }

    /// Load a released schema 17 showfile whose output disabled rules no longer have a
    /// runtime type: the rules and the outputs they silenced are dropped on parse.
    #[test]
    fn schema_17_showfile_with_output_disabled_rules_loads() {
        let uid = "4ae7db64-12d9-4a7f-982e-268791b84766";
        let snapshot = contributors::collect_save_contributions(&[]);
        let mut showfile = migrations::legacy_showfile_json(&snapshot, 17);
        showfile["bindings"] = serde_json::json!({
            "input": [],
            "output": [{
                "source": {"type": "Fixture", "data": {"uids": [uid], "element": null, "param": null}},
                "target": {"type": "Console", "data": {"universe": null, "address": null}},
                "priority": 0,
                "clone": false
            }],
            "disabled": [{"type": "Output", "data": {
                "source": {"type": "Fixture", "data": {"uids": [uid], "element": null, "param": null}},
                "priority": 0,
                "clone": false
            }}]
        });

        let parsed = parse_showfile_snapshot_json(&showfile.to_string(), "schema-17").unwrap();

        assert_eq!(parsed.metadata.showfile_version, CURRENT_SHOWFILE_VERSION);
        assert!(parsed.routes.output.is_empty());
        assert!(parsed.routes.disabled.is_empty());
    }

    /// Load a schema 23 showfile whose cue instructions use the `cue_instruction` field: the
    /// values come back as the cue's assertion sets.
    #[test]
    fn schema_23_showfile_with_cue_instructions_loads() {
        let mut snapshot = contributors::collect_save_contributions(&[]);
        let mut assertions = nightfall_engine::prelude::AssertionSet::default();
        assertions.values.insert(
            nightfall_dmx::prelude::Attribute::Intensity,
            nightfall::prelude::ValueSource::Release,
        );
        snapshot.cues.push(nightfall_cues::prelude::Cue {
            instructions: vec![nightfall_engine::prelude::BoundAssertionSet {
                assertions: assertions.clone(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let mut showfile = migrations::legacy_showfile_json(&snapshot, 23);
        let instruction = showfile["cues"][0]["instructions"][0]
            .as_object_mut()
            .unwrap();
        let stored = instruction.remove("assertions").unwrap();
        instruction.insert("cue_instruction".to_string(), stored);

        let parsed = parse_showfile_snapshot_json(&showfile.to_string(), "schema-23").unwrap();

        assert_eq!(parsed.metadata.showfile_version, CURRENT_SHOWFILE_VERSION);
        assert_eq!(parsed.cues[0].instructions[0].assertions, assertions);
    }

    /// Load a schema 28 showfile whose parameters carry `use_grandmaster`: the flag comes back
    /// as `scaled_by_intensity_masters` with its value kept.
    #[test]
    fn schema_28_showfile_with_grandmaster_flag_loads() {
        let mut snapshot = contributors::collect_save_contributions(&[]);
        snapshot
            .fixtures
            .push(nightfall_fixtures::prelude::Fixture {
                elements: vec![nightfall_fixtures::prelude::FixtureElement {
                    parameters: vec![Default::default(), Default::default()],
                    ..Default::default()
                }],
                ..Default::default()
            });
        let mut showfile = migrations::legacy_showfile_json(&snapshot, 28);
        let parameters = showfile["fixtures"][0]["elements"][0]["parameters"]
            .as_array_mut()
            .unwrap();
        for (parameter, flag) in parameters.iter_mut().zip([true, false]) {
            let parameter = parameter.as_object_mut().unwrap();
            parameter.remove("scaled_by_intensity_masters").unwrap();
            parameter.insert("use_grandmaster".to_string(), flag.into());
        }

        let parsed = parse_showfile_snapshot_json(&showfile.to_string(), "schema-28").unwrap();

        let flags: Vec<bool> = parsed.fixtures[0].elements[0]
            .parameters
            .iter()
            .map(|parameter| parameter.scaled_by_intensity_masters)
            .collect();
        assert_eq!(flags, [true, false]);
    }

    /// A schema 24 show with flat desk settings and separate IO settings loads them as sections.
    #[test]
    fn schema_24_showfile_with_flat_settings_loads() {
        let snapshot = contributors::collect_save_contributions(&[]);
        let mut showfile = migrations::legacy_showfile_json(&snapshot, 24);
        showfile["settings"] = serde_json::json!({
            "programmer_auto_select": true,
            "showfile_backup_retention": 3
        });
        showfile["ioSettings"] = serde_json::json!({ "dmx_output_rate_hz": 30 });

        let parsed = parse_showfile_snapshot_json(&showfile.to_string(), "schema-24").unwrap();

        assert_eq!(parsed.settings["programming"]["auto_select"], true);
        assert_eq!(
            parsed
                .settings_section(&crate::ShowfileSettings::SECTION)
                .backup_retention,
            3
        );
        assert_eq!(parsed.settings["io"]["dmx_output_rate_hz"], 30);
    }

    /// A schema 25 show patched with the retired 308ch and 312ch strobe models loads them as
    /// the matching modes of the Strobe Matrix profile, with their saved elements intact.
    #[test]
    fn schema_25_showfile_with_retired_strobe_models_loads() {
        let mut snapshot = contributors::collect_save_contributions(&[]);
        for (id, mode) in [(1, "308ch"), (2, "312ch")] {
            let mut fixture = nightfall_builtin_fixtures::create_builtin_fixture(
                id,
                "Generic",
                "Strobe Matrix",
                mode,
            )
            .unwrap();
            fixture.model = format!("Strobe Matrix {mode}");
            fixture.mode = "Strobe".to_string();
            fixture.library_asset_etag = Some(format!("builtin:generic-strobe-matrix-{mode}:v1"));
            snapshot.fixtures.push(fixture);
        }
        let showfile = migrations::legacy_showfile_json(&snapshot, 25);

        let parsed = parse_showfile_snapshot_json(&showfile.to_string(), "schema-25").unwrap();

        let migrated = parsed
            .fixtures
            .iter()
            .map(|fixture| {
                (
                    fixture.model.as_str(),
                    fixture.mode.as_str(),
                    fixture.library_asset_etag.as_deref(),
                    fixture.elements.len(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            migrated,
            vec![
                (
                    "Strobe Matrix",
                    "308ch",
                    Some("builtin:generic-strobe-matrix:v1"),
                    115
                ),
                (
                    "Strobe Matrix",
                    "312ch",
                    Some("builtin:generic-strobe-matrix:v1"),
                    119
                ),
            ]
        );
        validate_showfile_asset_versions(&parsed).unwrap();
    }

    /// Reject absent and malformed schema metadata instead of assuming a legacy version.
    #[test]
    fn invalid_showfile_metadata_is_rejected() {
        for json in [
            "{}",
            r#"{"metadata": null}"#,
            r#"{"metadata": {}}"#,
            r#"{"metadata": {"showfileVersion": -1}}"#,
            r#"{"metadata": {"showfileVersion": "17"}}"#,
            r#"{"metadata": {"showfileVersion": 4294967296}}"#,
        ] {
            assert!(
                parse_showfile_snapshot_json(json, "invalid").is_err(),
                "{json}"
            );
        }
    }
}
