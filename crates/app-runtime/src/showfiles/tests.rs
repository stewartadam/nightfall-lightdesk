// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::collections::{BTreeMap, HashMap};

use bevy_app::App;
use bevy_ecs::system::RunSystemOnce;
use nightfall_clips::Clip;
use nightfall_controls::prelude::*;
use nightfall_cues::prelude::*;
use nightfall_dmx::prelude::Attribute;
use nightfall_engine::prelude::{
    PanelLayouts, UiPreferences, register_settings_section, sync_settings_values,
};
use nightfall_fixture_model::prelude::*;
use nightfall_fixtures::prelude::ParameterStreamSettings;
use nightfall_flow::prelude::*;
use nightfall_fx::prelude::*;
#[cfg(feature = "midi")]
use nightfall_input_midi::prelude::*;
#[cfg(feature = "osc")]
use nightfall_input_osc::prelude::*;
use nightfall_io::IO_SETTINGS_SECTION;
use nightfall_io::RouteTransport;
use nightfall_io::{InputSignalLossPolicy, IoRuntimeSettings, TransportRuntimePolicy};
#[cfg(feature = "object-library")]
use nightfall_object_library::manager::encode_showfile_object_path;
use nightfall_programming::prelude::{ProgrammingSettings, SelectionFlattenPolicy};
use nightfall_scene_objects::prelude::*;
use nightfall_show_assets::prelude::*;
use nightfall_showfile::ShowfileRevisionSelection;
use nightfall_showfile::{
    CURRENT_SHOWFILE_VERSION, ShowfileSettings, parse_showfile_snapshot_json,
};
use nightfall_showfile::{ShowfileImportOptions, ShowfileImportPolicy};
use nightfall_timecode::prelude::*;
use nightfall_timeline::prelude::*;
use uuid::Uuid;

use super::*;
use crate::showfiles::listing::{
    AvailableShowfileValidationStatus, available_showfile_draft_for_name_in_root,
    list_available_showfiles_in_root,
};

/// Registers the settings sections a full app saves with the show, so test worlds save and load
/// them the same way.
fn register_show_settings(world: &mut World) {
    register_settings_section(world, UiPreferences::SECTION);
    register_settings_section(world, PanelLayouts::SECTION);
    register_settings_section(world, ProgrammingSettings::SECTION);
    register_settings_section(world, ParameterStreamSettings::SECTION);
    register_settings_section(world, ShowfileSettings::SECTION);
    register_settings_section(world, IO_SETTINGS_SECTION);
}

fn identifiers(id: u32, label: &str) -> Identifiers {
    Identifiers {
        id,
        uid: Uuid::from_u128(id as u128 + 10_000),
        label: label.to_string(),
    }
}

fn setup_world() -> World {
    let mut world = World::new();
    world.insert_resource(FixtureDataProviderExt::default());
    world.insert_resource(SceneObjectDataProvider::default());
    world.insert_resource(DataProvider::<Cue>::default());
    world.insert_resource(DataProvider::<Sequence>::default());
    world.insert_resource(DataProvider::<Group>::default());
    world.insert_resource(DataProvider::<Master>::default());
    world.insert_resource(DataProvider::<Blueprint>::default());
    let mut color_paths = DataProvider::<ColorPath>::default();
    color_paths.extend(builtin_color_paths());
    world.insert_resource(color_paths);
    world.insert_resource(DataProvider::<Fx>::default());
    world.insert_resource(DataProvider::<StoredFxModule>::default());
    world.insert_resource(DataProvider::<FlowDefinition>::default());
    world.insert_resource(DataProvider::<Timecode>::default());
    world.insert_resource(DataProvider::<Timeline>::default());
    world.insert_resource(DataProvider::<Board>::default());
    world.insert_resource(DataProvider::<Macro>::default());
    world.insert_resource(InputRoutes::default());
    world.insert_resource(OutputRoutes::default());
    world.insert_resource(DisabledRoutes::default());
    #[cfg(feature = "midi")]
    world.insert_resource(MidiMappings::default());
    #[cfg(feature = "osc")]
    world.insert_resource(OscMappings::default());
    register_show_settings(&mut world);
    world.insert_resource(Faders::default());
    world.insert_resource(GlobalVariables::default());
    world.insert_resource(PendingCommandBuffer::default());
    world.insert_resource(Messages::<UiNotification>::default());
    world.insert_resource(Messages::<CommandResult>::default());
    world.insert_resource(Messages::<CommandReply>::default());
    world.insert_resource(Messages::<FinishedCommand>::default());
    world.insert_resource(Messages::<CommandNoticeReply>::default());
    world.insert_resource(CommandTracker::default());
    world.insert_resource(CurrentShowfile::default());
    world.insert_resource(ShowfileCleanSnapshotHash::default());
    world.insert_resource(DraftSaveStatus::default());
    world.insert_resource(BackgroundShowfileWrite::default());
    world.insert_resource(bevy_state::state::State::new(AppState::Ready));
    world
}

/// Write a discovery manifest for snapshot JSON already stored in a test show-data directory.
fn write_test_showfile_manifest(
    show_data_dir: &Path,
    based_on_state_hash: Option<u64>,
    state_hash: u64,
) {
    write_showfile_manifest_to_dir(show_data_dir, state_hash, based_on_state_hash)
        .expect("write test showfile manifest");
}

/// Registers and queues one showfile command for handler tests.
fn submit_showfile_command(world: &mut World, command: ShowfileCommand) -> CommandId {
    let command_id = CommandId::new();
    world
        .resource_mut::<CommandTracker>()
        .register_context(
            command_id,
            command_id.into(),
            CommandOrigin::WebUi,
            ReplyTarget::Detached,
        )
        .expect("showfile command should register");
    world
        .resource_mut::<Messages<CommandEnvelope<ShowfileCommand>>>()
        .write(CommandEnvelope::with_context(
            command_id,
            command_id.into(),
            CommandOrigin::WebUi,
            ReplyTarget::Detached,
            command,
        ));
    command_id
}

/// Convert a current snapshot into the version-seven fixture master shape that broke loading.
fn legacy_master_snapshot_value(snapshot: &ShowfileSnapshot) -> serde_json::Value {
    let mut value = serde_json::to_value(snapshot).expect("serialize current snapshot");
    value["metadata"]["showfile_version"] = serde_json::json!(7);
    value["masters"] = serde_json::json!([
        {
            "identifiers": {
                "id": 1,
                "uid": "00000000000000000000000000000001",
                "label": "Legacy global master"
            },
            "kind": "InhibitiveIntensity",
            "target": { "type": "All" },
            "mode": { "type": "AlwaysOn" },
            "level_percent": 85.0
        }
    ]);
    value
}

/// Add a save holding raw bytes to a show folder, the way a conversion stores an old save, and
/// return the save's ID.
fn store_raw_test_revision(show_dir: &std::path::Path, bytes: &[u8], state_hash: &str) -> String {
    let mut storage =
        nightfall_showfile_storage::ShowStorageWriter::open(show_dir).expect("open test show");
    storage
        .publish(
            nightfall_showfile_storage::RevisionContents {
                snapshot: bytes,
                assets: Default::default(),
            },
            nightfall_showfile_storage::SaveParams {
                showfile_version: nightfall_showfile::CURRENT_SHOWFILE_VERSION,
                nightfall_version: "test",
                state_hash,
                saved_at_ms: None,
                based_on: None,
            },
            0,
            |_| Ok(()),
        )
        .expect("store test revision")
}

/// Add a save of `snapshot` to a show folder and return the save's ID.
fn store_test_revision(show_dir: &std::path::Path, snapshot: &ShowfileSnapshot) -> String {
    let encoded = super::snapshot::EncodedSnapshot::new(snapshot).expect("encode test show");
    let hash =
        hash_showfile_snapshot_with_metadata(snapshot, &snapshot.metadata).expect("hash test show");
    store_raw_test_revision(
        show_dir,
        encoded.bytes(),
        &nightfall_showfile_storage::snapshot_hash_label(hash),
    )
}

/// Verifies showfile discovery returns only show folders with a save or a draft, with metadata.
#[test]
fn list_available_showfiles_returns_valid_show_folders() {
    let root = tempfile::tempdir().expect("create showfile root");
    let default_dir = root.path().join("default.nightfall-show");
    let tour_dir = root.path().join("tour.nightfall-show");
    let ignored_dir = root.path().join("ignored.nightfall-show");
    let unsaved_dir = root.path().join("unsaved.nightfall-show");
    let draft_dir = tour_dir.join("draft");
    std::fs::create_dir_all(&ignored_dir).expect("create ignored showfile dir");
    std::fs::create_dir_all(&draft_dir).expect("create tour draft dir");
    std::fs::create_dir_all(unsaved_dir.join("draft")).expect("create unsaved draft dir");

    let mut world = setup_world();
    let saved_snapshot = collect_snapshot(&mut world);
    let mut draft_snapshot = saved_snapshot.clone();
    draft_snapshot.variables.insert(
        "draft-only".to_string(),
        VariableValue::String("unsaved".to_string()),
    );
    let draft_json =
        serialize_showfile_snapshot_json(&draft_snapshot).expect("serialize draft snapshot");
    store_test_revision(&default_dir, &saved_snapshot);
    store_test_revision(&default_dir, &saved_snapshot);
    store_test_revision(&tour_dir, &saved_snapshot);
    std::fs::write(draft_dir.join(SHOWFILE_SNAPSHOT_FILENAME), &draft_json)
        .expect("write tour draft snapshot");
    std::fs::write(
        unsaved_dir.join("draft").join(SHOWFILE_SNAPSHOT_FILENAME),
        &draft_json,
    )
    .expect("write unsaved draft snapshot");
    std::fs::write(root.path().join("plain.json"), "{}").expect("write plain file");
    write_test_showfile_manifest(
        &draft_dir,
        Some(
            hash_showfile_snapshot_with_metadata(&saved_snapshot, &saved_snapshot.metadata)
                .expect("hash saved snapshot"),
        ),
        hash_showfile_snapshot_with_metadata(&draft_snapshot, &draft_snapshot.metadata)
            .expect("hash draft snapshot"),
    );

    let showfiles =
        list_available_showfiles_in_root(root.path()).expect("discover available showfiles");

    assert_eq!(
        showfiles
            .iter()
            .map(|showfile| showfile.name.as_str())
            .collect::<Vec<_>>(),
        vec!["default", "tour", "unsaved"]
    );
    assert!(
        showfiles[0]
            .path
            .ends_with(&format!("default.{SHOWFILE_FOLDER_EXTENSION}"))
    );
    assert!(
        showfiles[..2]
            .iter()
            .all(|showfile| showfile.modified_ms.is_some() && showfile.has_saved_snapshot)
    );
    assert!(
        showfiles
            .iter()
            .all(|showfile| showfile.validation_status
                == AvailableShowfileValidationStatus::Unchecked)
    );
    assert_eq!(showfiles[0].revisions.len(), 1);
    assert_eq!(
        showfiles[0].revisions[0].validation_status,
        AvailableShowfileValidationStatus::Unchecked
    );
    assert!(showfiles[0].revisions[0].name.starts_with("default-"));
    assert!(showfiles[0].draft.is_none());
    let tour_draft = showfiles[1].draft.as_ref().expect("tour draft metadata");
    assert_eq!(tour_draft.showfile_name, "tour");
    assert_eq!(tour_draft.name, "tour.nightfall-show");
    assert!(tour_draft.path.ends_with("draft"));
    assert!(tour_draft.modified_ms.is_some());
    assert!(tour_draft.saved_modified_ms.is_some());
    assert_eq!(
        tour_draft.validation_status,
        AvailableShowfileValidationStatus::Unchecked
    );
    assert!(!showfiles[2].has_saved_snapshot);
    assert!(showfiles[2].modified_ms.is_none());
    assert!(showfiles[2].draft.is_some());
}

/// Verifies discovery lists shows with damaged show data without parsing their contents.
#[test]
fn list_available_showfiles_does_not_parse_snapshot_contents() {
    let root = tempfile::tempdir().expect("create showfile root");
    let valid_dir = root.path().join("default.nightfall-show");
    let broken_dir = root.path().join("broken.nightfall-show");
    let broken_draft_dir = broken_dir.join("draft");
    std::fs::create_dir_all(&broken_draft_dir).expect("create broken showfile draft dir");

    let mut world = setup_world();
    let snapshot = collect_snapshot(&mut world);
    let valid_json = serialize_showfile_snapshot_json(&snapshot).expect("serialize valid snapshot");
    store_test_revision(&valid_dir, &snapshot);
    store_raw_test_revision(&broken_dir, b"also not json", "old");
    store_raw_test_revision(&broken_dir, b"not json", "new");
    std::fs::write(
        broken_draft_dir.join(SHOWFILE_SNAPSHOT_FILENAME),
        &valid_json,
    )
    .expect("write valid draft snapshot");

    let showfiles =
        list_available_showfiles_in_root(root.path()).expect("discover available showfiles");

    assert_eq!(showfiles.len(), 2);
    assert_eq!(showfiles[0].name, "default");
    assert_eq!(
        showfiles[0].validation_status,
        AvailableShowfileValidationStatus::Unchecked
    );
    let broken = showfiles
        .iter()
        .find(|showfile| showfile.name == "broken")
        .expect("broken showfile remains listed");
    assert_eq!(
        broken.validation_status,
        AvailableShowfileValidationStatus::Unchecked
    );
    assert!(broken.draft.as_ref().is_some_and(
        |draft| draft.validation_status == AvailableShowfileValidationStatus::Unchecked
    ));
    assert_eq!(
        broken.revisions[0].validation_status,
        AvailableShowfileValidationStatus::Unchecked
    );
    let serialized = serde_json::to_value(broken).expect("serialize discovery entry");
    assert_eq!(serialized["validation_status"], "unchecked");
    assert!(serialized.get("load_error").is_none());
    assert!(
        read_showfile_snapshot_from_path(&broken_dir).is_err(),
        "the damage is reported when the save is opened"
    );
}

/// Verifies current showfile schema errors retain locations from the source JSON text.
#[test]
fn parse_current_showfile_errors_include_source_line_and_column() {
    let mut world = setup_world();
    let snapshot = collect_snapshot(&mut world);
    let json = serialize_showfile_snapshot_json(&snapshot).expect("serialize current snapshot");
    let cues_line = json
        .lines()
        .position(|line| line.contains("\"cues\""))
        .map(|index| index + 1)
        .expect("current snapshot should contain cues");
    let invalid_json = json.replacen("\"cues\": []", "\"cues\": {}", 1);

    let error = parse_showfile_snapshot_json(&invalid_json, "invalid-current-showfile")
        .expect_err("object-valued cues should fail showfile parsing");

    assert!(
        error.contains(&format!("at line {cues_line} column ")),
        "parse error should retain its source location: {error}"
    );
}

/// Verifies clean working drafts are not presented as recoverable load choices.
#[test]
fn list_available_showfiles_hides_clean_working_draft() {
    let root = tempfile::tempdir().expect("create showfile root");
    let show_dir = root.path().join("tour.nightfall-show");
    let draft_dir = root.path().join("tour.nightfall-show").join("draft");
    std::fs::create_dir_all(&show_dir).expect("create showfile dir");
    std::fs::create_dir_all(&draft_dir).expect("create draft dir");

    let mut world = setup_world();
    let snapshot = collect_snapshot(&mut world);
    let json = serialize_showfile_snapshot_json(&snapshot).expect("serialize snapshot");
    store_test_revision(&show_dir, &snapshot);
    std::fs::write(draft_dir.join(SHOWFILE_SNAPSHOT_FILENAME), &json)
        .expect("write draft snapshot");
    let snapshot_hash = hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata)
        .expect("hash clean snapshot");
    write_test_showfile_manifest(&draft_dir, Some(snapshot_hash), snapshot_hash);

    let showfiles =
        list_available_showfiles_in_root(root.path()).expect("discover available showfiles");

    assert_eq!(showfiles.len(), 1);
    assert_eq!(showfiles[0].name, "tour");
    assert_eq!(showfiles[0].draft, None);
}

/// Verifies a draft is recoverable when its clean baseline differs from the current saved show.
#[test]
fn list_available_showfiles_exposes_draft_when_saved_manifest_changed() {
    let root = tempfile::tempdir().expect("create showfile root");
    let show_dir = root.path().join("tour.nightfall-show");
    let draft_dir = root.path().join("tour.nightfall-show").join("draft");
    std::fs::create_dir_all(&show_dir).expect("create saved showfile dir");
    std::fs::create_dir_all(&draft_dir).expect("create draft showfile dir");

    let mut world = setup_world();
    let snapshot = collect_snapshot(&mut world);
    let json = serialize_showfile_snapshot_json(&snapshot).expect("serialize snapshot");
    std::fs::write(draft_dir.join(SHOWFILE_SNAPSHOT_FILENAME), &json)
        .expect("write draft snapshot");
    let old_saved_hash = 1;
    let current_saved_hash = 2;
    store_raw_test_revision(
        &show_dir,
        json.as_bytes(),
        &nightfall_showfile_storage::snapshot_hash_label(current_saved_hash),
    );
    write_test_showfile_manifest(&draft_dir, Some(old_saved_hash), old_saved_hash);

    let showfiles =
        list_available_showfiles_in_root(root.path()).expect("discover available showfiles");

    assert!(
        showfiles[0].draft.is_some(),
        "a draft based on an older saved state must remain recoverable"
    );
}

/// Verifies draft-only showfiles are reported as recoverable choices.
#[test]
fn list_available_showfiles_returns_orphaned_working_draft() {
    let root = tempfile::tempdir().expect("create showfile root");
    let draft_dir = root.path().join("tour.nightfall-show").join("draft");
    std::fs::create_dir_all(&draft_dir).expect("create draft dir");

    let mut world = setup_world();
    let mut draft_snapshot = collect_snapshot(&mut world);
    draft_snapshot.variables.insert(
        "draft-only".to_string(),
        VariableValue::String("unsaved".to_string()),
    );
    let draft_json =
        serialize_showfile_snapshot_json(&draft_snapshot).expect("serialize draft snapshot");
    std::fs::write(draft_dir.join(SHOWFILE_SNAPSHOT_FILENAME), &draft_json)
        .expect("write draft snapshot");
    let draft_hash =
        hash_showfile_snapshot_with_metadata(&draft_snapshot, &draft_snapshot.metadata)
            .expect("hash draft snapshot");
    write_test_showfile_manifest(&draft_dir, Some(draft_hash), draft_hash);

    let showfiles =
        list_available_showfiles_in_root(root.path()).expect("discover available showfiles");

    assert_eq!(showfiles.len(), 1);
    assert_eq!(showfiles[0].name, "tour");
    assert_eq!(showfiles[0].modified_ms, None);
    assert!(!showfiles[0].has_saved_snapshot);
    assert_eq!(showfiles[0].revisions, Vec::new());
    let draft = showfiles[0].draft.as_ref().expect("draft metadata");
    assert_eq!(draft.showfile_name, "tour");
    assert_eq!(draft.saved_modified_ms, None);
}

/// Verifies a missing showfile root is treated as an empty list.
#[test]
fn list_available_showfiles_returns_empty_for_missing_root() {
    let root = tempfile::tempdir().expect("create showfile root");
    let missing_root = root.path().join("missing");

    let showfiles =
        list_available_showfiles_in_root(&missing_root).expect("discover available showfiles");

    assert!(showfiles.is_empty());
}

/// Verifies a stale draft manifest causes conservative recovery without parsing the snapshot.
#[test]
fn list_available_showfiles_exposes_draft_when_manifest_is_stale() {
    let root = tempfile::tempdir().expect("create showfile root");
    let show_dir = root.path().join("tour.nightfall-show");
    let draft_dir = root.path().join("tour.nightfall-show").join("draft");
    std::fs::create_dir_all(&show_dir).expect("create saved showfile dir");
    std::fs::create_dir_all(&draft_dir).expect("create draft showfile dir");

    let mut world = setup_world();
    let snapshot = collect_snapshot(&mut world);
    let json = serialize_showfile_snapshot_json(&snapshot).expect("serialize snapshot");
    std::fs::write(show_dir.join(SHOWFILE_SNAPSHOT_FILENAME), &json).expect("write saved snapshot");
    std::fs::write(draft_dir.join(SHOWFILE_SNAPSHOT_FILENAME), &json)
        .expect("write draft snapshot");
    let snapshot_hash =
        hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata).expect("hash snapshot");
    write_test_showfile_manifest(&show_dir, None, snapshot_hash);
    write_test_showfile_manifest(&draft_dir, Some(snapshot_hash), snapshot_hash);
    std::fs::write(
        draft_dir.join(SHOWFILE_SNAPSHOT_FILENAME),
        "externally modified snapshot",
    )
    .expect("replace draft snapshot after manifest write");

    let showfiles =
        list_available_showfiles_in_root(root.path()).expect("discover available showfiles");

    let draft = showfiles[0]
        .draft
        .as_ref()
        .expect("stale manifest should preserve recovery choice");
    assert_eq!(
        draft.validation_status,
        AvailableShowfileValidationStatus::Unchecked
    );
}

/// Verifies targeted draft discovery reads only the requested showfile without parsing JSON.
#[test]
fn targeted_showfile_draft_discovery_returns_requested_unchecked_draft() {
    let root = tempfile::tempdir().expect("create showfile root");
    let saved_dir = root.path().join("tour.nightfall-show");
    let draft_dir = root.path().join("tour.nightfall-show").join("draft");
    std::fs::create_dir_all(&saved_dir).expect("create saved showfile dir");
    std::fs::create_dir_all(&draft_dir).expect("create draft showfile dir");
    std::fs::write(saved_dir.join(SHOWFILE_SNAPSHOT_FILENAME), "not json")
        .expect("write unchecked saved snapshot");
    std::fs::write(draft_dir.join(SHOWFILE_SNAPSHOT_FILENAME), "also not json")
        .expect("write unchecked draft snapshot");

    let draft = available_showfile_draft_for_name_in_root(root.path(), "tour")
        .expect("discover targeted draft")
        .expect("requested draft should exist");

    assert_eq!(draft.showfile_name, "tour");
    assert_eq!(
        draft.validation_status,
        AvailableShowfileValidationStatus::Unchecked
    );
    assert!(
        available_showfile_draft_for_name_in_root(root.path(), "missing")
            .expect("discover missing draft")
            .is_none()
    );
}

/// Verifies a malformed selected draft cannot replace the active show-data directory.
#[test]
fn mount_existing_draft_parses_before_changing_active_directory() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create showfile root");
    let active_dir = root.path().join("shows").join("active.nightfall-show");
    let draft_dir = root
        .path()
        .join("shows")
        .join("tour.nightfall-show")
        .join("draft");
    std::fs::create_dir_all(&active_dir).expect("create active showfile dir");
    std::fs::create_dir_all(&draft_dir).expect("create draft dir");
    std::fs::write(draft_dir.join(SHOWFILE_SNAPSHOT_FILENAME), "not json")
        .expect("write malformed draft");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::set_active_show_data_dir(active_dir.clone());

    let error = read_showfile_and_mount_draft(
        &showfile_draft_dir_path(Some("tour")).unwrap(),
        Some("tour"),
    )
    .expect_err("malformed draft should fail before mounting");

    assert!(error.contains("failed to parse showfile"));
    assert_eq!(nightfall::active_show_data_dir(), Some(active_dir));
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Verifies a written manifest detects snapshot-size drift without parsing showfile JSON.
#[test]
fn showfile_manifest_rejects_snapshot_size_drift() {
    let root = tempfile::tempdir().expect("create showfile root");
    let show_dir = root.path().join("default.nightfall-show");
    std::fs::create_dir_all(&show_dir).expect("create showfile dir");

    let mut world = setup_world();
    let snapshot = collect_snapshot(&mut world);
    let snapshot_hash =
        hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata).expect("hash snapshot");
    write_showfile_snapshot_with_manifest_to_dir(&snapshot, &show_dir, snapshot_hash, None)
        .expect("write snapshot and manifest");
    assert!(read_current_showfile_manifest_from_dir(&show_dir).is_ok());

    let json = serialize_showfile_snapshot_json(&snapshot).expect("serialize snapshot");
    std::fs::write(
        showfile_snapshot_path_in_dir(&show_dir),
        format!("{json}\n"),
    )
    .expect("change snapshot size");

    let error = read_current_showfile_manifest_from_dir(&show_dir)
        .expect_err("size drift should stale the manifest");
    assert!(error.contains("stale showfile manifest"));
}

/// Verifies same-size snapshot timestamp changes invalidate discovery metadata.
#[test]
fn showfile_manifest_rejects_snapshot_modification_time_drift() {
    let root = tempfile::tempdir().expect("create showfile root");
    let show_dir = root.path().join("default.nightfall-show");
    std::fs::create_dir_all(&show_dir).expect("create showfile dir");

    let mut world = setup_world();
    let snapshot = collect_snapshot(&mut world);
    let snapshot_hash =
        hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata).expect("hash snapshot");
    write_showfile_snapshot_with_manifest_to_dir(&snapshot, &show_dir, snapshot_hash, None)
        .expect("write snapshot and manifest");
    assert!(read_current_showfile_manifest_from_dir(&show_dir).is_ok());

    let snapshot_file = std::fs::OpenOptions::new()
        .write(true)
        .open(showfile_snapshot_path_in_dir(&show_dir))
        .expect("open snapshot metadata");
    snapshot_file
        .set_times(
            std::fs::FileTimes::new()
                .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2)),
        )
        .expect("change snapshot modification time");

    let error = read_current_showfile_manifest_from_dir(&show_dir)
        .expect_err("timestamp drift should stale the manifest");
    assert!(error.contains("stale showfile manifest"));
}

/// Verifies the active showfile name treats default as the implicit default path.
#[test]
fn current_showfile_name_normalizes_default_and_named_showfiles() {
    assert_eq!(current_showfile_name(None).expect("default showfile"), None);
    assert_eq!(
        current_showfile_name(Some("default")).expect("default showfile"),
        None
    );
    assert_eq!(
        current_showfile_name(Some("sample.nightfall-show")).expect("named showfile"),
        Some("sample".to_string())
    );
}

/// Verifies plain save targets the currently loaded named showfile.
#[test]
fn effective_save_showfile_name_uses_current_loaded_showfile() {
    let current_showfile = CurrentShowfile {
        name: Some("sample".to_string()),
    };

    assert_eq!(
        effective_save_showfile_name(&ShowfileCommand::SaveShowfile, &current_showfile)
            .expect("resolve save target"),
        Some("sample".to_string())
    );
    assert_eq!(
        effective_save_showfile_name(
            &ShowfileCommand::SaveNamedShowfile("other.nightfall-show".to_string()),
            &current_showfile,
        )
        .expect("resolve named save target"),
        Some("other".to_string())
    );
}

mod show_swap;

/// Verifies any directory can supply a snapshot while saving remains targeted elsewhere.
#[test]
fn opening_an_external_show_copies_files_and_reopening_the_draft_reuses_them() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create showfile root");
    let source = tempfile::tempdir().expect("create unrelated source directory");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();
    let snapshot = collect_snapshot(&mut setup_world());
    let json = serialize_showfile_snapshot_json(&snapshot).expect("serialize snapshot");
    std::fs::write(source.path().join(SHOWFILE_SNAPSHOT_FILENAME), &json).unwrap();

    read_showfile_and_mount_draft(source.path(), Some("destination"))
        .expect("load arbitrary source");
    let draft = showfile_draft_dir_path(Some("destination")).unwrap();
    assert_eq!(nightfall::active_show_data_dir(), Some(draft.clone()));
    assert!(
        !showfile_dir_path(Some("destination"))
            .unwrap()
            .join("revisions")
            .exists()
    );
    assert_eq!(
        std::fs::read_to_string(source.path().join(SHOWFILE_SNAPSHOT_FILENAME)).unwrap(),
        json
    );

    std::fs::write(draft.join("session-marker"), "keep working assets").unwrap();
    read_showfile_and_mount_draft(&draft, Some("destination")).expect("resume working storage");
    assert_eq!(
        std::fs::read_to_string(ShowAssets::at(&draft).path("session-marker").unwrap()).unwrap(),
        "keep working assets"
    );
    assert!(
        !showfile_dir_path(Some("destination"))
            .unwrap()
            .join("revisions")
            .exists()
    );
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A show opened from the failover folder keeps its saved copy, draft and saves there, leaving
/// this computer's own showfiles and drafts untouched, until one of its own shows opens again.
#[test]
fn failover_show_is_stored_apart_from_local_showfiles() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create showfile root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();
    let failover = nightfall::failover_data_dir().unwrap();
    let show = failover.join("Tour.nightfall-show");
    let mirrored = show.join("mirror");
    std::fs::create_dir_all(&mirrored).unwrap();
    let snapshot = collect_snapshot(&mut setup_world());
    let json = serialize_showfile_snapshot_json(&snapshot).expect("serialize snapshot");
    std::fs::write(mirrored.join(SHOWFILE_SNAPSHOT_FILENAME), &json).unwrap();

    read_showfile_and_mount_draft(&mirrored, Some("Tour")).expect("open the failover show");
    assert!(nightfall::show_storage_is_failover());
    let draft = failover.join("Tour.nightfall-show").join("draft");
    assert_eq!(nightfall::active_show_data_dir(), Some(draft.clone()));
    assert_eq!(showfile_dir_path(Some("Tour")).unwrap(), show);
    assert!(
        !root
            .path()
            .join("shows")
            .join("Tour.nightfall-show")
            .exists()
    );
    assert_eq!(
        library_showfile_draft_dir_path(Some("Tour")).unwrap(),
        root.path()
            .join("shows")
            .join("Tour.nightfall-show")
            .join("draft")
    );
    assert!(validate_new_showfile_name(Some("Tour")).is_ok());

    let local = tempfile::tempdir().expect("create a local source");
    std::fs::write(local.path().join(SHOWFILE_SNAPSHOT_FILENAME), &json).unwrap();
    read_showfile_and_mount_draft(local.path(), Some("Local")).expect("open a local show");
    assert!(!nightfall::show_storage_is_failover());
    assert_eq!(
        nightfall::active_show_data_dir(),
        Some(
            root.path()
                .join("shows")
                .join("Local.nightfall-show")
                .join("draft")
        )
    );
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A named save and a subsequent edit publish one snapshot with the clean hash returned to Bevy.
#[test]
fn saved_baseline_matches_draft_revision_and_discovery() {
    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();
    let mut world = setup_world();
    let name = Some("Tour");
    let saved = showfile_dir_path(name).unwrap();
    let draft = showfile_draft_dir_path(name).unwrap();
    for id in [1, 2] {
        world.resource_mut::<DataProvider<Cue>>().extend([Cue {
            identifiers: identifiers(id, "Saved cue"),
            ..Default::default()
        }]);
        let baseline = world
            .run_system_once(move |state: ShowfileSaveState| {
                save::ShowSaveJob::new(&state, name).run()
            })
            .unwrap()
            .unwrap()
            .baseline;
        let (storage, head) = open::selected(&saved).unwrap().unwrap();
        let snapshot = super::open::decode(&storage, &head).unwrap().snapshot;
        assert_eq!(snapshot.cues.len(), id as usize);
        let mut expected = ShowfileCleanSnapshotHash::default();
        update_clean_snapshot_hash(&mut expected, &snapshot).unwrap();
        assert_eq!(baseline, expected);
        let bytes = storage
            .snapshot(nightfall_showfile_storage::RevisionId::Saved(&head))
            .unwrap();
        assert_eq!(
            std::fs::read(draft.join(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME)).unwrap(),
            bytes
        );
        assert!(!saved.join(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME).exists());
        assert!(
            list_available_showfiles_in_root(saved.parent().unwrap()).unwrap()[0]
                .draft
                .is_none(),
            "a draft that matches the newest save is not offered for recovery"
        );
    }
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Mount an empty data folder for one test and return its lock and folder.
fn managed_show_fixture() -> (std::sync::MutexGuard<'static, ()>, tempfile::TempDir) {
    let guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create data folder");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();
    (guard, root)
}

/// Save `snapshot` as the named show through the same steps as the save command.
fn save_managed_show(name: &str, snapshot: &ShowfileSnapshot) -> std::path::PathBuf {
    let saved = showfile_dir_path(Some(name)).unwrap();
    let draft = showfile_draft_dir_path(Some(name)).unwrap();
    std::fs::create_dir_all(&draft).unwrap();
    let hash = hash_showfile_snapshot_with_metadata(snapshot, &snapshot.metadata).unwrap();
    let encoded = super::snapshot::EncodedSnapshot::new(snapshot).unwrap();
    save::save_revision(&saved, None, &encoded, hash, 5, &Default::default()).unwrap();
    saved
}

/// List the files directly inside one folder of a show, each with its text.
fn file_texts(show: &ShowAssets, folder: &str) -> Vec<(String, String)> {
    show.list(folder)
        .unwrap()
        .into_iter()
        .map(|file| {
            let path = show.path(&format!("{folder}/{file}")).unwrap();
            (file, std::fs::read_to_string(path).unwrap())
        })
        .collect()
}

/// Build a world with one FX module called `sparkle` and one `Library Test` `Spot` fixture.
#[cfg(feature = "fixture-library")]
fn world_using_library_files() -> World {
    let mut world = setup_world();
    world
        .resource_mut::<DataProvider<StoredFxModule>>()
        .extend([StoredFxModule {
            identifiers: identifiers(1, "Sparkle"),
            module_name: "sparkle".to_string(),
            selection: Default::default(),
            config: Default::default(),
        }]);
    world
        .resource_mut::<FixtureDataProviderExt>()
        .inner
        .add(Fixture {
            identifiers: identifiers(1, "Spot 1"),
            make: "Library Test".to_string(),
            model: "Spot".to_string(),
            mode: "Default".to_string(),
            elements: vec![FixtureElement::default()],
            ..Default::default()
        })
        .unwrap();
    world
}

/// Install the FX module and the fixture profile that [`world_using_library_files`] uses.
#[cfg(feature = "fixture-library")]
fn install_library_files(data_dir: &std::path::Path) {
    std::fs::create_dir_all(data_dir.join("fx-modules")).unwrap();
    std::fs::write(data_dir.join("fx-modules/sparkle.wasm"), "sparkle").unwrap();
    write_profile(&data_dir.join("fixtures/spot.gdtf"), "Spot");
}

/// Write a minimal fixture profile for one `Library Test` model.
#[cfg(feature = "fixture-library")]
fn write_profile(path: &std::path::Path, model: &str) {
    use nightfall_gdtf_import::testing::{GdtfBuilder, GeometrySpec, ModeSpec};
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    GdtfBuilder::new("Library Test", model)
        .geometry(GeometrySpec::generic("Base"))
        .mode(ModeSpec::new("Default", "Base"))
        .write_to(path);
}

/// Save a world under `name` like the save command does, with the fixture library reading the
/// draft of `open_show`.
#[cfg(feature = "fixture-library")]
fn save_with_library(
    world: &mut World,
    data_dir: &std::path::Path,
    name: &'static str,
    open_show: &str,
) {
    let package = showfile_draft_dir_path(Some(open_show)).unwrap();
    std::fs::create_dir_all(&package).unwrap();
    let library = nightfall_fixture_library::manager::FixtureLibraryManager::read_from_directories(
        data_dir.join("fixtures"),
        Some(package),
    )
    .unwrap();
    world
        .run_system_once(move |state: ShowfileSaveState| {
            save::ShowSaveJob::new(&state, Some(name))
                .with_fixture_profiles(&library)
                .run()
        })
        .unwrap()
        .unwrap();
}

/// List the files of a show's newest save, each with whether it is a library copy.
#[cfg(feature = "fixture-library")]
fn newest_save_files(name: &str) -> Vec<(String, bool)> {
    let saved = showfile_dir_path(Some(name)).unwrap();
    let (storage, id) = open::selected(&saved).unwrap().unwrap();
    let assets = &storage.manifest(&id).unwrap().assets;
    assets
        .iter()
        .map(|(name, asset)| (name.clone(), asset.library_copy))
        .collect()
}

/// A save leaves out library copies that the show stopped using and keeps the files the user
/// added. Undo can still bring the copies back until the show is opened again.
#[cfg(feature = "fixture-library")]
#[test]
fn save_leaves_out_unused_library_copies() {
    let (_guard, root) = managed_show_fixture();
    install_library_files(root.path());
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    write_profile(&draft.join("fixtures/mine.gdtf"), "Mine");
    std::fs::create_dir_all(draft.join("fx-modules")).unwrap();
    std::fs::write(draft.join("fx-modules/mine.wasm"), "mine").unwrap();
    nightfall::set_active_show_data_dir(draft.clone());
    let mine = vec![
        ("fixtures/mine.gdtf".to_string(), false),
        ("fx-modules/mine.wasm".to_string(), false),
    ];
    let listed = || {
        ["fixtures", "fx-modules"].map(|folder| ShowAssets::at(&draft).list(folder).unwrap().len())
    };
    let save = |world: &mut World| save_with_library(world, root.path(), "Tour", "Tour");

    save(&mut world_using_library_files());
    let all = newest_save_files("Tour");
    assert_eq!(all.len(), 4, "{all:?}");
    assert_eq!(all.iter().filter(|(_, copy)| *copy).count(), 2, "{all:?}");

    save(&mut setup_world());
    assert_eq!(newest_save_files("Tour"), mine);
    assert_eq!(listed(), [2, 2], "undo can bring the copies back");

    // The library no longer has the files, so only the show's copies can serve the undo.
    std::fs::remove_dir_all(root.path().join("fixtures")).unwrap();
    std::fs::remove_dir_all(root.path().join("fx-modules")).unwrap();
    std::fs::create_dir(root.path().join("fixtures")).unwrap();
    save(&mut world_using_library_files());
    assert_eq!(newest_save_files("Tour"), all);

    save(&mut setup_world());
    let saved = showfile_dir_path(Some("Tour")).unwrap();
    read_showfile_and_mount_draft(&saved, Some("Tour")).unwrap();
    assert_eq!(listed(), [1, 1], "opening the show again drops the copies");
    assert_eq!(newest_save_files("Tour"), mine);

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Library copies are still recognized after the show is opened again and saved under a new
/// name, and a file the user puts in place of a copy is the user's.
#[cfg(feature = "fixture-library")]
#[test]
fn library_copies_stay_recognized_across_opening_and_save_as() {
    let (_guard, root) = managed_show_fixture();
    install_library_files(root.path());
    save_with_library(
        &mut world_using_library_files(),
        root.path(),
        "Tour",
        "Tour",
    );
    let saved = showfile_dir_path(Some("Tour")).unwrap();
    read_showfile_and_mount_draft(&saved, Some("Tour")).unwrap();

    save_with_library(
        &mut world_using_library_files(),
        root.path(),
        "Second",
        "Tour",
    );
    let copied = newest_save_files("Second");
    assert_eq!(copied.len(), 2, "{copied:?}");
    assert!(copied.iter().all(|(_, copy)| *copy), "{copied:?}");

    let draft = showfile_draft_dir_path(Some("Second")).unwrap();
    std::fs::create_dir_all(draft.join("fx-modules")).unwrap();
    std::fs::write(draft.join("fx-modules/sparkle.wasm"), "my own").unwrap();
    save_with_library(&mut setup_world(), root.path(), "Second", "Second");
    assert_eq!(
        newest_save_files("Second"),
        [("fx-modules/sparkle.wasm".to_string(), false)]
    );

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// If an in-place save fails after copying a library file, the draft still remembers
/// where the file came from. The next save can leave it out if the show no longer uses it.
#[test]
fn library_copies_stay_recognized_after_a_failed_save() {
    let (_guard, root) = managed_show_fixture();
    std::fs::create_dir_all(root.path().join("fx-modules")).unwrap();
    std::fs::write(root.path().join("fx-modules/sparkle.wasm"), "sparkle").unwrap();
    let mut world = setup_open_tour();
    world
        .resource_mut::<DataProvider<StoredFxModule>>()
        .extend([StoredFxModule {
            identifiers: identifiers(1, "Sparkle"),
            module_name: "sparkle".to_string(),
            selection: Default::default(),
            config: Default::default(),
        }]);
    let save = |world: &mut World| {
        world
            .run_system_once(|state: ShowfileSaveState| {
                save::ShowSaveJob::new(&state, Some("Tour")).run()
            })
            .unwrap()
    };
    let saved = showfile_dir_path(Some("Tour")).unwrap();
    std::fs::create_dir_all(&saved).unwrap();
    // A file in place of the folder for saves makes the save fail after it copied the module.
    std::fs::write(saved.join("revisions"), "").unwrap();
    assert!(save(&mut world).is_err());
    let draft = ShowAssets::at(&showfile_draft_dir_path(Some("Tour")).unwrap());
    assert!(draft.stored().unwrap()["fx-modules/sparkle.wasm"].library_copy);

    std::fs::remove_file(saved.join("revisions")).unwrap();
    save(&mut setup_world()).unwrap();
    let (storage, newest) = open::selected(&saved).unwrap().unwrap();
    assert!(storage.manifest(&newest).unwrap().assets.is_empty());

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Resuming a draft drops the copy of an FX module nothing uses, keeps a module the user added,
/// and keeps profiles, because only the fixture library can tell whether those are used.
#[test]
fn resumed_draft_forgets_unused_module_copies() {
    let show = tempfile::tempdir().unwrap();
    let library_file = show.path().join("library-file");
    std::fs::write(&library_file, "contents").unwrap();
    let draft = ShowAssets::at(&show.path().join("draft"));
    draft
        .change(|writer| {
            writer.add_library_copy("fx-modules/copy.wasm", &library_file)?;
            writer.add_library_copy("fixtures/copy.gdtf", &library_file)?;
            writer.add_file("fx-modules/mine.wasm", &library_file)
        })
        .unwrap();
    let snapshot = collect_snapshot(&mut setup_world());
    assets::remove_unreferenced_assets(&snapshot, &draft).unwrap();
    assert_eq!(
        draft.names().unwrap(),
        ["fixtures/copy.gdtf", "fx-modules/mine.wasm"]
    );
}

/// A save copies the FX module and the fixture profile the show uses from the library into the
/// show, and later library changes don't reach those copies.
#[cfg(feature = "fixture-library")]
#[test]
fn save_copies_used_library_files_into_the_show() {
    use nightfall_fixture_library::manager::FixtureLibraryManager;
    use nightfall_gdtf_import::testing::{GdtfBuilder, GeometrySpec, ModeSpec};
    let (_guard, root) = managed_show_fixture();
    let module = root.path().join("fx-modules/sparkle.wasm");
    let profile = root.path().join("fixtures/spot.gdtf");
    for path in [&module, &profile] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    std::fs::write(&module, "first version").unwrap();
    std::fs::write(root.path().join("fx-modules/unused.wasm"), "unused").unwrap();
    GdtfBuilder::new("Library Test", "Spot")
        .geometry(GeometrySpec::generic("Base"))
        .mode(ModeSpec::new("Default", "Base"))
        .write_to(&profile);
    let profile_bytes = std::fs::read(&profile).unwrap();

    let mut world = world_using_library_files();
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    let save = |world: &mut World| {
        let library =
            FixtureLibraryManager::read_from_directories(root.path().join("fixtures"), None)
                .unwrap();
        world
            .run_system_once(move |state: ShowfileSaveState| {
                save::ShowSaveJob::new(&state, Some("Tour"))
                    .with_fixture_profiles(&library)
                    .run()
            })
            .unwrap()
            .unwrap();
    };

    save(&mut world);
    std::fs::write(&module, "second version").unwrap();
    std::fs::remove_file(&profile).unwrap();
    save(&mut world);

    let held = ShowAssets::at(&draft);
    assert_eq!(
        file_texts(&held, "fx-modules"),
        [("sparkle.wasm".to_string(), "first version".to_string())]
    );
    let profiles = held.list("fixtures").unwrap();
    assert_eq!(profiles.len(), 1, "{profiles:?}");
    assert!(profiles[0].starts_with("spot-") && profiles[0].ends_with(".gdtf"));
    let copy = held.path(&format!("fixtures/{}", profiles[0])).unwrap();
    assert_eq!(std::fs::read(copy).unwrap(), profile_bytes);
}

/// A save moves fixture files and FX modules out of the draft into the show's stored assets,
/// and opening the show again lists them without copying them back.
#[test]
fn fixture_files_and_fx_modules_stay_in_stored_assets() {
    let (_guard, _root) = managed_show_fixture();
    let snapshot = collect_snapshot(&mut setup_world());
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    let names = ["fixtures/spot.gdtf", "fx-modules/sparkle.wasm"];
    for name in names {
        let path = draft.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, name).unwrap();
    }
    let saved = save_managed_show("Tour", &snapshot);

    for pass in ["after the save", "after opening the show again"] {
        for name in names {
            assert!(!draft.join(name).exists(), "{name} {pass}");
            let (directory, file) = name.split_once('/').unwrap();
            assert_eq!(
                file_texts(&ShowAssets::at(&draft), directory),
                [(file.to_owned(), name.to_owned())],
                "{pass}"
            );
        }
        nightfall::clear_active_show_data_dir();
        read_showfile_and_mount_draft(&saved, Some("Tour")).expect("open the saved show");
    }
    assert_eq!(std::fs::read_dir(saved.join("assets")).unwrap().count(), 2);

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Build a show whose only timeline plays `audio`.
fn snapshot_with_audio(audio: &str) -> ShowfileSnapshot {
    let mut snapshot = collect_snapshot(&mut setup_world());
    snapshot.timelines.push(Timeline {
        identifiers: identifiers(1, "Timeline"),
        audio_path: audio.into(),
        ..Default::default()
    });
    snapshot
}

/// A file whose name Windows cannot hold is left out of the save and reported, so the save
/// still happens and the show opens on every computer.
#[cfg(unix)]
#[test]
fn file_with_an_unstorable_name_is_left_out_and_reported() {
    let (_guard, _root) = managed_show_fixture();
    let saved = showfile_dir_path(Some("Tour")).unwrap();
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    std::fs::create_dir_all(draft.join("fixtures")).unwrap();
    std::fs::write(draft.join("fixtures/spot: v2.gdtf"), b"profile").unwrap();
    std::fs::write(draft.join("fixtures/spot.gdtf"), b"profile").unwrap();
    let snapshot = collect_snapshot(&mut setup_world());
    let hash = hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata).unwrap();
    let encoded = super::snapshot::EncodedSnapshot::new(&snapshot).unwrap();

    let result = save::save_revision(&saved, None, &encoded, hash, 5, &Default::default()).unwrap();
    assert_eq!(result.left_out, ["fixtures/spot: v2.gdtf"]);
    let storage = open::open_storage(&saved).unwrap();
    let (_, manifest) = storage.newest().unwrap();
    assert_eq!(
        manifest.assets.keys().collect::<Vec<_>>(),
        ["fixtures/spot.gdtf"]
    );

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A draft keeps one manifest: rewriting the facts about its show data keeps its list of stored
/// files, and changing that list keeps the facts.
#[test]
fn draft_manifest_keeps_both_writers_fields() {
    let (_guard, _root) = managed_show_fixture();
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    std::fs::create_dir_all(draft.join("timeline-audio")).unwrap();
    std::fs::write(draft.join("timeline-audio/track.wav"), b"audio").unwrap();
    let snapshot = snapshot_with_audio("timeline-audio/track.wav");
    save_managed_show("Tour", &snapshot);
    let files = ShowAssets::at(&draft);
    let stored = files.stored().unwrap();
    assert_eq!(stored.len(), 1);

    write_test_showfile_manifest(&draft, Some(1), 2);
    assert_eq!(files.stored().unwrap(), stored);

    files.remove("timeline-audio/track.wav").unwrap();
    let fields = nightfall_showfile_storage::read_folder_manifest(&draft).unwrap();
    assert!(!fields.contains_key("assets"));
    assert_eq!(
        fields["based_on"]["state_hash"],
        nightfall_showfile_storage::snapshot_hash_label(1)
    );
    nightfall_showfile_storage::read_current_showfile_manifest_from_dir(&draft).unwrap();

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A folder that only has the manifest of an earlier version is read from that file, and the
/// next write replaces it with `manifest.json`.
#[test]
fn earlier_manifest_is_read_and_replaced() {
    let folder = tempfile::tempdir().unwrap();
    let snapshot = collect_snapshot(&mut setup_world());
    let json = serialize_showfile_snapshot_json(&snapshot).expect("serialize snapshot");
    std::fs::write(folder.path().join(SHOWFILE_SNAPSHOT_FILENAME), json).unwrap();
    let data = showfile_snapshot_path_in_dir(folder.path());
    let metadata = data.metadata().unwrap();
    let modified = metadata
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let earlier = serde_json::json!({
        "schemaVersion": 1,
        "snapshot": {
            "stateHash": "state",
            "snapshotSizeBytes": metadata.len(),
            "snapshotModifiedAtUnixNanos": modified as u64,
            "updatedAtUnixMs": 5
        },
        "draft": { "basedOnStateHash": "state" }
    });
    let earlier_path = folder.path().join("showfile-manifest.json");
    std::fs::write(&earlier_path, earlier.to_string()).unwrap();

    let read =
        nightfall_showfile_storage::read_current_showfile_manifest_from_dir(folder.path()).unwrap();
    assert_eq!(read.state_hash(), "state");
    assert!(read.matches_clean_state_hash("state"));

    write_test_showfile_manifest(folder.path(), None, 2);
    assert!(!earlier_path.exists());
    assert!(folder.path().join("manifest.json").is_file());
}

/// A save records the save it was made from. A save made after opening an earlier save is based
/// on that earlier save, not on the newest one.
#[test]
fn save_records_the_save_it_is_based_on() {
    let (_guard, _root) = managed_show_fixture();
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    let mut snapshot = collect_snapshot(&mut setup_world());
    /// Save the show and return the new save's ID and the ID of the save it is based on.
    fn save(snapshot: &ShowfileSnapshot, draft: &std::path::Path) -> (String, Option<String>) {
        let saved = save_managed_show("Tour", snapshot);
        let storage = open::open_storage(&saved).unwrap();
        let (id, manifest) = storage.newest().unwrap();
        nightfall_showfile_storage::set_draft_base_revision(draft, id).unwrap();
        let based_on = manifest.based_on.as_ref().map(|base| base.revision.clone());
        (id.to_owned(), based_on)
    }

    let (first, based_on) = save(&snapshot, &draft);
    assert_eq!(based_on, None);
    snapshot.metadata.last_saved_unix_sec += 1;
    let (second, based_on) = save(&snapshot, &draft);
    assert_eq!(based_on.as_deref(), Some(first.as_str()));

    let saved = showfile_dir_path(Some("Tour")).unwrap();
    let mut reopened =
        read_showfile_and_mount_draft(&saved.join("revisions").join(&first), Some("Tour")).unwrap();
    reopened.metadata.last_saved_unix_sec += 2;
    let (third, based_on) = save(&reopened, &draft);
    assert_ne!(third, second);
    assert_eq!(based_on.as_deref(), Some(first.as_str()));

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Loading a show whose newest save cannot be read fails instead of opening the save before
/// it or the draft. The earlier save and the draft still open when they are the one asked for.
#[test]
fn unreadable_newest_save_fails_the_load() {
    let (_guard, _root) = managed_show_fixture();
    let mut snapshot = collect_snapshot(&mut setup_world());
    let saved = save_managed_show("Tour", &snapshot);
    let earlier = open::open_storage(&saved)
        .unwrap()
        .newest()
        .unwrap()
        .0
        .to_owned();
    snapshot.metadata.last_saved_unix_sec += 1;
    save_managed_show("Tour", &snapshot);
    let newest = open::open_storage(&saved)
        .unwrap()
        .newest()
        .unwrap()
        .0
        .to_owned();
    assert_ne!(newest, earlier);
    std::fs::write(
        saved.join("revisions").join(&newest).join("manifest.json"),
        b"{",
    )
    .unwrap();

    let error = read_showfile_and_mount_draft(&saved, Some("Tour")).unwrap_err();
    assert!(error.contains("damaged"), "{error}");
    // The snapshot itself still parses. Naming it directly must also check the manifest.
    let direct = saved
        .join("revisions")
        .join(&newest)
        .join(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME);
    assert!(read_and_validate_showfile(&direct).is_err());
    read_showfile_and_mount_draft(&saved.join("revisions").join(&earlier), Some("Tour"))
        .expect("open the earlier save");

    // With no readable save left, the load still fails and does not open the draft in its place.
    std::fs::write(
        saved.join("revisions").join(&earlier).join("manifest.json"),
        b"{",
    )
    .unwrap();
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    assert!(showfile_snapshot_path_in_dir(&draft).is_file());
    let error = read_showfile_and_mount_draft(&saved, Some("Tour")).unwrap_err();
    assert!(error.contains("damaged"), "{error}");
    read_showfile_and_mount_draft(&draft, Some("Tour")).expect("open the draft when asked for it");

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A show received from a primary is clean right after it opens, so the backup does not rewrite
/// its draft until something changes.
#[test]
fn received_failover_show_opens_clean() {
    let (_guard, _root) = managed_show_fixture();
    let mirrored = nightfall::failover_data_dir()
        .unwrap()
        .join("Tour.nightfall-show")
        .join("mirror");
    std::fs::create_dir_all(mirrored.parent().unwrap()).unwrap();
    let mut world = setup_world();
    let snapshot = collect_snapshot(&mut world);
    let source = tempfile::tempdir().unwrap();
    std::fs::write(source.path().join("track.wav"), b"primary audio").unwrap();
    let export = export::prepare_showfile_export(
        snapshot,
        source.path(),
        source.path(),
        export::ShowfileExportPolicy::ShowfileReferences,
    )
    .unwrap();
    std::fs::rename(export.path(), &mirrored).unwrap();
    let show = read_and_validate_showfile(&mirrored).unwrap();
    let draft = load_showfile_into_world(&mut world, Some("Tour"), show).unwrap();
    draft.mount().expect("open the failover show");
    assert!(world.resource::<ShowfileCleanSnapshotHash>().hash.is_some());
    std::fs::remove_dir_all(&mirrored).unwrap();
    let files = nightfall_show_assets::prelude::ShowAssets::open_show().unwrap();
    assert_eq!(
        std::fs::read(files.path("track.wav").unwrap()).unwrap(),
        b"primary audio"
    );

    nightfall::set_show_storage_failover(false);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// An export with all references keeps a saved show's own FX module when the library holds
/// another file under the same name.
#[test]
fn export_keeps_a_saved_shows_own_fx_module() {
    let (_guard, root) = managed_show_fixture();
    let module = "fx-modules/sparkle.wasm";
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    let library = root.path().join("library");
    for (folder, contents) in [(&draft, "show"), (&library, "library")] {
        std::fs::create_dir_all(folder.join("fx-modules")).unwrap();
        std::fs::write(folder.join(module), contents).unwrap();
    }
    let mut snapshot = collect_snapshot(&mut setup_world());
    snapshot.fx_module.push(StoredFxModule {
        module_name: "sparkle".into(),
        ..Default::default()
    });
    let saved = save_managed_show("Tour", &snapshot);

    let prepared = export::prepare_showfile_export(
        snapshot,
        &saved,
        &library,
        export::ShowfileExportPolicy::AllReferences,
    )
    .unwrap();
    let export = nightfall_showfile_storage::ShowStorage::open(&prepared.path()).unwrap();
    let (_, manifest) = export.newest().unwrap();
    let file = export.assets().path(&manifest.assets[module]).unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), "show");

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A show whose audio file is gone still saves and opens, so an operator never loses edits to it.
#[test]
fn missing_audio_does_not_block_saving_or_opening() {
    let (_guard, _root) = managed_show_fixture();
    let audio = "timeline-audio/track.wav";
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    std::fs::create_dir_all(draft.join("timeline-audio")).unwrap();
    std::fs::write(draft.join(audio), b"audio").unwrap();
    let mut snapshot = snapshot_with_audio(audio);
    let saved = save_managed_show("Tour", &snapshot);

    std::fs::remove_dir_all(saved.join("assets")).unwrap();
    std::fs::create_dir(saved.join("assets")).unwrap();
    assert_eq!(
        read_showfile_and_mount_draft(&saved, None)
            .unwrap()
            .timelines[0]
            .audio_path,
        audio
    );
    snapshot.timelines[0].identifiers.label = "Renamed".into();
    save_managed_show("Tour", &snapshot);
    let opened = read_showfile_and_mount_draft(&saved, None).unwrap();
    assert_eq!(opened.timelines[0].identifiers.label, "Renamed");
    assert_eq!(opened.timelines[0].audio_path, audio);
    // The second save left the audio out, and the open validation still reports it as missing.
    let validation =
        validation::validate_show(&saved, &validation::ValidationTarget::Latest, |_, _| {
            std::ops::ControlFlow::Continue(())
        })
        .unwrap();
    let missing: Vec<_> = validation
        .asset_problems
        .iter()
        .map(|m| m.name.as_str())
        .collect();
    assert_eq!(missing, [audio]);

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// An import that takes no timelines, boards or scene objects does not read the source show's
/// assets, so a missing track only fails an import that needs it.
#[test]
fn import_reads_only_the_assets_it_takes() {
    let (_guard, root) = managed_show_fixture();
    let audio = "timeline-audio/track.wav";
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    std::fs::create_dir_all(draft.join("timeline-audio")).unwrap();
    std::fs::write(draft.join(audio), b"audio").unwrap();
    let source = snapshot_with_audio(audio);
    let saved = save_managed_show("Tour", &source);
    std::fs::remove_dir_all(saved.join("assets")).unwrap();
    std::fs::create_dir(saved.join("assets")).unwrap();
    let current = collect_snapshot(&mut setup_world());
    let destination = ShowAssets::at(&root.path().join("destination"));
    let without_assets = ShowfileImportOptions {
        timelines: ShowfileImportPolicy::Skip,
        boards: ShowfileImportPolicy::Skip,
        scene_objects: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let with_timelines = ShowfileImportOptions {
        timelines: ShowfileImportPolicy::Overwrite,
        ..without_assets.clone()
    };

    let new_timelines = ShowfileImportOptions {
        timelines: ShowfileImportPolicy::Merge,
        ..without_assets.clone()
    };

    let prepare = |current: &ShowfileSnapshot, options: &ShowfileImportOptions| {
        prepare_imported_showfile_assets(&source, current, options, &saved, &destination)
    };
    assert_eq!(prepare(&current, &without_assets), Ok(()));
    assert!(prepare(&current, &with_timelines).is_err());
    assert!(prepare(&current, &new_timelines).is_err());
    // The current show has the timeline already, so a merge doesn't take it.
    assert_eq!(prepare(&source, &new_timelines), Ok(()));

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// The validation of a draft reports missing assets only while the draft uses them. An asset that stays
/// listed for undo after its track is gone is not reported.
#[test]
fn draft_validation_skips_assets_the_draft_no_longer_uses() {
    let (_guard, _root) = managed_show_fixture();
    let audio = "timeline-audio/track.wav";
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    std::fs::create_dir_all(draft.join("timeline-audio")).unwrap();
    std::fs::write(draft.join(audio), b"audio").unwrap();
    let mut snapshot = snapshot_with_audio(audio);
    let saved = save_managed_show("Tour", &snapshot);
    std::fs::remove_dir_all(saved.join("assets")).unwrap();
    std::fs::create_dir(saved.join("assets")).unwrap();
    let missing = || {
        validation::validate_show(&saved, &validation::ValidationTarget::Draft, |_, _| {
            std::ops::ControlFlow::Continue(())
        })
        .unwrap()
        .asset_problems
        .len()
    };
    assert_eq!(missing(), 1);

    snapshot.timelines.clear();
    let hash = hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata).unwrap();
    let encoded = super::snapshot::EncodedSnapshot::new(&snapshot).unwrap();
    snapshot::write_encoded_snapshot_to_dir(&encoded, &draft, hash, None).unwrap();
    assert!(ShowAssets::at(&draft).stored().unwrap().contains_key(audio));
    assert_eq!(missing(), 0);

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A draft made from another show's folder gets its own audio, so it keeps working when that
/// folder is removed. The same holds for an import from a draft that shares its show's audio.
#[test]
fn assets_from_another_show_is_copied() {
    let (_guard, root) = managed_show_fixture();
    let audio = "timeline-audio/track.wav";
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    std::fs::create_dir_all(draft.join("timeline-audio")).unwrap();
    std::fs::write(draft.join(audio), b"audio").unwrap();
    let saved = save_managed_show("Tour", &snapshot_with_audio(audio));
    assert!(!draft.join(audio).exists());

    for source in [&saved, &draft] {
        let staging = tempfile::tempdir().unwrap();
        let copied = assets::source_assets(source, staging.path(), |_| true).unwrap();
        assert_eq!(
            std::fs::read(copied.path(audio).unwrap()).unwrap(),
            b"audio"
        );
    }

    let elsewhere = root.path().join("elsewhere.nightfall-show");
    copy_directory_recursive(&saved, &elsewhere).unwrap();
    read_showfile_and_mount_draft(&elsewhere, Some("Tour")).unwrap();
    let copy = ShowAssets::at(&draft).path(audio).unwrap();
    assert!(copy.starts_with(&saved), "{}", copy.display());
    assert_eq!(std::fs::read(copy).unwrap(), b"audio");

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Resuming a draft drops audio, board images and 3D objects nothing uses, and leaves other files
/// alone.
#[test]
fn resumed_draft_forgets_unused_assets() {
    let show = tempfile::tempdir().unwrap();
    let draft = ShowAssets::at(&show.path().join("draft"));
    let audio = "timeline-audio/used.wav";
    let unused_image = format!("board-images/{}.png", "a".repeat(64));
    let mut unused = vec!["timeline-audio/unused.wav", unused_image.as_str()];
    if cfg!(feature = "object-library") {
        unused.push("scene-objects/unused.robj");
    }
    for name in unused.into_iter().chain([audio, "board-images/notes.txt"]) {
        draft.add(name, name.as_bytes()).unwrap();
    }
    assets::remove_unreferenced_assets(&snapshot_with_audio(audio), &draft).unwrap();
    assert_eq!(draft.names().unwrap(), ["board-images/notes.txt", audio]);
}

/// Editing a cue must leave assets untouched. Restoring selects the historical
/// contents even if the import reused the same relative filename.
#[test]
fn history_reuses_audio_and_restores_the_selected_asset() {
    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();
    let saved = showfile_dir_path(None).unwrap();
    let draft = showfile_draft_dir_path(None).unwrap();
    let audio = "timeline-audio/test.wav";
    nightfall::set_active_show_data_dir(draft.clone());
    std::fs::create_dir_all(draft.join("timeline-audio")).unwrap();
    std::fs::write(draft.join(audio), vec![42; 16 * 1024 * 1024]).unwrap();
    let mut snapshot = collect_snapshot(&mut setup_world());
    snapshot.cues.push(Cue {
        identifiers: identifiers(3, "Original cue"),
        ..Default::default()
    });
    snapshot.timelines.push(Timeline {
        identifiers: identifiers(1, "Timeline"),
        audio_path: audio.into(),
        ..Default::default()
    });
    let save = |snapshot: &ShowfileSnapshot| {
        let hash = hash_showfile_snapshot_with_metadata(snapshot, &snapshot.metadata).unwrap();
        let encoded = super::snapshot::EncodedSnapshot::new(snapshot).unwrap();
        save::save_revision(&saved, None, &encoded, hash, 2, &Default::default()).unwrap();
        assert!(!draft.join(audio).exists());
    };
    save(&snapshot);
    let asset = std::fs::read_dir(saved.join("assets"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let modified = asset.metadata().unwrap().modified().unwrap();
    #[cfg(target_os = "linux")]
    let writes = || {
        std::fs::read_to_string("/proc/thread-self/io")
            .ok()
            .and_then(|stats| {
                stats
                    .lines()
                    .find_map(|line| line.strip_prefix("wchar: ")?.parse::<u64>().ok())
            })
    };
    #[cfg(target_os = "linux")]
    let before = writes();
    snapshot.cues[0].identifiers.label = "Changed cue".into();
    save(&snapshot);
    #[cfg(target_os = "linux")]
    if let (Some(start), Some(end)) = (before, writes()) {
        eprintln!("Draft and save wrote {} bytes", end - start);
        assert!(
            end - start < 1024 * 1024,
            "small edits must not rewrite assets"
        );
    }
    assert_eq!(std::fs::read_dir(saved.join("assets")).unwrap().count(), 1);
    assert_eq!(asset.metadata().unwrap().modified().unwrap(), modified);
    ShowAssets::at(&draft).add(audio, &b"new"[..]).unwrap();
    save(&snapshot);
    let shows = list_available_showfiles_in_root(&root.path().join("shows")).unwrap();
    assert_eq!(shows[0].revisions.len(), 2);
    let selection =
        ShowfileRevisionSelection::from_revision_name(shows[0].revisions[1].name.clone()).unwrap();
    let source = listing::resolve_showfile_revision_directory(&selection).unwrap();
    // A direct snapshot path must pin the same audio as the save folder.
    let direct =
        read_and_validate_showfile(&source.join(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME)).unwrap();
    let revision = read_and_validate_showfile(&source).unwrap();
    assert_eq!(direct.saved_id, revision.saved_id);
    assert!(direct.contents.assets.contains_key(audio));
    assert_eq!(direct.contents.assets, revision.contents.assets);
    let restored = read_showfile_and_mount_draft(&source, None).unwrap();
    assert_eq!(restored.cues[0].identifiers.label, "Original cue");
    assert_eq!(
        std::fs::metadata(ShowAssets::at(&draft).path(audio).unwrap())
            .unwrap()
            .len(),
        16 * 1024 * 1024
    );
    assert_eq!(
        read_showfile_and_mount_draft(&saved, None).unwrap().cues[0]
            .identifiers
            .label,
        "Changed cue"
    );
    assert!(!draft.join(audio).exists());
    assert_eq!(
        std::fs::read(ShowAssets::at(&draft).path(audio).unwrap()).unwrap(),
        b"new"
    );
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Opening an earlier save prepares the draft from it and leaves every save as it was, even
/// when the newest save is damaged. A damaged earlier save fails before the draft changes.
#[test]
fn opening_an_earlier_save_keeps_all_saves() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create showfile root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();
    let show_dir = root.path().join("shows").join("default.nightfall-show");
    let draft_dir = show_dir.join("draft");
    let mut world = setup_world();
    let mut earlier = collect_snapshot(&mut world);
    earlier
        .variables
        .insert("selected".into(), VariableValue::String("earlier".into()));
    let damaged_id = store_raw_test_revision(&show_dir, b"truncated save", "damaged");
    let earlier_id = store_test_revision(&show_dir, &earlier);
    let newest_id = store_raw_test_revision(&show_dir, b"broken newest save", "newest");
    let listed = listing::revisions(&show_dir).expect("list earlier saves");
    assert_eq!(listed.len(), 2);

    let selection = ShowfileRevisionSelection::from_revision_name(listed[0].0.clone())
        .expect("parse revision selection");
    let loaded = read_showfile_and_mount_draft(
        &listing::resolve_showfile_revision_directory(&selection)
            .expect("resolve selected directory"),
        Some(&selection.showfile_name),
    )
    .expect("load the earlier save");
    assert!(
        matches!(loaded.variables.get("selected"), Some(VariableValue::String(value)) if value == "earlier")
    );
    assert_eq!(nightfall::active_show_data_dir(), Some(draft_dir.clone()));
    let saves = open::open_storage(&show_dir).expect("reopen saves");
    assert_eq!(
        saves.saved().collect::<Vec<_>>(),
        [damaged_id.as_str(), earlier_id.as_str(), newest_id.as_str()]
    );
    assert_eq!(
        saves
            .snapshot(nightfall_showfile_storage::RevisionId::Saved(&newest_id))
            .unwrap(),
        b"broken newest save"
    );
    assert!(
        list_available_showfiles_in_root(show_dir.parent().unwrap()).unwrap()[0]
            .draft
            .is_some(),
        "a draft made from an earlier save differs from the newest save"
    );

    let marker = draft_dir.join("session-marker");
    std::fs::write(&marker, "keep").unwrap();
    let selection = ShowfileRevisionSelection::from_revision_name(listed[1].0.clone())
        .expect("parse revision selection");
    let error = read_showfile_and_mount_draft(
        &listing::resolve_showfile_revision_directory(&selection)
            .expect("resolve selected directory"),
        Some(&selection.showfile_name),
    )
    .expect_err("a damaged save should fail before changing the draft");
    assert!(!error.is_empty());
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "keep");

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Verifies showfile load domains are ordered according to declared cross-domain dependencies.
#[test]
fn ordered_showfile_load_domains_respect_dependencies() {
    let domains = ordered_showfile_load_domains().expect("load domain order");
    let cue_structure_pos = domains
        .iter()
        .position(|domain| *domain == ShowfileLoadDomain::CueStructure)
        .expect("cue-structure domain present");
    let fx_pos = domains
        .iter()
        .position(|domain| *domain == ShowfileLoadDomain::Fx)
        .expect("fx domain present");
    let flows_pos = domains
        .iter()
        .position(|domain| *domain == ShowfileLoadDomain::Flows)
        .expect("flows domain present");
    let clips_pos = domains
        .iter()
        .position(|domain| *domain == ShowfileLoadDomain::Clips)
        .expect("clips domain present");
    let timecodes_timelines_pos = domains
        .iter()
        .position(|domain| *domain == ShowfileLoadDomain::TimecodesTimelines)
        .expect("timecodes-timelines domain present");

    assert!(
        cue_structure_pos < clips_pos,
        "cue-structure domain should run before clips"
    );
    assert!(fx_pos < clips_pos, "fx domain should run before clips");
    assert!(
        flows_pos < clips_pos,
        "flows domain should run before clips"
    );
    assert!(
        clips_pos < timecodes_timelines_pos,
        "clips domain should run before timecodes-timelines"
    );
}

#[test]
fn current_showfile_metadata_includes_versions_and_timestamp() {
    let metadata = current_showfile_metadata();

    assert_eq!(metadata.nightfall_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(metadata.showfile_version, CURRENT_SHOWFILE_VERSION);
    assert!(metadata.last_saved_unix_sec > 0);
}

/// Verifies a loaded draft remains dirty against the canonical saved snapshot.
#[test]
fn draft_snapshot_hash_differs_from_saved_clean_baseline() {
    let mut world = setup_world();
    let saved_snapshot = collect_snapshot(&mut world);
    let mut draft_snapshot = saved_snapshot.clone();
    draft_snapshot.variables.insert(
        "draft-only".to_string(),
        VariableValue::String("unsaved".to_string()),
    );
    let mut clean_hash = ShowfileCleanSnapshotHash::default();

    update_clean_snapshot_hash(&mut clean_hash, &saved_snapshot)
        .expect("update clean hash from saved snapshot");
    let draft_hash = hash_showfile_snapshot_with_metadata(&draft_snapshot, &clean_hash.metadata)
        .expect("hash draft snapshot");

    assert_ne!(clean_hash.hash, Some(draft_hash));
}

/// Verifies clean draft rewrites keep the saved metadata hash stable.
#[test]
fn clean_draft_snapshot_hash_matches_saved_clean_baseline() {
    let mut world = setup_world();
    let saved_snapshot = collect_snapshot(&mut world);
    let mut clean_hash = ShowfileCleanSnapshotHash::default();

    update_clean_snapshot_hash(&mut clean_hash, &saved_snapshot)
        .expect("update clean hash from saved snapshot");
    let mut clean_draft_snapshot = saved_snapshot.clone();
    clean_draft_snapshot.metadata = clean_hash.metadata.clone();
    let draft_hash =
        hash_showfile_snapshot_with_metadata(&clean_draft_snapshot, &clean_hash.metadata)
            .expect("hash clean draft snapshot");

    assert_eq!(clean_hash.hash, Some(draft_hash));
}

/// Verifies clean autosave promotes legacy metadata before draft normalization.
#[test]
fn clean_draft_autosave_promotes_legacy_metadata_baseline() {
    let mut world = setup_world();
    let snapshot = collect_snapshot(&mut world);
    let legacy_hash = hash_showfile_snapshot_with_metadata(&snapshot, &ShowfileMetadata::default())
        .expect("hash legacy clean baseline");
    let mut clean_hash = ShowfileCleanSnapshotHash {
        hash: Some(legacy_hash),
        metadata: ShowfileMetadata::default(),
    };

    normalize_clean_snapshot_hash_metadata(&mut clean_hash, &snapshot)
        .expect("promote clean metadata baseline");
    assert_eq!(
        clean_hash.metadata.showfile_version,
        CURRENT_SHOWFILE_VERSION
    );
    assert_ne!(clean_hash.hash, Some(legacy_hash));
    assert_eq!(
        clean_hash.hash,
        Some(
            hash_showfile_snapshot_with_metadata(&snapshot, &clean_hash.metadata)
                .expect("hash promoted clean baseline")
        )
    );
}

/// Verifies an unchecked legacy saved snapshot does not suppress its working draft.
#[test]
fn list_available_showfiles_exposes_draft_beside_legacy_saved_snapshot() {
    let root = tempfile::tempdir().expect("create showfile root");
    let show_dir = root.path().join("default.nightfall-show");
    let draft_dir = root.path().join("default.nightfall-show").join("draft");
    std::fs::create_dir_all(&show_dir).expect("create showfile dir");
    std::fs::create_dir_all(&draft_dir).expect("create draft dir");

    let mut world = setup_world();
    let saved_snapshot = collect_snapshot(&mut world);
    let legacy_value = legacy_master_snapshot_value(&saved_snapshot);
    let mut draft_snapshot = saved_snapshot;
    draft_snapshot.variables.insert(
        "draft-only".to_string(),
        VariableValue::String("unsaved".to_string()),
    );
    std::fs::write(
        show_dir.join(SHOWFILE_SNAPSHOT_FILENAME),
        serde_json::to_string(&legacy_value).expect("serialize legacy snapshot JSON"),
    )
    .expect("write legacy saved snapshot");
    std::fs::write(
        draft_dir.join(SHOWFILE_SNAPSHOT_FILENAME),
        serialize_showfile_snapshot_json(&draft_snapshot).expect("serialize draft snapshot"),
    )
    .expect("write current draft snapshot");

    let showfiles =
        list_available_showfiles_in_root(root.path()).expect("discover legacy saved showfile");

    assert_eq!(showfiles.len(), 1);
    assert_eq!(showfiles[0].name, "default");
    assert!(showfiles[0].draft.is_some());
}

/// Verifies named showfile folders use the nightfall-show extension.
#[test]
fn showfile_folder_name_accepts_simple_names() {
    assert_eq!(
        showfile_folder_name(None).expect("canonical folder name"),
        "default.nightfall-show"
    );
    assert_eq!(
        showfile_folder_name(Some("demo")).expect("named folder name"),
        "demo.nightfall-show"
    );
    assert_eq!(
        showfile_folder_name(Some("demo.nightfall-show")).expect("explicit show folder name"),
        "demo.nightfall-show"
    );
}

/// Verifies named showfile folders reject directory traversal.
#[test]
fn showfile_folder_name_rejects_path_segments() {
    assert!(showfile_folder_name(Some("../demo")).is_err());
    assert!(showfile_folder_name(Some("nested/demo")).is_err());
    assert!(showfile_folder_name(Some("nested\\demo")).is_err());
}

/// Verifies import paths from browser file inputs resolve relative to the showfile root.
#[test]
fn resolve_import_showfile_path_uses_showfile_root_for_relative_paths() {
    let showfile_root = std::env::temp_dir().join("nightfall-shows");

    assert_eq!(
        resolve_import_showfile_path(Path::new("sample.nightfall-show"), &showfile_root)
            .expect("relative show folder path should resolve"),
        showfile_root.join("sample.nightfall-show")
    );
    assert_eq!(
        resolve_import_showfile_path(
            Path::new("sample.nightfall-show/showfile.json"),
            &showfile_root
        )
        .expect("relative snapshot path should resolve"),
        showfile_root.join("sample.nightfall-show/showfile.json")
    );
}

/// Verifies explicit absolute import paths are preserved for native file pickers.
#[test]
fn resolve_import_showfile_path_preserves_absolute_paths() {
    let path = std::env::temp_dir().join("sample.nightfall-show");

    assert_eq!(
        resolve_import_showfile_path(&path, &std::env::temp_dir().join("nightfall-shows"))
            .expect("absolute show folder path should pass through"),
        path
    );
}

/// Verifies relative import paths cannot escape the showfile root.
#[test]
fn resolve_import_showfile_path_rejects_parent_segments() {
    let err = resolve_import_showfile_path(
        Path::new("../sample.nightfall-show"),
        &std::env::temp_dir().join("nightfall-shows"),
    )
    .expect_err("parent directory should be rejected");

    assert!(err.contains("invalid relative showfile import path"));
}

/// Verifies selective import can preserve custom timelines while replacing other definitions.
#[test]
fn merge_showfile_snapshots_skips_timelines_while_replacing_cues() {
    let mut world = setup_world();
    seed_world(&mut world);
    let mut current = collect_snapshot(&mut world);
    current.timelines[0].identifiers.label = "Custom timeline".to_string();

    let mut incoming = current.clone();
    incoming.timelines[0].identifiers.label = "Imported timeline".to_string();
    incoming.cues[0].identifiers.label = "Imported cue".to_string();

    let options = ShowfileImportOptions {
        cues: ShowfileImportPolicy::Replace,
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let merged =
        merge_showfile_snapshots(current, incoming, &options).expect("snapshots should merge");

    assert_eq!(merged.timelines[0].identifiers.label, "Custom timeline");
    assert_eq!(merged.cues[0].identifiers.label, "Imported cue");
}

/// Verifies overwrite removes current objects that are absent from the imported collection.
#[test]
fn merge_showfile_snapshots_overwrites_selected_object_type() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let mut incoming = current.clone();
    incoming.groups.clear();

    let options = ShowfileImportOptions {
        groups: ShowfileImportPolicy::Overwrite,
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let merged =
        merge_showfile_snapshots(current, incoming, &options).expect("snapshots should merge");

    assert!(merged.groups.is_empty());
}

/// Verifies master import policy is independent from group import policy.
#[test]
fn merge_showfile_snapshots_uses_separate_master_policy() {
    let mut world = setup_world();
    seed_world(&mut world);
    let mut current = collect_snapshot(&mut world);
    current.masters = vec![Master {
        identifiers: identifiers(701, "Current master"),
        kind: MasterKind::InhibitiveIntensity,
        target: MasterTarget::Fixtures(FixtureMasterTarget::All),
        mode: MasterMode::AlwaysOn,
        level_percent: 100.0,
    }];

    let mut incoming = current.clone();
    incoming.groups.clear();
    incoming.masters = vec![Master {
        identifiers: identifiers(702, "Imported master"),
        kind: MasterKind::InhibitiveIntensity,
        target: MasterTarget::Fixtures(FixtureMasterTarget::All),
        mode: MasterMode::AlwaysOn,
        level_percent: 50.0,
    }];

    let options = ShowfileImportOptions {
        groups: ShowfileImportPolicy::Skip,
        masters: ShowfileImportPolicy::Overwrite,
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let merged =
        merge_showfile_snapshots(current, incoming, &options).expect("snapshots should merge");

    assert_eq!(merged.masters.len(), 1);
    assert_eq!(merged.masters[0].identifiers.label, "Imported master");
    assert!(!merged.groups.is_empty());
}

/// Verifies merge rejects imported objects that collide by numeric ID.
#[test]
fn merge_showfile_snapshots_rejects_duplicate_ids() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let mut incoming = current.clone();
    let mut colliding_cue = incoming.cues[0].clone();
    colliding_cue.identifiers = identifiers(colliding_cue.identifiers.id, "colliding-cue");
    colliding_cue.identifiers.uid = Uuid::new_v4();
    incoming.cues.push(colliding_cue);

    let err = merge_showfile_snapshots(current, incoming, &ShowfileImportOptions::default())
        .expect_err("duplicate cue IDs should be rejected");

    assert!(err.contains("cannot import cues"));
}

/// Verifies skipped object types are not validated during selective import.
#[test]
fn merge_showfile_snapshots_skip_ignores_existing_duplicate_ids() {
    let mut world = setup_world();
    seed_world(&mut world);
    let mut current = collect_snapshot(&mut world);
    let incoming = current.clone();
    let mut colliding_cue = current.cues[0].clone();
    colliding_cue.identifiers = identifiers(colliding_cue.identifiers.id, "existing-collision");
    colliding_cue.identifiers.uid = Uuid::new_v4();
    current.cues.push(colliding_cue);

    let options = ShowfileImportOptions {
        cues: ShowfileImportPolicy::Skip,
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let merged =
        merge_showfile_snapshots(current.clone(), incoming, &options).expect("merge succeeds");

    assert_eq!(merged.cues.len(), current.cues.len());
}

/// Verifies imported resolved FX module selections retarget to current fixture UUIDs.
#[test]
fn merge_showfile_snapshots_skip_fixtures_retargets_fx_module_selection_by_id() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let current_fixture = current.fixtures[0].clone();
    let incoming_fixture_uid = Uuid::new_v4();

    let mut incoming = current.clone();
    incoming.fixtures = vec![Fixture {
        identifiers: Identifiers {
            id: current_fixture.identifiers.id,
            uid: incoming_fixture_uid,
            label: current_fixture.identifiers.label.clone(),
        },
        ..current_fixture.clone()
    }];
    incoming.fx_module = vec![StoredFxModule {
        identifiers: identifiers(900, "Imported module"),
        module_name: "hook-riser".to_string(),
        selection: SpatialSelection::identity(SelectionExpr::Resolved(vec![FixtureRef {
            fixture_uid: incoming_fixture_uid,
            index: Some(1),
        }])),
        config: HashMap::new(),
    }];

    let options = ShowfileImportOptions {
        fixtures: ShowfileImportPolicy::Skip,
        fx_module: ShowfileImportPolicy::Overwrite,
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let merged = merge_showfile_snapshots(current, incoming, &options).expect("merge succeeds");

    let SelectionExpr::Resolved(fixtures) = &merged.fx_module[0].selection.source else {
        panic!("selection should remain resolved");
    };
    assert_eq!(fixtures[0].fixture_uid, current_fixture.identifiers.uid);
}

/// Verifies imported resolved FX module selections retarget union branch UUIDs.
#[test]
fn merge_showfile_snapshots_skip_fixtures_retargets_fx_module_union_selection_by_id() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let current_fixture = current.fixtures[0].clone();
    let incoming_fixture_uid = Uuid::new_v4();

    let mut incoming = current.clone();
    incoming.fixtures = vec![Fixture {
        identifiers: Identifiers {
            id: current_fixture.identifiers.id,
            uid: incoming_fixture_uid,
            label: current_fixture.identifiers.label.clone(),
        },
        ..current_fixture.clone()
    }];
    incoming.fx_module = vec![StoredFxModule {
        identifiers: identifiers(903, "Imported union module"),
        module_name: "hook-riser".to_string(),
        selection: SpatialSelection {
            source: SelectionExpr::Resolved(Vec::new()),
            clauses: Vec::new(),
            union: vec![SpatialSelection::identity(SelectionExpr::Resolved(vec![
                FixtureRef {
                    fixture_uid: incoming_fixture_uid,
                    index: Some(1),
                },
            ]))],
        },
        config: HashMap::new(),
    }];

    let options = ShowfileImportOptions {
        fixtures: ShowfileImportPolicy::Skip,
        fx_module: ShowfileImportPolicy::Overwrite,
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let merged = merge_showfile_snapshots(current, incoming, &options).expect("merge succeeds");

    let SelectionExpr::Resolved(fixtures) = &merged.fx_module[0].selection.union[0].source else {
        panic!("union branch selection should remain resolved");
    };
    assert_eq!(fixtures[0].fixture_uid, current_fixture.identifiers.uid);
}

/// Verifies imported resolved FX selections retarget to current fixture UUIDs.
#[test]
fn merge_showfile_snapshots_skip_fixtures_retargets_fx_selection_by_id() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let current_fixture = current.fixtures[0].clone();
    let incoming_fixture_uid = Uuid::new_v4();

    let mut incoming = current.clone();
    incoming.fixtures = vec![Fixture {
        identifiers: Identifiers {
            id: current_fixture.identifiers.id,
            uid: incoming_fixture_uid,
            label: current_fixture.identifiers.label.clone(),
        },
        ..current_fixture.clone()
    }];
    incoming.fx = vec![Fx {
        identifiers: identifiers(901, "Imported fx"),
        selection: SpatialSelection::identity(SelectionExpr::Resolved(vec![FixtureRef {
            fixture_uid: incoming_fixture_uid,
            index: Some(1),
        }])),
        attributes: HashMap::new(),
        timebase: Default::default(),
    }];

    let options = ShowfileImportOptions {
        fixtures: ShowfileImportPolicy::Skip,
        fx: ShowfileImportPolicy::Overwrite,
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let merged = merge_showfile_snapshots(current, incoming, &options).expect("merge succeeds");

    let SelectionExpr::Resolved(fixtures) = &merged.fx[0].selection.source else {
        panic!("selection should remain resolved");
    };
    assert_eq!(fixtures[0].fixture_uid, current_fixture.identifiers.uid);
}

/// Verifies imported stable group refs retarget to current group UUIDs.
#[test]
fn merge_showfile_snapshots_skip_groups_retargets_fx_selection_by_id() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let current_group = current.groups[0].clone();
    let incoming_group_uid = Uuid::new_v4();

    let mut incoming = current.clone();
    incoming.groups = vec![Group {
        identifiers: Identifiers {
            id: current_group.identifiers.id,
            uid: incoming_group_uid,
            label: current_group.identifiers.label.clone(),
        },
        ..current_group.clone()
    }];
    incoming.fx = vec![Fx {
        identifiers: identifiers(904, "Imported group fx"),
        selection: SpatialSelection::identity(SelectionExpr::Group(GroupRefExpr::ByUid {
            uid: incoming_group_uid,
        })),
        attributes: HashMap::new(),
        timebase: Default::default(),
    }];
    incoming.sequences[0].setup_cue.instructions = vec![BoundAssertionSet {
        selection: SpatialSelection::identity(SelectionExpr::Group(GroupRefExpr::ByUid {
            uid: incoming_group_uid,
        })),
        assertions: AssertionSet::default(),
    }];

    let options = ShowfileImportOptions {
        groups: ShowfileImportPolicy::Skip,
        fx: ShowfileImportPolicy::Overwrite,
        sequences: ShowfileImportPolicy::Overwrite,
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let merged = merge_showfile_snapshots(current, incoming, &options).expect("merge succeeds");

    let SelectionExpr::Group(GroupRefExpr::ByUid { uid }) = &merged.fx[0].selection.source else {
        panic!("selection should remain a stable group UID ref");
    };
    assert_eq!(*uid, current_group.identifiers.uid);
    assert_eq!(
        merged.sequences[0].setup_cue.instructions[0]
            .selection
            .source,
        SelectionExpr::Group(GroupRefExpr::ByUid {
            uid: current_group.identifiers.uid,
        })
    );
}

/// Verifies imported Blueprint applications retarget when definitions resolve by current ID.
#[test]
fn merge_showfile_snapshots_skip_blueprints_retargets_cue_references_by_id() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let current_blueprint = current.blueprints[0].clone();
    let incoming_blueprint_uid = Uuid::new_v4();

    let mut incoming = current.clone();
    incoming.blueprints = vec![Blueprint {
        identifiers: Identifiers {
            id: current_blueprint.identifiers.id,
            uid: incoming_blueprint_uid,
            label: current_blueprint.identifiers.label.clone(),
        },
        ..current_blueprint
    }];
    incoming.cues[0].instructions = vec![BoundAssertionSet {
        selection: SpatialSelection::default(),
        assertions: AssertionSet {
            blueprint_application: Some(BlueprintApplication::new(
                incoming_blueprint_uid,
                BlueprintSelector::Category(Attribute::Red.category()),
            )),
            ..Default::default()
        },
    }];

    let options = ShowfileImportOptions {
        blueprints: ShowfileImportPolicy::Skip,
        cues: ShowfileImportPolicy::Overwrite,
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let merged = merge_showfile_snapshots(current.clone(), incoming, &options)
        .expect("Blueprint reference import should succeed");

    assert_eq!(
        merged.cues[0].instructions[0]
            .assertions
            .blueprint_application
            .as_ref()
            .map(|application| application.blueprint_uid),
        Some(current.blueprints[0].identifiers.uid),
    );
}

/// Verifies imported authored group IDs normalize against the merged group definitions.
#[test]
fn merge_showfile_snapshots_stabilizes_authored_group_ids() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let current_group = current.groups[0].clone();

    let mut incoming = current.clone();
    incoming.fx = vec![Fx {
        identifiers: identifiers(905, "Imported authored group fx"),
        selection: SpatialSelection::identity(SelectionExpr::Group(GroupRefExpr::ById(
            current_group.identifiers.id,
        ))),
        attributes: HashMap::new(),
        timebase: Default::default(),
    }];

    let options = ShowfileImportOptions {
        groups: ShowfileImportPolicy::Skip,
        fx: ShowfileImportPolicy::Overwrite,
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let merged = merge_showfile_snapshots(current, incoming, &options).expect("merge succeeds");

    assert_eq!(
        merged.fx[0].selection.source,
        SelectionExpr::Group(GroupRefExpr::ByUid {
            uid: current_group.identifiers.uid,
        })
    );
}

/// Verifies imported resolved flow selections retarget to current fixture UUIDs.
#[test]
fn merge_showfile_snapshots_skip_fixtures_retargets_flow_selection_by_id() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let current_fixture = current.fixtures[0].clone();
    let incoming_fixture_uid = Uuid::new_v4();

    let mut incoming = current.clone();
    incoming.fixtures = vec![Fixture {
        identifiers: Identifiers {
            id: current_fixture.identifiers.id,
            uid: incoming_fixture_uid,
            label: current_fixture.identifiers.label.clone(),
        },
        ..current_fixture.clone()
    }];
    incoming.flows = vec![FlowDefinition {
        identifiers: identifiers(902, "Imported flow"),
        nodes: vec![FlowNodeDefinition {
            node_id: 1,
            kind: "constant_selection".to_string(),
            label: "Imported selection".to_string(),
            ports: vec![FlowPortDefinition {
                port_id: 1,
                name: "Selection".to_string(),
                direction: FlowPortDirection::Input,
                port_type: FlowPortType::Selection,
                is_optional: false,
                default_value: Some(FlowValue::Selection(SpatialSelection::identity(
                    SelectionExpr::Resolved(vec![FixtureRef {
                        fixture_uid: incoming_fixture_uid,
                        index: Some(1),
                    }]),
                ))),
                enum_options: None,
            }],
            position: None,
        }],
        ..Default::default()
    }];

    let options = ShowfileImportOptions {
        fixtures: ShowfileImportPolicy::Skip,
        flows: ShowfileImportPolicy::Overwrite,
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let merged = merge_showfile_snapshots(current, incoming, &options).expect("merge succeeds");

    let Some(FlowValue::Selection(selection)) = &merged.flows[0].nodes[0].ports[0].default_value
    else {
        panic!("flow port should keep selection default");
    };
    let SelectionExpr::Resolved(fixtures) = &selection.source else {
        panic!("selection should remain resolved");
    };
    assert_eq!(fixtures[0].fixture_uid, current_fixture.identifiers.uid);
}

/// Verifies merge keeps current UUID matches while replace updates those objects.
#[test]
fn merge_showfile_snapshots_replace_updates_uuid_matches() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let mut incoming = current.clone();
    incoming.cues[0].identifiers.label = "Imported cue".to_string();

    let merge_options = ShowfileImportOptions {
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let merged = merge_showfile_snapshots(current.clone(), incoming.clone(), &merge_options)
        .expect("snapshots should merge");
    assert_ne!(merged.cues[0].identifiers.label, "Imported cue");

    let replace_options = ShowfileImportOptions {
        cues: ShowfileImportPolicy::Replace,
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let replaced = merge_showfile_snapshots(current, incoming, &replace_options)
        .expect("snapshots should replace matching cues");
    assert_eq!(replaced.cues[0].identifiers.label, "Imported cue");
}

/// Verifies unsupported policies are rejected for file-backed FX modules.
#[test]
fn merge_showfile_snapshots_rejects_fx_module_merge_policy() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let incoming = current.clone();

    let options = ShowfileImportOptions {
        fx_module: ShowfileImportPolicy::Merge,
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let err = merge_showfile_snapshots(current, incoming, &options)
        .expect_err("fx modules should reject merge");

    assert!(err.contains("fx modules import policy Merge is not supported"));
}

/// Verifies importing the same plain route lists does not duplicate entries.
#[test]
fn merge_showfile_snapshots_deduplicates_plain_route_lists() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let incoming = current.clone();

    let options = ShowfileImportOptions {
        timelines: ShowfileImportPolicy::Skip,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    let merged =
        merge_showfile_snapshots(current.clone(), incoming, &options).expect("merge succeeds");

    assert_eq!(merged.routes.input.len(), current.routes.input.len());
    assert_eq!(merged.routes.output.len(), current.routes.output.len());
    assert_eq!(merged.routes.disabled.len(), current.routes.disabled.len());
}

/// Verifies imported timeline audio is copied from the source show-data directory.
#[test]
fn prepare_imported_showfile_assets_copies_selected_timeline_audio() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let mut incoming = current.clone();
    let timeline_uid = incoming.timelines[0].identifiers().uid;
    let relative_audio_path = format!("{}/{}/track.wav", TIMELINE_AUDIO_DIR, timeline_uid.simple());
    incoming.timelines[0].audio_path = relative_audio_path.clone();

    let temp_root = std::env::temp_dir().join(format!(
        "nightfall-showfile-import-audio-{}",
        Uuid::new_v4().simple()
    ));
    let source_show_data_dir = temp_root.join("source-show-data");
    let current_show_data_dir = temp_root.join("current-show-data");
    let source_audio_path = source_show_data_dir.join(&relative_audio_path);
    std::fs::create_dir_all(source_audio_path.parent().expect("audio parent"))
        .expect("create source audio directory");
    std::fs::write(&source_audio_path, b"audio").expect("write source audio");

    let options = ShowfileImportOptions {
        timelines: ShowfileImportPolicy::Overwrite,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    prepare_imported_showfile_assets(
        &incoming,
        &current,
        &options,
        &source_show_data_dir.join("showfile.json"),
        &ShowAssets::at(&current_show_data_dir),
    )
    .expect("audio assets should copy");

    assert_eq!(
        std::fs::read(current_show_data_dir.join(relative_audio_path)).expect("read copied audio"),
        b"audio"
    );

    std::fs::remove_dir_all(temp_root).expect("remove temp test directory");
}

/// Verifies imported assets resolve relative to a dropped show folder.
#[test]
fn prepare_imported_showfile_assets_accepts_show_folder_import_path() {
    let mut world = setup_world();
    seed_world(&mut world);
    let current = collect_snapshot(&mut world);
    let mut incoming = current.clone();
    let timeline_uid = incoming.timelines[0].identifiers().uid;
    let relative_audio_path = format!(
        "{}/{}/folder-track.wav",
        TIMELINE_AUDIO_DIR,
        timeline_uid.simple()
    );
    incoming.timelines[0].audio_path = relative_audio_path.clone();

    let temp_root = std::env::temp_dir().join(format!(
        "nightfall-showfile-import-folder-audio-{}",
        Uuid::new_v4().simple()
    ));
    let source_show_data_dir = temp_root.join("sample.nightfall-show");
    let current_show_data_dir = temp_root.join("default.nightfall-show");
    let source_audio_path = source_show_data_dir.join(&relative_audio_path);
    std::fs::create_dir_all(source_audio_path.parent().expect("audio parent"))
        .expect("create source audio directory");
    std::fs::write(&source_audio_path, b"folder-audio").expect("write source audio");

    let options = ShowfileImportOptions {
        timelines: ShowfileImportPolicy::Overwrite,
        timecodes: ShowfileImportPolicy::Skip,
        ..Default::default()
    };
    prepare_imported_showfile_assets(
        &incoming,
        &current,
        &options,
        &source_show_data_dir,
        &ShowAssets::at(&current_show_data_dir),
    )
    .expect("audio assets should copy from folder import");

    assert_eq!(
        std::fs::read(current_show_data_dir.join(relative_audio_path)).expect("read copied audio"),
        b"folder-audio"
    );

    std::fs::remove_dir_all(temp_root).expect("remove temp test directory");
}

/// Verifies showfile snapshots retain tracks even when they have no items yet.
#[test]
fn collect_snapshot_preserves_empty_timeline_tracks() {
    let mut world = setup_world();
    seed_world(&mut world);
    {
        let mut timeline_provider = world.resource_mut::<DataProvider<Timeline>>();
        let mut timeline = (*timeline_provider
            .from_id(10)
            .expect("timeline should exist"))
        .clone();
        timeline.tracks = vec![
            Track {
                id: "empty-track-a".to_string(),
                label: "Empty Track A".to_string(),
                muted: false,
                solo: false,
                actions: Vec::new(),
                automation_lanes: Vec::new(),
            },
            Track {
                id: "empty-track-b".to_string(),
                label: "Empty Track B".to_string(),
                muted: true,
                solo: false,
                actions: Vec::new(),
                automation_lanes: Vec::new(),
            },
        ];
        timeline_provider
            .add(timeline)
            .expect("timeline should be updated");
    }

    let snapshot = collect_snapshot(&mut world);
    let timeline = snapshot
        .timelines
        .iter()
        .find(|timeline| timeline.identifiers.id == 10)
        .expect("timeline should be snapshotted");

    assert_eq!(timeline.tracks.len(), 2);
    assert_eq!(timeline.tracks[0].id, "empty-track-a");
    assert_eq!(timeline.tracks[1].id, "empty-track-b");
    assert!(timeline.tracks.iter().all(|track| track.actions.is_empty()));
}

#[test]
fn save_showfile_event_emits_success_result_and_toast() {
    let mut app = App::new();
    app.add_message::<CommandResult>();
    app.add_message::<CommandReply>();
    app.add_message::<FinishedCommand>();
    app.add_message::<CommandNoticeReply>();
    app.init_resource::<CommandTracker>();
    app.add_message::<UiNotification>();
    let correlation_id = Uuid::new_v4();
    let event = CommandEnvelope::with_context(
        correlation_id.into(),
        correlation_id.into(),
        CommandOrigin::WebUi,
        ReplyTarget::Detached,
        ShowfileCommand::SaveShowfile,
    );
    app.world_mut()
        .resource_mut::<CommandTracker>()
        .register_context(
            correlation_id.into(),
            correlation_id.into(),
            CommandOrigin::WebUi,
            ReplyTarget::Detached,
        )
        .expect("save command should register");

    app.world_mut()
        .run_system_once(
            move |mut responder: CommandResponder,
                  mut ui_notifications: MessageWriter<UiNotification>| {
                write_showfile_saved_feedback(
                    event.command_id,
                    &mut responder,
                    &mut ui_notifications,
                );
            },
        )
        .expect("run save feedback system");

    let results: Vec<_> = app
        .world_mut()
        .resource_mut::<Messages<CommandResult>>()
        .drain()
        .collect();
    assert!(
        results.iter().any(|result| {
            result.command_id == correlation_id.into()
                && matches!(result.outcome, CommandOutcome::Succeeded { .. })
        }),
        "expected save showfile success command result"
    );

    let ui_notifications: Vec<_> = app
        .world_mut()
        .resource_mut::<Messages<UiNotification>>()
        .drain()
        .collect();
    assert!(
        ui_notifications.iter().any(|notification| {
            matches!(
                notification,
                UiNotification::ShowToast {
                    level: ToastLevel::Success,
                    message,
                    ..
                } if message == "Showfile saved"
            )
        }),
        "expected save showfile success toast"
    );
}

#[test]
fn new_showfile_event_is_deferred_when_swap_request_resource_exists() {
    let mut world = setup_world();
    world.insert_resource(crate::PendingWorldSwapRequest::default());
    world.insert_resource(Messages::<CommandEnvelope<ShowfileCommand>>::default());

    let correlation_id = Uuid::new_v4();
    world
        .resource_mut::<Messages<CommandEnvelope<ShowfileCommand>>>()
        .write(CommandEnvelope::with_context(
            correlation_id.into(),
            correlation_id.into(),
            CommandOrigin::WebUi,
            ReplyTarget::Detached,
            ShowfileCommand::NewShowfile,
        ));

    world
        .run_system_once(handle_events)
        .expect("run showfile handler");

    let queued = world
        .resource_mut::<crate::PendingWorldSwapRequest>()
        .take_requests();
    assert_eq!(
        queued,
        vec![crate::PendingWorldSwap::NewShowfile {
            correlation_id,
            showfile_name: None,
            include_sample_data: false,
        }]
    );
}

/// Verifies named new-show commands defer through the world swap queue with their name.
#[test]
fn named_new_showfile_event_is_deferred_when_swap_request_resource_exists() {
    let mut world = setup_world();
    world.insert_resource(crate::PendingWorldSwapRequest::default());
    world.insert_resource(Messages::<CommandEnvelope<ShowfileCommand>>::default());

    let correlation_id = Uuid::new_v4();
    world
        .resource_mut::<Messages<CommandEnvelope<ShowfileCommand>>>()
        .write(CommandEnvelope::with_context(
            correlation_id.into(),
            correlation_id.into(),
            CommandOrigin::WebUi,
            ReplyTarget::Detached,
            ShowfileCommand::NewNamedShowfile(nightfall_showfile::NewShowfileOptions {
                name: "demo".to_string(),
                include_sample_data: true,
            }),
        ));

    world
        .run_system_once(handle_events)
        .expect("run showfile handler");

    let queued = world
        .resource_mut::<crate::PendingWorldSwapRequest>()
        .take_requests();
    assert_eq!(
        queued,
        vec![crate::PendingWorldSwap::NewShowfile {
            correlation_id,
            showfile_name: Some("demo".to_string()),
            include_sample_data: true,
        }]
    );
}

/// Verifies load commands defer through the world swap queue with their optional name.
#[test]
fn load_showfile_event_is_deferred_when_swap_request_resource_exists() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let mut world = setup_world();
    world.insert_resource(crate::PendingWorldSwapRequest::default());
    world.insert_resource(Messages::<CommandEnvelope<ShowfileCommand>>::default());

    let correlation_id = Uuid::new_v4();
    world
        .resource_mut::<Messages<CommandEnvelope<ShowfileCommand>>>()
        .write(CommandEnvelope::with_context(
            correlation_id.into(),
            correlation_id.into(),
            CommandOrigin::WebUi,
            ReplyTarget::Detached,
            ShowfileCommand::LoadNamedShowfile("demo".to_string()),
        ));

    world
        .run_system_once(handle_events)
        .expect("run showfile handler");

    let queued = world
        .resource_mut::<crate::PendingWorldSwapRequest>()
        .take_requests();
    assert_eq!(
        queued,
        vec![crate::PendingWorldSwap::LoadShowfile {
            correlation_id,
            showfile_name: Some("demo".to_string()),
            source: showfile_dir_path(Some("demo")).unwrap(),
        }]
    );
}

/// Verifies draft load commands defer through the same world swap queue as saved loads.
#[test]
fn load_draft_showfile_event_is_deferred_when_swap_request_resource_exists() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let mut world = setup_world();
    world.insert_resource(crate::PendingWorldSwapRequest::default());
    world.insert_resource(Messages::<CommandEnvelope<ShowfileCommand>>::default());

    let correlation_id = Uuid::new_v4();
    world
        .resource_mut::<Messages<CommandEnvelope<ShowfileCommand>>>()
        .write(CommandEnvelope::with_context(
            correlation_id.into(),
            correlation_id.into(),
            CommandOrigin::WebUi,
            ReplyTarget::Detached,
            ShowfileCommand::LoadDraftShowfile("demo".to_string()),
        ));

    world
        .run_system_once(handle_events)
        .expect("run showfile handler");

    let queued = world
        .resource_mut::<crate::PendingWorldSwapRequest>()
        .take_requests();
    assert_eq!(
        queued,
        vec![crate::PendingWorldSwap::LoadShowfile {
            correlation_id,
            showfile_name: Some("demo".to_string()),
            source: showfile_draft_dir_path(Some("demo")).unwrap(),
        }]
    );
}

/// Verifies direct saved loads succeed even when rebuildable manifest repair fails.
#[test]
fn load_showfile_event_emits_success_result_after_direct_load() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create showfile root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();

    let tour_dir = root.path().join("shows").join("tour.nightfall-show");
    let mut snapshot_world = setup_world();
    let snapshot = collect_snapshot(&mut snapshot_world);
    let saved_id = store_test_revision(&tour_dir, &snapshot);

    let mut world = setup_world();
    world.insert_resource(Messages::<CommandEnvelope<ShowfileCommand>>::default());
    let command_id = submit_showfile_command(
        &mut world,
        ShowfileCommand::LoadNamedShowfile("tour".to_string()),
    );

    world
        .run_system_once(handle_events)
        .expect("run showfile handler");

    let results: Vec<_> = world
        .resource_mut::<Messages<CommandResult>>()
        .drain()
        .collect();
    assert!(
        results.iter().any(|result| {
            result.command_id == command_id
                && matches!(result.outcome, CommandOutcome::Succeeded { .. })
        }),
        "expected load showfile success command result"
    );
    assert_eq!(
        open::open_storage(&tour_dir)
            .unwrap()
            .saved()
            .collect::<Vec<_>>(),
        [saved_id.as_str()],
        "opening a show should not add or change a save"
    );
    assert!(
        root.path()
            .join("shows")
            .join("tour.nightfall-show")
            .join("draft")
            .join(SHOWFILE_MANIFEST_FILENAME)
            .is_file(),
        "saved load should still create a valid working draft manifest"
    );

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Waits for the running background write and records its result, like the frames after it do.
fn finish_showfile_write(world: &mut World) {
    world
        .run_system_once(|mut saver: background::ShowfileSaver| saver.finish())
        .expect("finish showfile write");
}

/// Returns whether a background write is running or waiting to be recorded.
fn showfile_write_is_active(world: &World) -> bool {
    world.resource::<BackgroundShowfileWrite>().is_active()
}

/// Returns the commands that succeeded since the last call.
fn drain_succeeded_commands(world: &mut World) -> Vec<CommandId> {
    world
        .resource_mut::<Messages<CommandResult>>()
        .drain()
        .filter(|result| matches!(result.outcome, CommandOutcome::Succeeded { .. }))
        .map(|result| result.command_id)
        .collect()
}

/// Builds a world with the show "Tour" open in its working draft.
fn setup_open_tour() -> World {
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    std::fs::create_dir_all(&draft).unwrap();
    nightfall::set_active_show_data_dir(draft);
    let mut world = setup_world();
    world.insert_resource(Messages::<CommandEnvelope<ShowfileCommand>>::default());
    world
        .resource_mut::<CurrentShowfile>()
        .set_name(Some("Tour"))
        .unwrap();
    world
}

/// Sets a text variable, as an edit that a save has to pick up.
fn edit_show(world: &World, value: &str) {
    world
        .resource::<GlobalVariables>()
        .set("edit", VariableValue::String(value.to_string()));
}

/// Reads the edit that [`edit_show`] made from a show folder.
fn stored_edit(folder: &Path) -> Option<String> {
    match read_showfile_snapshot_from_path(folder)
        .unwrap()
        .variables
        .remove("edit")
    {
        Some(VariableValue::String(value)) => Some(value),
        _ => None,
    }
}

/// A draft saved under another name includes edits made since the last autosave.
/// The new show keeps its files even after the original show is removed.
#[test]
fn named_draft_keeps_current_edits_and_its_own_files() {
    let (_guard, _root) = managed_show_fixture();
    let mut world = setup_open_tour();
    let original = showfile_dir_path(Some("Tour")).unwrap();
    let source = draft_dir_in_show(&original);
    edit_show(&world, "earlier");
    save_managed_show("Tour", &collect_snapshot(&mut world));
    let file = "fixtures/spot.gdtf";
    ShowAssets::at(&source).add(file, &b"profile"[..]).unwrap();

    edit_show(&world, "latest");
    let command = submit_showfile_command(
        &mut world,
        ShowfileCommand::SaveNamedDraftShowfile("Rehearsal".into()),
    );
    world.run_system_once(handle_events).unwrap();
    assert_eq!(drain_succeeded_commands(&mut world), [command]);
    let rehearsal = showfile_dir_path(Some("Rehearsal")).unwrap();
    assert!(nightfall_showfile_storage::ShowStorage::is_show(&rehearsal));
    let copy = draft_dir_in_show(&rehearsal);
    assert_eq!(nightfall::active_show_data_dir().as_ref(), Some(&source));
    assert_eq!(world.resource::<CurrentShowfile>().name(), Some("Tour"));
    assert_eq!(stored_edit(&source).as_deref(), Some("earlier"));
    edit_show(&world, "later");
    world
        .run_system_once(|mut draft: OpenShowDraft| draft.save_if_dirty())
        .unwrap()
        .unwrap();
    assert_eq!(stored_edit(&source).as_deref(), Some("later"));
    std::fs::remove_dir_all(original).unwrap();
    assert_eq!(stored_edit(&copy).as_deref(), Some("latest"));
    assert_eq!(
        std::fs::read(ShowAssets::at(&copy).path(file).unwrap()).unwrap(),
        b"profile"
    );

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A failed Save As must preserve the destination's unsaved edits and leave the
/// original show open. Only a successful retry switches to the local copy.
#[test]
fn save_as_leaves_failover_storage_only_after_the_save_succeeds() {
    let (_guard, _root) = managed_show_fixture();
    nightfall::set_show_storage_failover(true);
    let mut world = setup_open_tour();
    let original = showfile_draft_dir_path(Some("Tour")).unwrap();
    let target = library_showfile_dir_path(Some("Festival")).unwrap();
    let existing = draft_dir_in_show(&target);
    edit_show(&world, "unsaved destination edit");
    let snapshot = collect_snapshot(&mut world);
    let hash = hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata).unwrap();
    write_showfile_snapshot_with_manifest_to_dir(&snapshot, &existing, hash, None).unwrap();
    // Let the draft finish, then fail when the save needs the revisions folder.
    std::fs::write(target.join("revisions"), b"blocked").unwrap();
    let pending = AssetUpload::begin();
    edit_show(&world, "latest");
    let save_as = ShowfileCommand::SaveNamedShowfile("Festival".into());
    submit_showfile_command(&mut world, save_as.clone());
    world.run_system_once(handle_events).unwrap();
    assert!(drain_succeeded_commands(&mut world).is_empty());
    assert_eq!(nightfall::active_show_data_dir().as_ref(), Some(&original));
    assert_eq!(
        stored_edit(&existing).as_deref(),
        Some("unsaved destination edit")
    );
    assert!(nightfall::show_storage_is_failover());
    assert_eq!(world.resource::<CurrentShowfile>().name(), Some("Tour"));
    let file = "fixtures/spot.gdtf";
    pending
        .with_assets(|assets| assets.add(file, &b"profile"[..]))
        .unwrap();
    assert!(ShowAssets::at(&original).contains(file));

    std::fs::remove_file(target.join("revisions")).unwrap();
    world
        .resource_mut::<Messages<CommandEnvelope<ShowfileCommand>>>()
        .clear();
    let retry = submit_showfile_command(&mut world, save_as);
    world.run_system_once(handle_events).unwrap();
    assert_eq!(drain_succeeded_commands(&mut world), [retry]);
    assert!(!nightfall::show_storage_is_failover());
    assert_eq!(
        nightfall::active_show_data_dir(),
        Some(draft_dir_in_show(&target))
    );
    assert_eq!(stored_edit(&target).as_deref(), Some("latest"));
    assert!(ShowAssets::open_show().unwrap().contains(file));

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A save writes the show as it was when the command ran, and answers the command only once the
/// files are written. An edit made in between stays unsaved, so the next draft save keeps it.
#[test]
fn background_save_captures_the_show_and_answers_after_writing() {
    let (_guard, _root) = managed_show_fixture();
    let mut world = setup_open_tour();
    let saved = showfile_dir_path(Some("Tour")).unwrap();
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();

    edit_show(&world, "saved");
    let save = submit_showfile_command(&mut world, ShowfileCommand::SaveShowfile);
    world.run_system_once(handle_events).unwrap();
    assert!(showfile_write_is_active(&world));
    assert!(drain_succeeded_commands(&mut world).is_empty());
    edit_show(&world, "later");
    finish_showfile_write(&mut world);
    assert_eq!(drain_succeeded_commands(&mut world), [save]);
    assert_eq!(stored_edit(&saved).as_deref(), Some("saved"));

    world
        .run_system_once(|mut draft: OpenShowDraft| draft.start_saving_if_dirty())
        .unwrap();
    finish_showfile_write(&mut world);
    assert_eq!(stored_edit(&draft).as_deref(), Some("later"));
    assert_eq!(stored_edit(&saved).as_deref(), Some("saved"));

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A save that leaves a file out tells the operator, after the message that the show was saved. That
/// holds for a save in the background and for one under a new name.
#[cfg(unix)]
#[test]
fn saves_report_files_they_left_out() {
    let (_guard, _root) = managed_show_fixture();
    let mut world = setup_open_tour();
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    std::fs::create_dir_all(draft.join("fixtures")).unwrap();
    std::fs::write(draft.join("fixtures/spot: v2.gdtf"), b"profile").unwrap();

    for (command, background) in [
        (ShowfileCommand::SaveShowfile, true),
        (ShowfileCommand::SaveNamedShowfile("Festival".into()), false),
    ] {
        let save = submit_showfile_command(&mut world, command);
        world.run_system_once(handle_events).unwrap();
        assert_eq!(showfile_write_is_active(&world), background);
        finish_showfile_write(&mut world);

        assert_eq!(drain_succeeded_commands(&mut world), [save]);
        let toasts: Vec<_> = world
            .resource_mut::<Messages<UiNotification>>()
            .drain()
            .filter_map(|notification| match notification {
                UiNotification::ShowToast { message, .. } => Some(message),
                _ => None,
            })
            .collect();
        assert_eq!(toasts.len(), 2, "{toasts:?}");
        assert_eq!(toasts[0], "Showfile saved");
        assert!(toasts[1].contains("fixtures/spot: v2.gdtf"));
        // Each run of the system here reads every command that is still queued.
        world
            .resource_mut::<Messages<CommandEnvelope<ShowfileCommand>>>()
            .clear();
    }

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Files added, replaced or removed while a save runs wait for their turn. None of the changes is
/// lost, and the next save stores them.
#[test]
fn files_changed_during_a_save_are_kept() {
    let (_guard, _root) = managed_show_fixture();
    let mut world = setup_open_tour();
    let saved = showfile_dir_path(Some("Tour")).unwrap();
    let files = ShowAssets::open_show().unwrap();
    for name in ["kept", "replaced", "removed"] {
        files
            .add(&format!("fx-modules/{name}.wasm"), name.as_bytes())
            .unwrap();
    }

    submit_showfile_command(&mut world, ShowfileCommand::SaveShowfile);
    world.run_system_once(handle_events).unwrap();
    files.add("fx-modules/added.wasm", &b"added"[..]).unwrap();
    files
        .add("fx-modules/replaced.wasm", &b"newer contents"[..])
        .unwrap();
    assert!(files.remove("fx-modules/removed.wasm").unwrap());
    finish_showfile_write(&mut world);

    let expected = [
        ("added.wasm", "added"),
        ("kept.wasm", "kept"),
        ("replaced.wasm", "newer contents"),
    ]
    .map(|(name, text)| (name.to_string(), text.to_string()));
    assert_eq!(file_texts(&files, "fx-modules"), expected);

    submit_showfile_command(&mut world, ShowfileCommand::SaveShowfile);
    world.run_system_once(handle_events).unwrap();
    finish_showfile_write(&mut world);
    assert_eq!(file_texts(&files, "fx-modules"), expected);
    let (storage, newest) = open::selected(&saved).unwrap().unwrap();
    let names: Vec<_> = storage.manifest(&newest).unwrap().assets.keys().collect();
    assert_eq!(
        names,
        [
            "fx-modules/added.wasm",
            "fx-modules/kept.wasm",
            "fx-modules/replaced.wasm"
        ]
    );

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A library file that changes right after a save starts doesn't change the copy the save makes.
#[test]
fn background_saves_copy_library_files_as_they_were() {
    let (_guard, root) = managed_show_fixture();
    let mut world = setup_open_tour();
    let module = root.path().join("fx-modules/sparkle.wasm");
    std::fs::create_dir_all(module.parent().unwrap()).unwrap();
    std::fs::write(&module, "in use").unwrap();
    world
        .resource_mut::<DataProvider<StoredFxModule>>()
        .extend([StoredFxModule {
            identifiers: identifiers(1, "Sparkle"),
            module_name: "sparkle".to_string(),
            selection: Default::default(),
            config: Default::default(),
        }]);
    let files = ShowAssets::open_show().unwrap();
    submit_showfile_command(&mut world, ShowfileCommand::SaveShowfile);
    world.run_system_once(handle_events).unwrap();
    assert_eq!(
        file_texts(&files, "fx-modules"),
        [("sparkle.wasm".to_string(), "in use".to_string())],
        "the copy is made before the write starts"
    );
    std::fs::write(&module, "replaced").unwrap();
    finish_showfile_write(&mut world);
    assert_eq!(
        file_texts(&files, "fx-modules"),
        [("sparkle.wasm".to_string(), "in use".to_string())]
    );

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Saving under a new name gives the new show its own files, and the fixture library reads the
/// show's profiles from there, so the first show can be deleted.
#[cfg(feature = "fixture-library")]
#[test]
fn save_as_copies_files_and_the_library_follows() {
    use nightfall_fixture_library::manager::FixtureLibraryManager;
    let (_guard, root) = managed_show_fixture();
    let mut world = setup_open_tour();
    let profile = root.path().join("spot.gdtf");
    write_profile(&profile, "Spot");
    let upload = AssetUpload::begin();
    let tour = ShowAssets::open_show().unwrap();
    tour.change(|writer| writer.add_file("fixtures/spot.gdtf", &profile))
        .unwrap();
    std::fs::create_dir(root.path().join("fixtures")).unwrap();
    world.insert_resource(
        FixtureLibraryManager::read_from_directories(
            root.path().join("fixtures"),
            nightfall::active_show_data_dir(),
        )
        .unwrap(),
    );
    let profile_path = |world: &World| {
        world
            .resource::<FixtureLibraryManager>()
            .find_fixture("Library Test", "Spot")
            .and_then(|profile| profile.file.path().ok())
    };
    assert_eq!(
        profile_path(&world),
        Some(tour.path("fixtures/spot.gdtf").unwrap())
    );

    submit_showfile_command(
        &mut world,
        ShowfileCommand::SaveNamedShowfile("Festival".into()),
    );
    world.run_system_once(handle_events).unwrap();

    assert!(
        upload
            .with_assets::<()>(|_| panic!("old upload reached the copy"))
            .is_err()
    );
    std::fs::remove_dir_all(showfile_dir_path(Some("Tour")).unwrap()).unwrap();
    let festival = showfile_dir_path(Some("Festival")).unwrap();
    let path = profile_path(&world).expect("the profile of the new show");
    assert!(path.starts_with(&festival), "{}", path.display());
    assert_eq!(
        std::fs::read(path).unwrap(),
        std::fs::read(profile).unwrap()
    );

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A save leaves out the copy of a profile that an earlier save made, although the fixture library
/// was not read again in between and still reads the profile from the installed file.
#[cfg(feature = "fixture-library")]
#[test]
fn copies_from_this_session_are_dropped_without_a_rescan() {
    use nightfall_fixture_library::manager::FixtureLibraryManager;
    let (_guard, root) = managed_show_fixture();
    install_library_files(root.path());
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    std::fs::create_dir_all(&draft).unwrap();
    let library =
        FixtureLibraryManager::read_from_directories(root.path().join("fixtures"), Some(draft))
            .unwrap();
    let library = std::sync::Arc::new(library);
    let save = |world: &mut World| {
        let library = library.clone();
        world
            .run_system_once(move |state: ShowfileSaveState| {
                save::ShowSaveJob::new(&state, Some("Tour"))
                    .with_fixture_profiles(&library)
                    .run()
            })
            .unwrap()
            .unwrap();
    };

    save(&mut world_using_library_files());
    assert_eq!(newest_save_files("Tour").len(), 2);
    save(&mut setup_world());
    assert_eq!(newest_save_files("Tour"), []);

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A second save, and a save under a new name, wait for the save before them, so writes never
/// overlap and each command gets its own answer.
#[test]
fn saves_run_one_at_a_time_in_order() {
    let (_guard, _root) = managed_show_fixture();
    let mut world = setup_open_tour();
    edit_show(&world, "first");
    let first = submit_showfile_command(&mut world, ShowfileCommand::SaveShowfile);
    world.run_system_once(handle_events).unwrap();
    assert!(showfile_write_is_active(&world));

    world.insert_resource(Messages::<CommandEnvelope<ShowfileCommand>>::default());
    edit_show(&world, "second");
    let second = submit_showfile_command(&mut world, ShowfileCommand::SaveShowfile);
    let renamed = submit_showfile_command(
        &mut world,
        ShowfileCommand::SaveNamedShowfile("Festival".into()),
    );
    world.run_system_once(handle_events).unwrap();
    assert!(!showfile_write_is_active(&world));
    assert_eq!(
        drain_succeeded_commands(&mut world),
        [first, second, renamed]
    );
    for name in ["Tour", "Festival"] {
        let saved = showfile_dir_path(Some(name)).unwrap();
        assert_eq!(stored_edit(&saved).as_deref(), Some("second"), "{name}");
    }
    assert_eq!(world.resource::<CurrentShowfile>().name(), Some("Festival"));

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Dropping the world, as quitting does, waits for a save that is still being written.
#[test]
fn dropping_the_world_finishes_a_running_save() {
    let (_guard, _root) = managed_show_fixture();
    let mut world = setup_open_tour();
    edit_show(&world, "kept");
    submit_showfile_command(&mut world, ShowfileCommand::SaveShowfile);
    world.run_system_once(handle_events).unwrap();
    drop(world);
    let saved = showfile_dir_path(Some("Tour")).unwrap();
    assert_eq!(stored_edit(&saved).as_deref(), Some("kept"));

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A background save that storage rejects fails its command, and a rejected draft save also
/// warns clients until a later one works.
#[test]
fn background_write_failures_are_reported() {
    let (_guard, root) = managed_show_fixture();
    let mut world = setup_open_tour();
    let draft = showfile_draft_dir_path(Some("Tour")).unwrap();
    let blocked = draft.join(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME);
    std::fs::create_dir_all(blocked.join("not-a-file")).unwrap();
    edit_show(&world, "lost");

    submit_showfile_command(&mut world, ShowfileCommand::SaveShowfile);
    world.run_system_once(handle_events).unwrap();
    finish_showfile_write(&mut world);
    let failed = world
        .resource_mut::<Messages<CommandResult>>()
        .drain()
        .any(|result| matches!(result.outcome, CommandOutcome::Failed { .. }));
    assert!(failed);
    assert_eq!(world.resource::<ShowfileCleanSnapshotHash>().hash, None);

    let save_draft = |world: &mut World| {
        world
            .run_system_once(|mut draft: OpenShowDraft| draft.start_saving_if_dirty())
            .unwrap();
        finish_showfile_write(world);
        world.resource::<DraftSaveStatus>().error.is_some()
    };
    assert!(save_draft(&mut world));
    std::fs::remove_dir_all(&blocked).unwrap();
    assert!(!save_draft(&mut world));

    drop(root);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Verifies a loaded backup stays in working state until an explicit save replaces canonical data.
#[test]
fn load_showfile_revision_event_preserves_saved_showfile_until_save() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let root = tempfile::tempdir().expect("create showfile root");
    nightfall::set_nightfall_data_dir(Some(root.path().to_path_buf()));
    nightfall::clear_active_show_data_dir();

    let default_dir = root.path().join("shows").join("default.nightfall-show");
    let mut saved_world = setup_world();
    let saved_snapshot = collect_snapshot(&mut saved_world);
    let mut revision_snapshot = saved_snapshot.clone();
    revision_snapshot.variables.insert(
        "revision-only".to_string(),
        VariableValue::String("restored".to_string()),
    );
    store_test_revision(&default_dir, &revision_snapshot);
    let saved_id = store_test_revision(&default_dir, &saved_snapshot);
    let earlier = listing::revisions(&default_dir).expect("list earlier saves");

    let mut world = setup_world();
    world.insert_resource(Messages::<CommandEnvelope<ShowfileCommand>>::default());
    let command_id = submit_showfile_command(
        &mut world,
        ShowfileCommand::LoadShowfileRevision(
            ShowfileRevisionSelection::from_revision_name(earlier[0].0.clone())
                .expect("parse revision selection"),
        ),
    );

    world
        .run_system_once(handle_events)
        .expect("run showfile handler");

    let results: Vec<_> = world
        .resource_mut::<Messages<CommandResult>>()
        .drain()
        .collect();
    assert!(
        results.iter().any(|result| {
            result.command_id == command_id
                && matches!(result.outcome, CommandOutcome::Succeeded { .. })
        }),
        "expected backup revision load success command result"
    );
    assert_eq!(
        open::open_storage(&default_dir)
            .unwrap()
            .newest()
            .map(|(id, _)| id.to_owned()),
        Some(saved_id),
        "opening an earlier save should leave the newest save in place"
    );
    let working_snapshot = read_showfile_snapshot_from_path(
        &root
            .path()
            .join("shows")
            .join("default.nightfall-show")
            .join("draft"),
    )
    .expect("read revision working snapshot");
    assert!(
        matches!(
            working_snapshot.variables.get("revision-only"),
            Some(VariableValue::String(value)) if value == "restored"
        ),
        "revision working draft should contain the selected backup data"
    );
    let loaded_variable = world
        .resource::<GlobalVariables>()
        .get("revision-only")
        .expect("revision variable should be loaded");
    assert!(
        matches!(loaded_variable, VariableValue::String(value) if value == "restored"),
        "revision variable should retain its loaded string value"
    );

    let save_command_id = submit_showfile_command(&mut world, ShowfileCommand::SaveShowfile);
    world
        .run_system_once(handle_events)
        .expect("run explicit save handler");
    finish_showfile_write(&mut world);
    let save_results: Vec<_> = world
        .resource_mut::<Messages<CommandResult>>()
        .drain()
        .collect();
    assert!(
        save_results.iter().any(|result| {
            result.command_id == save_command_id
                && matches!(result.outcome, CommandOutcome::Succeeded { .. })
        }),
        "expected explicit save success command result"
    );
    let saved_after_explicit_save = read_showfile_snapshot_from_path(&default_dir)
        .expect("read canonical snapshot after explicit save");
    assert!(
        matches!(
            saved_after_explicit_save.variables.get("revision-only"),
            Some(VariableValue::String(value)) if value == "restored"
        ),
        "explicit save should replace canonical data with the loaded revision"
    );

    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

#[test]
fn mixed_world_swap_events_preserve_original_order() {
    let _guard = crate::process_config_lock()
        .lock()
        .expect("process config lock");
    let mut world = setup_world();
    world.insert_resource(crate::PendingWorldSwapRequest::default());
    world.insert_resource(Messages::<CommandEnvelope<ShowfileCommand>>::default());

    let load_correlation_id = Uuid::new_v4();
    let new_correlation_id = Uuid::new_v4();
    world
        .resource_mut::<Messages<CommandEnvelope<ShowfileCommand>>>()
        .write(CommandEnvelope::with_context(
            load_correlation_id.into(),
            load_correlation_id.into(),
            CommandOrigin::WebUi,
            ReplyTarget::Detached,
            ShowfileCommand::LoadShowfile,
        ));
    world
        .resource_mut::<Messages<CommandEnvelope<ShowfileCommand>>>()
        .write(CommandEnvelope::with_context(
            new_correlation_id.into(),
            new_correlation_id.into(),
            CommandOrigin::WebUi,
            ReplyTarget::Detached,
            ShowfileCommand::NewShowfile,
        ));

    world
        .run_system_once(handle_events)
        .expect("run showfile handler");

    let queued = world
        .resource_mut::<crate::PendingWorldSwapRequest>()
        .take_requests();
    assert_eq!(
        queued,
        vec![
            crate::PendingWorldSwap::LoadShowfile {
                correlation_id: load_correlation_id,
                showfile_name: None,
                source: showfile_dir_path(None).unwrap(),
            },
            crate::PendingWorldSwap::NewShowfile {
                correlation_id: new_correlation_id,
                showfile_name: None,
                include_sample_data: false,
            },
        ]
    );
}

/// Populate a test world with representative showfile definitions and runtime settings.
fn seed_world(world: &mut World) {
    let fixture = Fixture {
        identifiers: identifiers(1, "fixture-1"),
        elements: vec![FixtureElement::default()],
        ..Default::default()
    };
    let fixture_uid = fixture.identifiers.uid;
    world
        .resource_mut::<FixtureDataProviderExt>()
        .inner
        .add(fixture)
        .expect("fixture should be added");

    let scene_object = SceneObject::new_truss(2, "scene-truss", TrussProperties::default());
    world
        .resource_mut::<SceneObjectDataProvider>()
        .add(scene_object)
        .expect("scene object should be added");

    let cue = Cue {
        identifiers: identifiers(3, "cue-1"),
        ..Default::default()
    };
    let cue_uid = cue.identifiers.uid;
    world
        .resource_mut::<DataProvider<Cue>>()
        .add(cue)
        .expect("cue should be added");

    let sequence = Sequence {
        identifiers: identifiers(4, "sequence-1"),
        steps: vec![SimpleUuid::from(cue_uid)],
        ..Default::default()
    };
    world
        .resource_mut::<DataProvider<Sequence>>()
        .add(sequence)
        .expect("sequence should be added");

    let group = Group {
        identifiers: identifiers(5, "group-1"),
        ..Default::default()
    };
    world
        .resource_mut::<DataProvider<Group>>()
        .add(group)
        .expect("group should be added");

    let blueprint = Blueprint {
        identifiers: identifiers(6, "blueprint-1"),
        ..Default::default()
    };
    world
        .resource_mut::<DataProvider<Blueprint>>()
        .add(blueprint)
        .expect("blueprint should be added");

    let fx = Fx {
        identifiers: identifiers(7, "fx-1"),
        ..Default::default()
    };
    world
        .resource_mut::<DataProvider<Fx>>()
        .add(fx)
        .expect("fx should be added");

    world.spawn(StepFx {
        identifiers: identifiers(12, "step-fx-1"),
        selection: SelectionExpr::default().into(),
        ..Default::default()
    });

    let flow = FlowDefinition {
        identifiers: identifiers(8, "flow-1"),
        ..Default::default()
    };
    world
        .resource_mut::<DataProvider<FlowDefinition>>()
        .add(flow)
        .expect("flow should be added");

    let timecode = Timecode {
        identifiers: identifiers(9, "timecode-1"),
        ..Default::default()
    };
    let timecode_uid = timecode.identifiers.uid;
    world
        .resource_mut::<DataProvider<Timecode>>()
        .add(timecode)
        .expect("timecode should be added");

    let timeline = Timeline {
        identifiers: identifiers(10, "timeline-1"),
        timecode_uid,
        ..Default::default()
    };
    world
        .resource_mut::<DataProvider<Timeline>>()
        .add(timeline)
        .expect("timeline should be added");

    world
        .resource::<GlobalVariables>()
        .set("global-rate", VariableValue::Float(1.25));

    world.resource_mut::<InputRoutes>().routes.push(InputRoute {
        source: InputSource::Transport {
            transport: RouteTransport::Sacn,
            universe: Some(DmxRange::single(1)),
            address: Some(10),
        },
        target: InputTarget::Fixture {
            uids: vec![fixture_uid],
            element: None,
            param: None,
        },
        priority: 0,
        clone: false,
    });

    world
        .resource_mut::<OutputRoutes>()
        .routes
        .push(OutputRoute {
            source: OutputSource::Fixture {
                uids: vec![fixture_uid],
                element: None,
                param: None,
            },
            target: OutputTarget::Transport {
                target: "artnet".to_string(),
                universe: Some(DmxRange::single(2)),
                address: Some(50),
            },
            priority: 1,
            clone: false,
        });

    world
        .resource_mut::<DisabledRoutes>()
        .routes
        .push(DisabledRoute::Input {
            source: InputSource::Transport {
                transport: RouteTransport::ArtNet,
                universe: Some(DmxRange::single(3)),
                address: None,
            },
            priority: 2,
            clone: false,
        });

    let clip = Clip {
        identifiers: identifiers(11, "clip-1"),
        ..Default::default()
    };
    world.spawn(clip);

    #[cfg(feature = "midi")]
    world
        .resource_mut::<MidiMappings>()
        .set_devices(MidiDeviceRegistry::new([MidiDeviceSetting {
            id: SEEDED_GRID,
            model: "Grid".to_string(),
            number: 2,
            units: vec!["usb:09e8:004f:serial:S1".to_string()],
            hardware: Some("usb:09e8:004f:0".to_string()),
            aliases: vec!["Grid:Grid MIDI 1".to_string()],
            feedback: Some(false),
        }]));
    #[cfg(feature = "midi")]
    world
        .resource_mut::<MidiMappings>()
        .set_mappings(vec![MidiMapping {
            id: uuid::Uuid::from_u128(0x5a3d_0001),
            device: SEEDED_GRID,
            source: MidiSource::ControlChange {
                channel: 0,
                controller: 36,
            },
            behavior: nightfall_actions::ControlBehavior::Press,
            led: Default::default(),
            action: fader_level_action(1),
        }]);
    #[cfg(feature = "osc")]
    world
        .resource_mut::<OscMappings>()
        .set_mappings(vec![OscMapping {
            id: uuid::Uuid::from_u128(0x5a3d_0002),
            source: Some("127.0.0.1:9000".to_string()),
            address: "/grid/fader".to_string(),
            arg_index: Some(1),
            arg_value: None,
            release_value: None,
            range: None,
            behavior: nightfall_actions::ControlBehavior::Press,
            action: fader_level_action(2),
        }]);

    {
        let mut programming = world.resource_mut::<ProgrammingSettings>();
        programming.auto_select = true;
        programming.selection_flatten_policy = SelectionFlattenPolicy::Prompt;
    }
    world.resource_mut::<ShowfileSettings>().backup_retention = 5;
    {
        let mut panel_layouts = world.resource_mut::<PanelLayouts>();
        panel_layouts.default_layout_id = Some("operator-layout".to_string());
        panel_layouts.layouts = vec![StoredPanelLayout {
            shown_in_switcher: true,
            id: "operator-layout".to_string(),
            name: "Operator".to_string(),
            version: 2,
            layout: serde_json::json!({
                "grid": "operator",
                "activeGroup": "main",
            }),
            panels: vec![StoredPanelLayoutPanel {
                id: "panel-Cues".to_string(),
                title: "Cues".to_string(),
                params: serde_json::json!({
                    "selectedSequence": "main",
                }),
            }],
            created_at: 1_700_000_000_000.0,
            updated_at: 1_700_000_001_000.0,
            transient: false,
        }];
    }

    let mut io_settings = world.resource_mut::<IoRuntimeSettings>();
    io_settings.network_interface = Some("en0".to_string());
    io_settings.input_signal_loss_policy = InputSignalLossPolicy::ClearAfterTimeout {};
    io_settings.input_signal_loss_timeout = std::time::Duration::from_millis(777);
}

fn collect_snapshot(world: &mut World) -> ShowfileSnapshot {
    sync_settings_values(world);
    world
        .run_system_once(|showfile_save_state: ShowfileSaveState| {
            snapshot_from_save_state(&showfile_save_state)
        })
        .expect("collect snapshot system should run")
}

fn apply_snapshot(world: &mut World, snapshot: ShowfileSnapshot) {
    let mut snapshot = Some(snapshot);
    world
        .run_system_once(
            move |mut showfile_load_state: ShowfileLoadState, mut commands: Commands| {
                let snapshot = snapshot.take().expect("snapshot should be available");
                apply_showfile_snapshot(snapshot, &mut showfile_load_state.apply, &mut commands)
            },
        )
        .expect("apply snapshot system should run")
        .expect("snapshot application should succeed");
}

fn try_apply_snapshot(world: &mut World, snapshot: ShowfileSnapshot) -> Result<(), String> {
    let mut snapshot = Some(snapshot);
    world
        .run_system_once(
            move |mut showfile_load_state: ShowfileLoadState, mut commands: Commands| {
                let snapshot = snapshot.take().expect("snapshot should be available");
                apply_showfile_snapshot(snapshot, &mut showfile_load_state.apply, &mut commands)
            },
        )
        .expect("apply snapshot system should run")
}

/// Resolves FX identity using the same provider helper used by the domain's registration.
fn lookup_test_fx_identity(
    In(reference): In<ObjectRef>,
    provider: Res<DataProvider<Fx>>,
) -> nightfall_engine::object_registry::ObjectLookupResult {
    nightfall_engine::object_registry::lookup_provider_object(&reference, &provider)
}

/// Showfile replacement preserves registered lookup systems and points them at replacement data.
#[test]
fn in_place_load_preserves_object_registry_and_replaces_lookup_data() {
    use nightfall_engine::object_registry::{register_object_lookup, resolve_object};
    let mut world = setup_world();
    register_object_lookup(&mut world, ObjectType::Fx, lookup_test_fx_identity);
    let original = Fx {
        identifiers: identifiers(7, "Original FX"),
        ..Default::default()
    };
    let original_uid = original.identifiers.uid;
    world
        .resource_mut::<DataProvider<Fx>>()
        .add(original)
        .unwrap();
    let reference = ObjectRef::ById {
        object_type: ObjectType::Fx,
        id: 7,
    };
    assert_eq!(
        resolve_object(&mut world, &reference).unwrap().uid,
        original_uid
    );
    let show_owned_entity = world.spawn_empty().id();

    let mut replacement_world = setup_world();
    let replacement = Fx {
        identifiers: Identifiers {
            uid: Uuid::from_u128(20_007),
            ..identifiers(7, "Replacement FX")
        },
        ..Default::default()
    };
    let replacement_uid = replacement.identifiers.uid;
    replacement_world
        .resource_mut::<DataProvider<Fx>>()
        .add(replacement)
        .unwrap();
    let snapshot = collect_snapshot(&mut replacement_world);
    load_snapshot_in_place(&mut world, snapshot);

    assert!(world.get_entity(show_owned_entity).is_err());
    assert_eq!(
        resolve_object(&mut world, &reference).unwrap().uid,
        replacement_uid
    );
    assert!(
        resolve_object(
            &mut world,
            &ObjectRef::ByUid {
                object_type: ObjectType::Fx,
                uid: original_uid
            }
        )
        .is_err()
    );
}

/// Applies a replacement snapshot through the actual in-place load and reset pipeline.
fn try_load_snapshot_in_place(world: &mut World, snapshot: ShowfileSnapshot) -> Result<(), String> {
    let mut snapshot = Some(snapshot);
    world
        .run_system_once(
            move |mut showfile_load_state: ShowfileLoadState, mut commands: Commands| {
                let snapshot = snapshot.take().expect("snapshot should be available");
                load_showfile_in_place(snapshot, &mut showfile_load_state, &mut commands)
            },
        )
        .expect("in-place load system should run")
}

fn load_snapshot_in_place(world: &mut World, snapshot: ShowfileSnapshot) {
    try_load_snapshot_in_place(world, snapshot).expect("in-place load should succeed");
}

/// Verifies loading a show in place ends every client's controller mapping mode and
/// publishes a new show generation, which tells mapping clients why they left.
#[test]
fn loading_a_show_ends_controller_mapping_mode() {
    let mut source_world = setup_world();
    seed_world(&mut source_world);
    let snapshot = collect_snapshot(&mut source_world);

    let mut world = setup_world();
    let mut mode = nightfall_actions::ControllerMappingMode::default();
    mode.enter(ClientId(7), std::time::Instant::now());
    let generation = mode.state().show_generation;
    world.insert_resource(mode);

    world
        .run_system_once(
            move |mut state: ShowfileLoadState, mut commands: Commands| {
                load_showfile_snapshot_from_state(snapshot.clone(), &mut state, &mut commands)
            },
        )
        .expect("load system should run")
        .expect("load should succeed");

    let mode = world.resource::<nightfall_actions::ControllerMappingMode>();
    assert!(!mode.is_active());
    assert_ne!(mode.state().show_generation, generation);
}

/// Verifies loading a show drops clip launches still waiting for their beat, so they cannot
/// fire on whichever clip has the same ID in the new show, and keeps their commands for
/// reporting as failed.
#[test]
fn loading_a_show_drops_armed_launches() {
    let mut source_world = setup_world();
    seed_world(&mut source_world);
    let snapshot = collect_snapshot(&mut source_world);

    let mut world = setup_world();
    let command_id = CommandId::new();
    let mut armed = nightfall_clips::launch_quantize::ArmedLaunches::default();
    armed.arm(
        4.0,
        EngineOperationEnvelope::with_context(
            OperationId::new(),
            Some(command_id),
            None,
            nightfall_clips::ClipOperation::Start(nightfall::prelude::IdExpr::Single(3)),
        ),
        false,
    );
    world.insert_resource(armed);

    world
        .run_system_once(
            move |mut state: ShowfileLoadState, mut commands: Commands| {
                load_showfile_snapshot_from_state(snapshot.clone(), &mut state, &mut commands)
            },
        )
        .expect("load system should run")
        .expect("load should succeed");

    let mut armed = world.resource_mut::<nightfall_clips::launch_quantize::ArmedLaunches>();
    assert!(armed.is_empty());
    assert!(armed.take_due(f64::INFINITY).is_empty());
    assert_eq!(armed.take_dropped(), vec![Some(command_id)]);
}

#[test]
fn save_load_save_roundtrip_produces_equivalent_snapshot_json() {
    let mut source_world = setup_world();
    seed_world(&mut source_world);
    let source_snapshot = collect_snapshot(&mut source_world);

    let json = serde_json::to_string_pretty(&source_snapshot).expect("serialize snapshot");
    let parsed_snapshot: ShowfileSnapshot =
        serde_json::from_str(&json).expect("deserialize snapshot");

    let mut restored_world = setup_world();
    apply_snapshot(&mut restored_world, parsed_snapshot);
    let restored_snapshot = collect_snapshot(&mut restored_world);

    let source_value = serde_json::to_value(source_snapshot).expect("snapshot to value");
    let restored_value = serde_json::to_value(restored_snapshot).expect("snapshot to value");
    assert_eq!(source_value, restored_value);
}

#[test]
fn load_into_fresh_world_is_idempotent_across_restarts() {
    let mut source_world = setup_world();
    seed_world(&mut source_world);
    let source_snapshot = collect_snapshot(&mut source_world);

    let mut first_restart_world = setup_world();
    apply_snapshot(&mut first_restart_world, source_snapshot.clone());
    let first_snapshot = collect_snapshot(&mut first_restart_world);

    let mut second_restart_world = setup_world();
    apply_snapshot(&mut second_restart_world, first_snapshot.clone());
    let second_snapshot = collect_snapshot(&mut second_restart_world);

    let first_value = serde_json::to_value(first_snapshot).expect("snapshot to value");
    let second_value = serde_json::to_value(second_snapshot).expect("snapshot to value");
    assert_eq!(first_value, second_value);
}

/// Verifies direct showfile restore normalizes authored group IDs before runtime storage.
#[test]
fn load_into_fresh_world_stabilizes_authored_group_ids() {
    let mut source_world = setup_world();
    seed_world(&mut source_world);
    let mut source_snapshot = collect_snapshot(&mut source_world);
    let group_uid = source_snapshot.groups[0].identifiers.uid;
    let group_id = source_snapshot.groups[0].identifiers.id;
    source_snapshot.fx[0].selection =
        SpatialSelection::identity(SelectionExpr::Group(GroupRefExpr::ById(group_id)));
    source_snapshot.sequences[0].release_cue.instructions = vec![BoundAssertionSet {
        selection: SpatialSelection::identity(SelectionExpr::Group(GroupRefExpr::ById(group_id))),
        assertions: AssertionSet::default(),
    }];

    let mut restored_world = setup_world();
    apply_snapshot(&mut restored_world, source_snapshot);
    let restored_snapshot = collect_snapshot(&mut restored_world);

    assert_eq!(
        restored_snapshot.fx[0].selection.source,
        SelectionExpr::Group(GroupRefExpr::ByUid { uid: group_uid })
    );
    assert_eq!(
        restored_snapshot.sequences[0].release_cue.instructions[0]
            .selection
            .source,
        SelectionExpr::Group(GroupRefExpr::ByUid { uid: group_uid })
    );
}

#[test]
fn roundtrip_preserves_dmx_routes_and_domain_counts() {
    let mut source_world = setup_world();
    seed_world(&mut source_world);
    let source_snapshot = collect_snapshot(&mut source_world);

    let mut restored_world = setup_world();
    apply_snapshot(&mut restored_world, source_snapshot);
    let restored_snapshot = collect_snapshot(&mut restored_world);

    assert_eq!(restored_snapshot.fixtures.len(), 1);
    assert_eq!(restored_snapshot.scene_objects.len(), 1);
    assert_eq!(restored_snapshot.cues.len(), 1);
    assert_eq!(restored_snapshot.sequences.len(), 1);
    assert_eq!(restored_snapshot.groups.len(), 1);
    assert_eq!(restored_snapshot.blueprints.len(), 1);
    assert_eq!(restored_snapshot.fx.len(), 1);
    assert_eq!(restored_snapshot.step_fx.len(), 1);
    assert_eq!(restored_snapshot.flows.len(), 1);
    assert_eq!(restored_snapshot.timecodes.len(), 1);
    assert_eq!(restored_snapshot.timelines.len(), 1);
    assert_eq!(restored_snapshot.clips.len(), 1);
    assert_eq!(restored_snapshot.routes.input.len(), 1);
    assert_eq!(restored_snapshot.routes.output.len(), 1);
    assert_eq!(restored_snapshot.routes.disabled.len(), 1);

    let fixture_uid = restored_snapshot.fixtures[0].identifiers.uid;
    match &restored_snapshot.routes.output[0].source {
        OutputSource::Fixture { uids, .. } => assert_eq!(uids, &vec![fixture_uid]),
        _ => panic!("expected fixture source in output route"),
    }
}

/// Verifies loading a showfile drops fixtures missing from it out of the DMX routes, so
/// routes orphaned by older versions disappear while routes to existing fixtures survive.
#[test]
fn load_removes_dmx_routes_to_missing_fixtures() {
    let mut source_world = setup_world();
    seed_world(&mut source_world);
    let mut snapshot = collect_snapshot(&mut source_world);
    let fixture_uid = snapshot.fixtures[0].identifiers.uid;
    let missing_uid = uuid::Uuid::from_u128(0xdead_0001);
    let route_to = |uids: Vec<uuid::Uuid>| OutputRoute {
        source: OutputSource::Fixture {
            uids,
            element: None,
            param: None,
        },
        target: OutputTarget::Transport {
            target: "artnet".to_string(),
            universe: Some(DmxRange::single(4)),
            address: Some(1),
        },
        priority: 0,
        clone: false,
    };
    snapshot.routes.output = vec![
        route_to(vec![missing_uid]),
        route_to(vec![missing_uid, fixture_uid]),
    ];

    let mut restored_world = setup_world();
    apply_snapshot(&mut restored_world, snapshot);

    assert_eq!(
        restored_world.resource::<OutputRoutes>().routes,
        vec![route_to(vec![fixture_uid])]
    );
}

/// Verifies Blueprint definitions and stable cue applications survive serialization and load.
#[test]
fn roundtrip_preserves_blueprint_applications() {
    let mut source_world = setup_world();
    seed_world(&mut source_world);
    let mut source_snapshot = collect_snapshot(&mut source_world);
    let blueprint_uid = source_snapshot.blueprints[0].identifiers.uid;
    source_snapshot.cues[0].instructions = vec![BoundAssertionSet {
        selection: SpatialSelection::default(),
        assertions: AssertionSet {
            blueprint_application: Some(BlueprintApplication::new(
                blueprint_uid,
                BlueprintSelector::Category(Attribute::Red.category()),
            )),
            ..Default::default()
        },
    }];
    let json = serialize_showfile_snapshot_json(&source_snapshot)
        .expect("Blueprint reference snapshot should serialize");
    let parsed = parse_showfile_snapshot_json(&json, "Blueprint reference test")
        .expect("Blueprint reference snapshot should parse");

    let mut restored_world = setup_world();
    apply_snapshot(&mut restored_world, parsed);
    let restored = collect_snapshot(&mut restored_world);

    assert_eq!(
        serde_json::to_value(&restored.blueprints).expect("restored Blueprints should serialize"),
        serde_json::to_value(&source_snapshot.blueprints)
            .expect("source Blueprints should serialize"),
    );
    assert_eq!(
        restored.cues[0].instructions[0]
            .assertions
            .blueprint_application,
        source_snapshot.cues[0].instructions[0]
            .assertions
            .blueprint_application,
    );
}

#[test]
fn roundtrip_preserves_desk_settings() {
    let mut source_world = setup_world();
    seed_world(&mut source_world);
    let source_snapshot = collect_snapshot(&mut source_world);

    let mut restored_world = setup_world();
    apply_snapshot(&mut restored_world, source_snapshot.clone());
    let restored_snapshot = collect_snapshot(&mut restored_world);

    assert_eq!(restored_snapshot.settings, source_snapshot.settings);
    let programming = restored_snapshot.settings_section(&ProgrammingSettings::SECTION);
    assert!(programming.auto_select);
    assert_eq!(
        programming.selection_flatten_policy,
        SelectionFlattenPolicy::Prompt
    );
    let io_settings = restored_snapshot.settings_section(&IO_SETTINGS_SECTION);
    assert_eq!(io_settings.network_interface.as_deref(), Some("en0"));
    assert_eq!(
        io_settings.input_signal_loss_policy,
        InputSignalLossPolicy::ClearAfterTimeout {}
    );
    assert_eq!(
        restored_snapshot
            .settings_section(&ShowfileSettings::SECTION)
            .backup_retention,
        5
    );
    let panel_layouts = restored_snapshot.settings_section(&PanelLayouts::SECTION);
    assert_eq!(panel_layouts.layouts.len(), 1);
    assert_eq!(
        panel_layouts.default_layout_id.as_deref(),
        Some("operator-layout")
    );
}

/// Verifies boards, including their elements and collection queries, survive save and load.
#[test]
fn roundtrip_preserves_boards() {
    let mut source_world = setup_world();
    let board = Board {
        identifiers: Identifiers {
            id: 4,
            uid: Uuid::from_u128(4),
            label: "Colors".to_string(),
        },
        elements: vec![BoardElement {
            uid: Uuid::from_u128(40),
            cell: BoardCell {
                x: 1,
                y: 0,
                width: 3,
                height: 2,
            },
            label: Some("Washes".to_string()),
            color: Some("#ff8800".to_string()),
            image: None,
            show_title: false,
            kind: BoardElementKind::Collection {
                query: ObjectQuery {
                    object_type: ObjectType::Blueprint,
                    id_range: Some(ObjectIdRange { first: 1, last: 20 }),
                    label_contains: Some("wash".to_string()),
                },
                exclusive: true,
            },
        }],
        ..Default::default()
    };
    source_world
        .resource_mut::<DataProvider<Board>>()
        .add(board.clone())
        .expect("board should insert");
    let source_snapshot = collect_snapshot(&mut source_world);
    assert_eq!(source_snapshot.boards, vec![board.clone()]);

    let mut restored_world = setup_world();
    apply_snapshot(&mut restored_world, source_snapshot);
    let restored = restored_world
        .resource::<DataProvider<Board>>()
        .get(board.identifiers.uid)
        .expect("board should be restored")
        .clone();
    assert_eq!(restored, board);
}

/// Verifies macros keep both command bodies, including blank lines, through save and load.
#[test]
fn roundtrip_preserves_macros() {
    let mut source_world = setup_world();
    let definition = Macro {
        identifiers: Identifiers {
            id: 3,
            uid: Uuid::from_u128(3),
            label: "Blackout".to_string(),
        },
        commands: "group 1 int 0\n\nsleep 2s; clip 4 stop".to_string(),
        release_commands: "group 1 int 100".to_string(),
    };
    source_world
        .resource_mut::<DataProvider<Macro>>()
        .add(definition.clone())
        .expect("macro should insert");
    let source_snapshot = collect_snapshot(&mut source_world);
    assert_eq!(source_snapshot.macros, vec![definition.clone()]);

    let mut restored_world = setup_world();
    apply_snapshot(&mut restored_world, source_snapshot);
    let restored = restored_world
        .resource::<DataProvider<Macro>>()
        .get(definition.identifiers.uid)
        .expect("macro should be restored")
        .clone();
    assert_eq!(restored, definition);
}

/// Verifies the desk-state contributor preserves variables and settings through snapshot load.
#[test]
fn roundtrip_preserves_desk_state_contributor_slice() {
    let mut source_world = setup_world();
    seed_world(&mut source_world);
    let source_snapshot = collect_snapshot(&mut source_world);

    let mut restored_world = setup_world();
    {
        let mut stale_settings = restored_world.resource_mut::<ProgrammingSettings>();
        stale_settings.auto_select = false;
    }
    {
        let mut stale_settings = restored_world.resource_mut::<IoRuntimeSettings>();
        stale_settings.network_interface = Some("stale0".to_string());
    }
    restored_world
        .resource::<GlobalVariables>()
        .set("stale-only", VariableValue::Float(99.0));

    load_snapshot_in_place(&mut restored_world, source_snapshot.clone());
    let restored_snapshot = collect_snapshot(&mut restored_world);

    assert_eq!(
        serde_json::to_value(&restored_snapshot.variables).expect("variables to value"),
        serde_json::to_value(&source_snapshot.variables).expect("variables to value")
    );
    assert_eq!(
        serde_json::to_value(&restored_snapshot.settings).expect("settings to value"),
        serde_json::to_value(&source_snapshot.settings).expect("settings to value")
    );
    assert!(!restored_snapshot.variables.contains_key("stale-only"));
}

/// Verifies showfile preferences cannot replace process-scoped transport permissions.
#[test]
fn showfile_load_preserves_transport_runtime_policy() {
    let mut source_world = setup_world();
    {
        let mut settings = source_world.resource_mut::<IoRuntimeSettings>();
        settings.network_output_enabled = true;
        settings.network_input_enabled = true;
        settings.usb_output_enabled = true;
    }
    let source_snapshot = collect_snapshot(&mut source_world);

    let mut restored_world = setup_world();
    restored_world.insert_resource(TransportRuntimePolicy::new(false, false, false));
    apply_snapshot(&mut restored_world, source_snapshot);

    let settings = restored_world.resource::<IoRuntimeSettings>();
    let policy = restored_world.resource::<TransportRuntimePolicy>();
    assert!(settings.network_output_enabled);
    assert!(settings.network_input_enabled);
    assert!(settings.usb_output_enabled);
    assert!(!policy.network_output_enabled(settings));
    assert!(!policy.network_input_enabled(settings));
    assert!(!policy.usb_output_enabled(settings));
}

/// MIDI device the seeded show maps.
#[cfg(feature = "midi")]
const SEEDED_GRID: uuid::Uuid = uuid::Uuid::from_u128(0x5a3d_d001);

/// Verifies MIDI mappings and the devices they refer to survive a save and load.
#[cfg(feature = "midi")]
#[test]
fn roundtrip_preserves_midi_mappings() {
    let mut source_world = setup_world();
    seed_world(&mut source_world);
    let source_snapshot = collect_snapshot(&mut source_world);

    let mut restored_world = setup_world();
    apply_snapshot(&mut restored_world, source_snapshot.clone());
    let restored_snapshot = collect_snapshot(&mut restored_world);

    assert_eq!(
        restored_snapshot.midi_mappings,
        source_snapshot.midi_mappings
    );
    assert_eq!(restored_snapshot.midi_mappings.len(), 1);
    let mapping = &restored_snapshot.midi_mappings[0];
    assert_eq!(mapping.device, SEEDED_GRID);
    assert_eq!(restored_snapshot.midi_devices, source_snapshot.midi_devices);
    assert_eq!(
        restored_snapshot
            .midi_devices
            .iter()
            .map(MidiDeviceSetting::display_name)
            .collect::<Vec<_>>(),
        vec!["Grid (2)".to_string()]
    );
    assert_eq!(
        mapping.source,
        MidiSource::ControlChange {
            channel: 0,
            controller: 36
        }
    );
    assert_eq!(mapping.action, fader_level_action(1));
}

/// Verifies OSC input mappings survive showfile save/load snapshot application.
#[cfg(feature = "osc")]
#[test]
fn roundtrip_preserves_osc_mappings() {
    let mut source_world = setup_world();
    seed_world(&mut source_world);
    let source_snapshot = collect_snapshot(&mut source_world);

    let mut restored_world = setup_world();
    apply_snapshot(&mut restored_world, source_snapshot.clone());
    let restored_snapshot = collect_snapshot(&mut restored_world);

    assert_eq!(restored_snapshot.osc_mappings, source_snapshot.osc_mappings);
    assert_eq!(restored_snapshot.osc_mappings.len(), 1);
    let mapping = &restored_snapshot.osc_mappings[0];
    assert_eq!(mapping.source.as_deref(), Some("127.0.0.1:9000"));
    assert_eq!(mapping.address, "/grid/fader");
    assert_eq!(mapping.arg_index, Some(1));
    assert_eq!(mapping.arg_value, None);
    assert_eq!(mapping.action, fader_level_action(2));
}

#[test]
fn roundtrip_preserves_custom_scene_object_model_properties() {
    let mut source_world = setup_world();
    source_world
        .resource_mut::<SceneObjectDataProvider>()
        .add(SceneObject::new_custom(
            42,
            "custom-prop-test",
            CustomProperties {
                model_path: "show-token.robj".to_string(),
                scale: 1.75,
                color_override: Some("#336699".to_string()),
                library_object_name: None,
                library_object_version: None,
                keep_model_origin: false,
            },
        ))
        .expect("custom scene object should be added");

    let source_snapshot = collect_snapshot(&mut source_world);

    let mut restored_world = setup_world();
    apply_snapshot(&mut restored_world, source_snapshot);
    let restored_snapshot = collect_snapshot(&mut restored_world);

    let restored_object = restored_snapshot
        .scene_objects
        .iter()
        .find(|scene_object| scene_object.identifiers.id == 42)
        .expect("restored custom scene object");

    match &restored_object.properties {
        SceneObjectProperties::Custom(props) => {
            assert_eq!(props.model_path, "show-token.robj");
            assert_eq!(props.scale, 1.75);
            assert_eq!(props.color_override.as_deref(), Some("#336699"));
            assert!(props.library_object_name.is_none());
            assert!(props.library_object_version.is_none());
        }
        _ => panic!("expected custom scene object properties"),
    }
}

/// A show may patch fixtures of one make, model and mode from different library revisions;
/// each fixture keeps the revision it was created from.
#[test]
fn showfile_import_keeps_fixtures_on_different_revisions_of_one_mode() {
    let mut world = setup_world();

    let fixture_a = Fixture {
        identifiers: identifiers(1, "fixture-a"),
        make: "Acme".to_string(),
        model: "Beam 200".to_string(),
        mode: "16ch".to_string(),
        elements: vec![FixtureElement {
            label: "Element A".to_string(),
            parameters: vec![ParameterMetadata {
                attribute: Attribute::Red,
                native_unit: Attribute::Red.native_unit(),
                value_polarity: Attribute::Red.value_polarity(),
                ..Default::default()
            }],
        }],
        library_asset_etag: Some("v1".to_string()),
        rig_source: None,
        ..Default::default()
    };

    let fixture_b = Fixture {
        identifiers: identifiers(2, "fixture-b"),
        make: "Acme".to_string(),
        model: "Beam 200".to_string(),
        mode: "16ch".to_string(),
        elements: vec![FixtureElement {
            label: "Element B".to_string(),
            parameters: vec![ParameterMetadata {
                attribute: Attribute::Blue,
                native_unit: Attribute::Blue.native_unit(),
                value_polarity: Attribute::Blue.value_polarity(),
                ..Default::default()
            }],
        }],
        library_asset_etag: Some("v2".to_string()),
        rig_source: None,
        ..Default::default()
    };

    let result = try_apply_snapshot(
        &mut world,
        ShowfileSnapshot {
            faders: Vec::new(),
            metadata: ShowfileMetadata::default(),
            fixtures: vec![fixture_a, fixture_b],
            fixture_geometries: Vec::new(),
            variables: BTreeMap::new(),
            routes: RoutesSnapshot {
                input: vec![],
                output: vec![],
                disabled: vec![],
            },
            #[cfg(feature = "midi")]
            midi_mappings: vec![],
            #[cfg(feature = "midi")]
            midi_devices: vec![],
            #[cfg(feature = "osc")]
            osc_mappings: vec![],
            scene_objects: vec![],
            cues: vec![],
            sequences: vec![],
            groups: vec![],
            masters: vec![],
            blueprints: vec![],
            color_paths: vec![],
            color_path_defaults: vec![],
            fx: vec![],
            fx_module: vec![],
            step_fx: vec![],
            flows: vec![],
            timecodes: vec![],
            timelines: vec![],
            clips: vec![],
            boards: vec![],
            macros: vec![],
            parked: vec![],
            settings: Default::default(),
            tempo: Default::default(),
        },
    );

    result.expect("fixtures on different revisions of one mode load");
    let mut revisions: Vec<_> = collect_snapshot(&mut world)
        .fixtures
        .into_iter()
        .map(|fixture| fixture.library_asset_etag)
        .collect();
    revisions.sort();
    assert_eq!(revisions, [Some("v1".to_string()), Some("v2".to_string())]);
}

#[test]
fn showfile_import_allows_non_library_fixtures_without_asset_version_metadata() {
    let mut world = setup_world();

    let fixture_a = Fixture {
        identifiers: identifiers(1, "fixture-a"),
        make: "Generic".to_string(),
        model: "RGBPixelTape 180ch".to_string(),
        mode: String::new(),
        elements: vec![FixtureElement {
            label: "Element A".to_string(),
            parameters: vec![ParameterMetadata {
                attribute: Attribute::Red,
                native_unit: Attribute::Red.native_unit(),
                value_polarity: Attribute::Red.value_polarity(),
                ..Default::default()
            }],
        }],
        ..Default::default()
    };
    let fixture_b = Fixture {
        identifiers: identifiers(2, "fixture-b"),
        make: "Generic".to_string(),
        model: "RGBPixelTape 180ch".to_string(),
        mode: String::new(),
        elements: vec![FixtureElement {
            label: "Element B".to_string(),
            parameters: vec![ParameterMetadata {
                attribute: Attribute::Blue,
                native_unit: Attribute::Blue.native_unit(),
                value_polarity: Attribute::Blue.value_polarity(),
                ..Default::default()
            }],
        }],
        ..Default::default()
    };

    let result = try_apply_snapshot(
        &mut world,
        ShowfileSnapshot {
            faders: Vec::new(),
            metadata: ShowfileMetadata::default(),
            fixtures: vec![fixture_a, fixture_b],
            fixture_geometries: Vec::new(),
            variables: BTreeMap::new(),
            routes: RoutesSnapshot {
                input: vec![],
                output: vec![],
                disabled: vec![],
            },
            #[cfg(feature = "midi")]
            midi_mappings: vec![],
            #[cfg(feature = "midi")]
            midi_devices: vec![],
            #[cfg(feature = "osc")]
            osc_mappings: vec![],
            scene_objects: vec![],
            cues: vec![],
            sequences: vec![],
            groups: vec![],
            masters: vec![],
            blueprints: vec![],
            color_paths: vec![],
            color_path_defaults: vec![],
            fx: vec![],
            fx_module: vec![],
            step_fx: vec![],
            flows: vec![],
            timecodes: vec![],
            timelines: vec![],
            clips: vec![],
            boards: vec![],
            macros: vec![],
            parked: vec![],
            settings: Default::default(),
            tempo: Default::default(),
        },
    );

    assert!(result.is_ok());
}

#[test]
fn showfile_import_rejects_multiple_scene_object_versions_for_same_asset_name() {
    let mut world = setup_world();

    let scene_object_a = SceneObject::new_custom(
        1,
        "Road Case A",
        CustomProperties {
            model_path: "show-a".to_string(),
            scale: 1.0,
            color_override: None,
            library_object_name: Some("Road Case".to_string()),
            library_object_version: Some("v1".to_string()),
            keep_model_origin: false,
        },
    );
    let scene_object_b = SceneObject::new_custom(
        2,
        "Road Case B",
        CustomProperties {
            model_path: "show-b".to_string(),
            scale: 1.0,
            color_override: None,
            library_object_name: Some("Road Case".to_string()),
            library_object_version: Some("v2".to_string()),
            keep_model_origin: false,
        },
    );

    let result = try_apply_snapshot(
        &mut world,
        ShowfileSnapshot {
            faders: Vec::new(),
            metadata: ShowfileMetadata::default(),
            fixtures: vec![],
            fixture_geometries: Vec::new(),
            variables: BTreeMap::new(),
            routes: RoutesSnapshot {
                input: vec![],
                output: vec![],
                disabled: vec![],
            },
            #[cfg(feature = "midi")]
            midi_mappings: vec![],
            #[cfg(feature = "midi")]
            midi_devices: vec![],
            #[cfg(feature = "osc")]
            osc_mappings: vec![],
            scene_objects: vec![scene_object_a, scene_object_b],
            cues: vec![],
            sequences: vec![],
            groups: vec![],
            masters: vec![],
            blueprints: vec![],
            color_paths: vec![],
            color_path_defaults: vec![],
            fx: vec![],
            fx_module: vec![],
            step_fx: vec![],
            flows: vec![],
            timecodes: vec![],
            timelines: vec![],
            clips: vec![],
            boards: vec![],
            macros: vec![],
            parked: vec![],
            settings: Default::default(),
            tempo: Default::default(),
        },
    );

    assert!(result.is_err());
    let error = result.expect_err("expected scene object version validation error");
    assert!(error.contains("multiple versions of scene object asset"));
}

/// An import brings the files that the scene objects and boards it takes use, and no others. An
/// image the source show lost doesn't stop the import.
#[cfg(feature = "object-library")]
#[test]
fn import_brings_the_files_of_scene_objects_and_boards() {
    let shows = tempfile::tempdir().unwrap();
    let source_dir = shows.path().join("source");
    let source = ShowAssets::at(&source_dir);
    let current = ShowAssets::at(&shows.path().join("current"));
    let image = |letter: &str| format!("{}.png", letter.repeat(64));
    let board = |id: u32, images: &[String]| Board {
        identifiers: identifiers(id, "Board"),
        elements: images
            .iter()
            .map(|image| BoardElement {
                image: Some(image.clone()),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let model = "scene-objects/case.robj".to_string();
    let taken = format!("board-images/{}", image("a"));
    let kept_board = format!("board-images/{}", image("b"));
    for name in [&model, &taken, &kept_board] {
        source.add(name, name.as_bytes()).unwrap();
    }
    let incoming = ShowfileSnapshot {
        scene_objects: vec![SceneObject::new_custom(
            1,
            "Road Case",
            CustomProperties {
                model_path: encode_showfile_object_path(Path::new("case.robj")),
                scale: 1.0,
                color_override: None,
                library_object_name: None,
                library_object_version: None,
                keep_model_origin: false,
            },
        )],
        boards: vec![board(1, &[image("b")]), board(2, &[image("a"), image("c")])],
        ..Default::default()
    };
    let current_show = ShowfileSnapshot {
        boards: vec![board(1, &[])],
        ..Default::default()
    };
    let options = ShowfileImportOptions {
        scene_objects: ShowfileImportPolicy::Overwrite,
        boards: ShowfileImportPolicy::Merge,
        ..Default::default()
    };

    prepare_imported_showfile_assets(&incoming, &current_show, &options, &source_dir, &current)
        .unwrap();

    assert!(!current.contains(&kept_board), "the current board stays");
    for name in [&model, &taken] {
        let copy = current.path(name).unwrap();
        assert_eq!(std::fs::read(copy).unwrap(), name.as_bytes());
    }
}

/// Verifies show-data copy helpers skip the manifest at the top of the folder and keep a file
/// with the same name deeper in the show, such as one inside an FX module.
#[test]
fn copy_directory_recursive_excluding_names_omits_matching_entries() {
    let temp_root = tempfile::tempdir().expect("create temp directory");
    let source_dir = temp_root.path().join("source.nightfall-show");
    let nested_dir = source_dir.join("nested");
    let destination_dir = temp_root.path().join("destination.nightfall-show");

    std::fs::create_dir_all(&nested_dir).expect("create nested source directory");
    std::fs::write(source_dir.join("showfile.json"), b"snapshot").expect("write showfile");
    std::fs::write(
        source_dir.join(SHOWFILE_MANIFEST_FILENAME),
        b"root metadata",
    )
    .expect("write root metadata");
    std::fs::write(
        nested_dir.join(SHOWFILE_MANIFEST_FILENAME),
        b"nested metadata",
    )
    .expect("write nested metadata");
    std::fs::write(nested_dir.join("asset.bin"), b"asset").expect("write asset");

    copy_directory_recursive_excluding_names(
        &source_dir,
        &destination_dir,
        &[SHOWFILE_MANIFEST_FILENAME],
    )
    .expect("copy with excluded metadata");

    assert_eq!(
        std::fs::read(destination_dir.join("showfile.json")).expect("read copied showfile"),
        b"snapshot"
    );
    assert_eq!(
        std::fs::read(destination_dir.join("nested").join("asset.bin")).expect("read copied asset"),
        b"asset"
    );
    assert!(
        !destination_dir.join(SHOWFILE_MANIFEST_FILENAME).exists(),
        "root manifest should be skipped"
    );
    assert_eq!(
        std::fs::read(
            destination_dir
                .join("nested")
                .join(SHOWFILE_MANIFEST_FILENAME)
        )
        .expect("read the nested file"),
        b"nested metadata"
    );
}

/// Verifies show-data copies fail instead of merging into an existing destination.
#[test]
fn copy_directory_recursive_rejects_existing_destination() {
    let temp_root = tempfile::tempdir().expect("create temp directory");
    let source_dir = temp_root.path().join("source.nightfall-show");
    let destination_dir = temp_root.path().join("destination.nightfall-show");

    std::fs::create_dir_all(&source_dir).expect("create source directory");
    std::fs::write(source_dir.join("showfile.json"), b"snapshot").expect("write showfile");
    std::fs::create_dir_all(&destination_dir).expect("create destination directory");

    let error =
        copy_directory_recursive(&source_dir, &destination_dir).expect_err("copy should fail");

    assert!(
        error.contains("already exists"),
        "error should mention the existing destination: {error}"
    );
}

/// Verifies backup revision selections retain their revision and owning showfile names.
#[test]
fn showfile_revision_selection_accepts_timestamped_backup_names() {
    assert_eq!(
        ShowfileRevisionSelection::from_revision_name("default-20260707-151450")
            .expect("default revision should parse")
            .showfile_name,
        "default",
    );
    assert_eq!(
        ShowfileRevisionSelection::from_revision_name(
            "sample-show-20260707-151450-2.nightfall-show",
        )
        .expect("collision-suffixed named revision should parse")
        .showfile_name,
        "sample-show",
    );
    assert!(
        ShowfileRevisionSelection::from_revision_name("default-not-a-timestamp").is_err(),
        "invalid revision names should be rejected"
    );
}

/// Verify loading a snapshot replaces stale definitions and settings in an existing world.
#[test]
fn load_in_place_replaces_stale_world_state() {
    let mut source_world = setup_world();
    seed_world(&mut source_world);
    let source_snapshot = collect_snapshot(&mut source_world);

    let mut target_world = setup_world();
    seed_world(&mut target_world);

    let stale_fixture = Fixture {
        identifiers: identifiers(99, "stale-fixture"),
        elements: vec![FixtureElement::default()],
        ..Default::default()
    };
    target_world
        .resource_mut::<FixtureDataProviderExt>()
        .inner
        .add(stale_fixture)
        .expect("stale fixture should be added");

    target_world
        .resource::<GlobalVariables>()
        .set("stale-only", VariableValue::Float(7.0));

    let stale_clip = Clip {
        identifiers: identifiers(199, "stale-clip"),
        ..Default::default()
    };
    target_world.spawn(stale_clip);

    let stale_blueprint = Blueprint {
        identifiers: identifiers(299, "stale-blueprint"),
        ..Default::default()
    };
    target_world
        .resource_mut::<DataProvider<Blueprint>>()
        .add(stale_blueprint)
        .expect("stale blueprint should be added");
    {
        let mut stale_settings = target_world.resource_mut::<ProgrammingSettings>();
        stale_settings.auto_select = false;
        stale_settings.selection_flatten_policy = SelectionFlattenPolicy::Silent;
    }
    {
        let mut stale_settings = target_world.resource_mut::<IoRuntimeSettings>();
        stale_settings.network_interface = Some("stale0".to_string());
        stale_settings.input_signal_loss_policy = InputSignalLossPolicy::Hold;
    }

    load_snapshot_in_place(&mut target_world, source_snapshot);
    let restored_snapshot = collect_snapshot(&mut target_world);

    assert_eq!(restored_snapshot.fixtures.len(), 1);
    assert_eq!(restored_snapshot.clips.len(), 1);
    assert_eq!(restored_snapshot.blueprints.len(), 1);
    assert_eq!(restored_snapshot.fixtures[0].identifiers.id, 1);
    assert_eq!(restored_snapshot.clips[0].identifiers.id, 11);
    assert_eq!(restored_snapshot.blueprints[0].identifiers.id, 6);
    assert!(!restored_snapshot.variables.contains_key("stale-only"));
    let programming = restored_snapshot.settings_section(&ProgrammingSettings::SECTION);
    assert!(programming.auto_select);
    assert_eq!(
        programming.selection_flatten_policy,
        SelectionFlattenPolicy::Prompt
    );
    let io_settings = restored_snapshot.settings_section(&IO_SETTINGS_SECTION);
    assert_eq!(io_settings.network_interface.as_deref(), Some("en0"));
    assert_eq!(
        io_settings.input_signal_loss_policy,
        InputSignalLossPolicy::ClearAfterTimeout {}
    );
    assert_eq!(
        io_settings.input_signal_loss_timeout,
        std::time::Duration::from_millis(777)
    );

    let mut transport_layer_query = target_world.query_filtered::<(), With<TransportInputLayer>>();
    assert_eq!(transport_layer_query.iter(&target_world).count(), 1);
    let mut manual_layer_query = target_world.query_filtered::<(), With<ManualAssertionLayer>>();
    assert_eq!(manual_layer_query.iter(&target_world).count(), 1);
}

#[test]
fn load_in_place_validation_failure_preserves_existing_world_state() {
    let mut target_world = setup_world();
    seed_world(&mut target_world);
    let baseline_snapshot = collect_snapshot(&mut target_world);

    let road_case = |id: u32, version: &str| {
        SceneObject::new_custom(
            id,
            "Road Case",
            CustomProperties {
                model_path: format!("show-{version}"),
                scale: 1.0,
                color_override: None,
                library_object_name: Some("Road Case".to_string()),
                library_object_version: Some(version.to_string()),
                keep_model_origin: false,
            },
        )
    };

    let invalid_snapshot = ShowfileSnapshot {
        faders: Vec::new(),
        metadata: ShowfileMetadata::default(),
        fixtures: vec![],
        fixture_geometries: Vec::new(),
        variables: BTreeMap::new(),
        routes: RoutesSnapshot {
            input: vec![],
            output: vec![],
            disabled: vec![],
        },
        #[cfg(feature = "midi")]
        midi_mappings: vec![],
        #[cfg(feature = "midi")]
        midi_devices: vec![],
        #[cfg(feature = "osc")]
        osc_mappings: vec![],
        scene_objects: vec![road_case(401, "v1"), road_case(402, "v2")],
        cues: vec![],
        sequences: vec![],
        groups: vec![],
        masters: vec![],
        blueprints: vec![],
        color_paths: vec![],
        color_path_defaults: vec![],
        fx: vec![],
        fx_module: vec![],
        step_fx: vec![],
        flows: vec![],
        timecodes: vec![],
        timelines: vec![],
        clips: vec![],
        boards: vec![],
        macros: vec![],
        parked: vec![],
        settings: Default::default(),
        tempo: Default::default(),
    };

    let result = try_load_snapshot_in_place(&mut target_world, invalid_snapshot);
    assert!(result.is_err(), "invalid snapshot should fail validation");
    let error = result.expect_err("expected scene object version validation error");
    assert!(error.contains("multiple versions of scene object asset"));

    let after_snapshot = collect_snapshot(&mut target_world);
    let baseline_value = serde_json::to_value(baseline_snapshot).expect("snapshot to value");
    let after_value = serde_json::to_value(after_snapshot).expect("snapshot to value");
    assert_eq!(after_value, baseline_value);
}

/// Verify restored fixtures initialize a built-in virtual dimmer to its full-scale default.
#[test]
fn load_initializes_virtual_dimmer_to_full_scale() {
    let mut world = setup_world();
    let fixture_uid = Uuid::from_u128(42);

    let fixture = Fixture {
        identifiers: Identifiers {
            id: 1,
            uid: fixture_uid,
            label: "fixture-vdim".to_string(),
        },
        elements: vec![FixtureElement {
            label: "Element 1".to_string(),
            parameters: vec![
                nightfall_fixtures::library::virtual_dimmer::virtual_dimmer_parameter(),
                ParameterMetadata {
                    attribute: Attribute::Red,
                    native_unit: Attribute::Red.native_unit(),
                    value_polarity: Attribute::Red.value_polarity(),
                    ..Default::default()
                },
            ],
        }],
        ..Default::default()
    };

    apply_snapshot(
        &mut world,
        ShowfileSnapshot {
            faders: Vec::new(),
            metadata: ShowfileMetadata::default(),
            fixtures: vec![fixture],
            fixture_geometries: Vec::new(),
            variables: BTreeMap::new(),
            settings: Default::default(),
            tempo: Default::default(),
            routes: RoutesSnapshot {
                input: vec![],
                output: vec![],
                disabled: vec![],
            },
            #[cfg(feature = "midi")]
            midi_mappings: vec![],
            #[cfg(feature = "midi")]
            midi_devices: vec![],
            #[cfg(feature = "osc")]
            osc_mappings: vec![],
            scene_objects: vec![],
            cues: vec![],
            sequences: vec![],
            groups: vec![],
            masters: vec![],
            blueprints: vec![],
            color_paths: vec![],
            color_path_defaults: vec![],
            fx: vec![],
            fx_module: vec![],
            step_fx: vec![],
            flows: vec![],
            timecodes: vec![],
            timelines: vec![],
            clips: vec![],
            boards: vec![],
            macros: vec![],
            parked: vec![],
        },
    );

    let fixture_ref = FixtureRef {
        fixture_uid,
        index: Some(1),
    };

    let vdim_entity = {
        let fixture_data_provider = world.resource::<FixtureDataProviderExt>();
        fixture_data_provider
            .try_parameter_for_element_attribute(&fixture_ref, &Attribute::Intensity)
            .expect("virtual dimmer parameter should exist")
            .entity()
    };

    let red_entity = {
        let fixture_data_provider = world.resource::<FixtureDataProviderExt>();
        fixture_data_provider
            .try_parameter_for_element_attribute(&fixture_ref, &Attribute::Red)
            .expect("red parameter should exist")
            .entity()
    };

    let vdim = world
        .get::<Parameter>(vdim_entity)
        .expect("virtual dimmer component should exist");
    assert_eq!(vdim.values.default_value, 255.0);
    assert_eq!(vdim.values.current_value, 255.0);

    let red = world
        .get::<Parameter>(red_entity)
        .expect("red component should exist");
    assert_eq!(red.values.default_value, 0.0);
    assert_eq!(red.values.current_value, 0.0);
}

#[test]
fn load_materializes_timecodes_and_timelines() {
    let mut world = setup_world();
    let timecode_uid = Uuid::new_v4();
    let timeline_uid = Uuid::new_v4();

    let timecode = Timecode {
        identifiers: Identifiers {
            id: 11,
            uid: timecode_uid,
            label: "tc-11".to_string(),
        },
        ..Default::default()
    };

    let timeline = Timeline {
        identifiers: Identifiers {
            id: 22,
            uid: timeline_uid,
            label: "tl-22".to_string(),
        },
        timecode_uid,
        ..Default::default()
    };

    apply_snapshot(
        &mut world,
        ShowfileSnapshot {
            faders: Vec::new(),
            metadata: ShowfileMetadata::default(),
            fixtures: vec![],
            fixture_geometries: Vec::new(),
            variables: BTreeMap::new(),
            settings: Default::default(),
            tempo: Default::default(),
            routes: RoutesSnapshot {
                input: vec![],
                output: vec![],
                disabled: vec![],
            },
            #[cfg(feature = "midi")]
            midi_mappings: vec![],
            #[cfg(feature = "midi")]
            midi_devices: vec![],
            #[cfg(feature = "osc")]
            osc_mappings: vec![],
            scene_objects: vec![],
            cues: vec![],
            sequences: vec![],
            groups: vec![],
            masters: vec![],
            blueprints: vec![],
            color_paths: vec![],
            color_path_defaults: vec![],
            fx: vec![],
            fx_module: vec![],
            step_fx: vec![],
            flows: vec![],
            timecodes: vec![timecode],
            timelines: vec![timeline],
            clips: vec![],
            boards: vec![],
            macros: vec![],
            parked: vec![],
        },
    );

    let timecode_generators = world.query::<&TimecodeGenerator>().iter(&world).count();
    let materialized_timelines = world.query::<&MaterializedTimeline>().iter(&world).count();

    assert_eq!(timecode_generators, 1);
    assert_eq!(materialized_timelines, 1);
}
