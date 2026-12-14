// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! WebSocket integration and semantic outcomes for fixture-library commands.

use bevy_ecs::prelude::*;
use nightfall_engine::prelude::*;
use nightfall_fixtures::library::catalog::BUILTIN_SOURCE_FORMAT;
use nightfall_fixtures::library::commands::{
    FixtureLibraryCommandResult, FixtureLibraryCommandSuccess, LibraryRevisionDetails,
    LibraryRevisionMode, fixture_profile_not_found, publish_available_fixtures,
    publish_fixture_profile,
};
use nightfall_fixtures::library::instantiate::{
    LibraryFixtureRequest, LibraryFixtureStore, LibraryFixtureTemplate,
};

use crate::commands::{
    AvailableFixtureInfo, FixtureLibraryCommand, FixtureLibraryEntry, GetFixtureProfileResponse,
    ListAvailableFixturesResponse, UnloadableFixtureFileId,
};
use crate::manager::{FixtureLibraryManager, FixtureProfile, FixtureSource};
use crate::watcher::{FixtureLibraryEvent, UnwatchedLibrary};

/// Applies fixture-library commands and emits one domain-local result per request.
pub fn handle_fixture_library_commands(
    mut events: MessageReader<CommandEnvelope<FixtureLibraryCommand>>,
    mut library: ResMut<FixtureLibraryManager>,
    mut store: LibraryFixtureStore,
    broadcaster: Res<ClientEventSink>,
    mut results: MessageWriter<FixtureLibraryCommandResult>,
    unwatched: Option<Res<UnwatchedLibrary>>,
    mut library_events: MessageWriter<FixtureLibraryEvent>,
) {
    for event in events.read() {
        let result = match &event.command {
            FixtureLibraryCommand::ListAvailableFixtures => {
                list_available_fixtures(&library, &broadcaster)
                    .map(FixtureLibraryCommandSuccess::AvailableFixtures)
            }
            FixtureLibraryCommand::GetFixtureProfile {
                make,
                model,
                mode,
                asset_etag,
            } => get_fixture_profile(
                &library,
                make,
                model,
                asset_etag.as_deref(),
                mode.as_deref(),
                &broadcaster,
            )
            .map(Box::new)
            .map(FixtureLibraryCommandSuccess::FixtureProfile),
            FixtureLibraryCommand::RefreshLibrary => refresh_library(&mut library),
            FixtureLibraryCommand::CreateFixtureFromLibrary {
                id,
                make,
                model,
                mode,
                asset_etag,
                label,
                update_existing_ids,
                update_existing_only,
            } => create_fixtures_from_library(
                &mut store,
                event,
                &library,
                make,
                model,
                asset_etag.as_deref(),
                mode,
                &LibraryFixtureRequest::single(
                    *id,
                    label.as_deref(),
                    update_existing_ids,
                    *update_existing_only,
                ),
            ),
            FixtureLibraryCommand::CreateFixturesFromLibrary {
                make,
                model,
                mode,
                asset_etag,
                fixtures: instances,
                update_existing_ids,
            } => create_fixtures_from_library(
                &mut store,
                event,
                &library,
                make,
                model,
                asset_etag.as_deref(),
                mode,
                &LibraryFixtureRequest {
                    instances: instances.clone(),
                    update_existing_ids,
                },
            ),
            FixtureLibraryCommand::GetRevisionDetails {
                make,
                model,
                asset_etag,
            } => revision_details(&library, make, model, asset_etag)
                .map(FixtureLibraryCommandSuccess::RevisionDetails),
            FixtureLibraryCommand::UpdateFixturesToRevision {
                make,
                model,
                asset_etag,
                fixtures: updates,
            } => store
                .update_to_revision(event.command_id, event.undo_id, updates, |mode| {
                    library_template(&library, make, model, Some(asset_etag), mode)
                })
                .map(|()| FixtureLibraryCommandSuccess::Applied),
            FixtureLibraryCommand::UploadFixture { filename, content } => {
                upload_fixture(&library, filename, content).map(|path| {
                    if unwatched.is_some() {
                        library_events.write(FixtureLibraryEvent::FileChanged { path });
                    }
                    FixtureLibraryCommandSuccess::Applied
                })
            }
            FixtureLibraryCommand::DeleteFixtures(entries) => {
                delete_fixtures(&mut library, entries)
            }
            FixtureLibraryCommand::DeleteUnloadableFiles(files) => {
                delete_unloadable_files(&mut library, files, &broadcaster)
            }
        };
        results.write(FixtureLibraryCommandResult::new(event.command_id, result));
    }
}

/// Builds and publishes the current list of available fixture profiles.
fn list_available_fixtures(
    library: &FixtureLibraryManager,
    broadcaster: &ClientEventSink,
) -> Result<ListAvailableFixturesResponse, CommandError> {
    let response = available_fixtures(library);
    publish_available_fixtures(broadcaster, &response);
    Ok(response)
}

/// Lists every loaded profile alongside the library files that failed to load.
fn available_fixtures(library: &FixtureLibraryManager) -> ListAvailableFixturesResponse {
    ListAvailableFixturesResponse {
        fixtures: library
            .list_fixtures()
            .into_iter()
            .map(available_fixture_info)
            .collect(),
        unloadable: library.list_unloadable().to_vec(),
    }
}

/// Builds and publishes one requested fixture profile and optional preview fixture.
fn get_fixture_profile(
    library: &FixtureLibraryManager,
    make: &str,
    model: &str,
    revision: Option<&str>,
    mode: Option<&str>,
    broadcaster: &ClientEventSink,
) -> Result<GetFixtureProfileResponse, CommandError> {
    let profile = library
        .find_revision(make, model, revision)
        .ok_or_else(|| fixture_profile_not_found(make, model))?;
    let info = available_fixture_info(profile);
    let modes = profile.mode_names();
    let requested_mode = mode.map(str::to_string).or_else(|| modes.first().cloned());
    let (fixture, geometry) = match requested_mode.as_ref() {
        Some(mode) => library
            .create_fixture_from_revision(make, model, Some(&profile.revision), mode, 0)
            .map(|(fixture, geometry)| (Some(fixture), geometry))
            .map_err(|error| {
                CommandError::new(
                    "fixture_library.profile_failed",
                    format!("Failed to load fixture profile: {error}"),
                )
            })?,
        None => (None, None),
    };
    let response = GetFixtureProfileResponse {
        info,
        requested_mode,
        fixture,
        geometry,
    };
    publish_fixture_profile(broadcaster, &response);
    Ok(response)
}

/// Rescans the fixture library and reports whether the refreshed index is usable.
fn refresh_library(
    library: &mut FixtureLibraryManager,
) -> Result<FixtureLibraryCommandSuccess, CommandError> {
    library.scan().map_err(|error| {
        CommandError::new(
            "fixture_library.refresh_failed",
            format!("Failed to refresh fixture library: {error}"),
        )
    })?;
    tracing::info!(count = library.fixture_count(), "fixture_library_refreshed");
    Ok(FixtureLibraryCommandSuccess::Applied)
}

/// Stores one uploaded fixture definition in the library directory and returns its path.
fn upload_fixture(
    library: &FixtureLibraryManager,
    filename: &str,
    content: &[u8],
) -> Result<std::path::PathBuf, CommandError> {
    library.upload_fixture(filename, content).map_err(|error| {
        CommandError::new(
            "fixture_library.upload_failed",
            format!("Failed to upload fixture {filename}: {error}"),
        )
    })
}

/// Deletes requested fixture profiles and reports every failed entry.
fn delete_fixtures(
    library: &mut FixtureLibraryManager,
    fixtures: &[FixtureLibraryEntry],
) -> Result<FixtureLibraryCommandSuccess, CommandError> {
    let errors = fixtures
        .iter()
        .filter_map(|fixture| {
            library
                .delete_fixture_revision(
                    &fixture.make,
                    &fixture.model,
                    fixture.asset_etag.as_deref(),
                )
                .err()
                .map(|error| format!("{} {}: {error}", fixture.make, fixture.model))
        })
        .collect::<Vec<_>>();
    if errors.is_empty() {
        return Ok(FixtureLibraryCommandSuccess::Applied);
    }
    Err(CommandError::new(
        "fixture_library.delete_failed",
        format!("Failed to delete some fixtures: {}", errors.join(", ")),
    )
    .with_details(serde_json::json!({ "errors": errors })))
}

/// Deletes library files that failed to load, then publishes the listing without them. The
/// file watcher covers only the installed library, so the listing is not left to a rescan.
fn delete_unloadable_files(
    library: &mut FixtureLibraryManager,
    files: &[UnloadableFixtureFileId],
    broadcaster: &ClientEventSink,
) -> Result<FixtureLibraryCommandSuccess, CommandError> {
    let errors = files
        .iter()
        .filter_map(|file| {
            library
                .delete_unloadable(file)
                .err()
                .map(|error| format!("{}: {error}", file.file_name))
        })
        .collect::<Vec<_>>();
    publish_available_fixtures(broadcaster, &available_fixtures(library));
    if errors.is_empty() {
        return Ok(FixtureLibraryCommandSuccess::Applied);
    }
    Err(CommandError::new(
        "fixture_library.delete_failed",
        format!("Failed to delete some files: {}", errors.join(", ")),
    )
    .with_details(serde_json::json!({ "errors": errors })))
}

/// Converts the requested library revision once, then validates and commits every
/// requested creation and update as one undo step.
fn create_fixtures_from_library(
    store: &mut LibraryFixtureStore,
    event: &CommandEnvelope<FixtureLibraryCommand>,
    library: &FixtureLibraryManager,
    make: &str,
    model: &str,
    revision: Option<&str>,
    mode: &str,
    request: &LibraryFixtureRequest<'_>,
) -> Result<FixtureLibraryCommandSuccess, CommandError> {
    store.create(event.command_id, event.undo_id, request, || {
        library_template(library, make, model, revision, mode)
    })?;
    Ok(FixtureLibraryCommandSuccess::Applied)
}

/// Describes one library revision for an update review: every mode converted to the
/// fixture it builds (or why it can't be), and the GDTF revision notes.
fn revision_details(
    library: &FixtureLibraryManager,
    make: &str,
    model: &str,
    asset_etag: &str,
) -> Result<LibraryRevisionDetails, CommandError> {
    let profile = library
        .find_revision(make, model, Some(asset_etag))
        .ok_or_else(|| fixture_profile_not_found(make, model))?;
    let modes = profile
        .mode_names()
        .into_iter()
        .map(|name| {
            match library.create_fixture_from_revision(make, model, Some(asset_etag), &name, 0) {
                Ok((fixture, _)) => LibraryRevisionMode {
                    name,
                    fixture: Some(fixture),
                    error: None,
                },
                Err(error) => LibraryRevisionMode {
                    name,
                    fixture: None,
                    error: Some(error.to_string()),
                },
            }
        })
        .collect();
    let revision_notes = match &profile.source {
        FixtureSource::Gdtf(metadata) => metadata.revision_notes.clone(),
        FixtureSource::Ofl(_) | FixtureSource::BuiltIn { .. } => Vec::new(),
    };
    Ok(LibraryRevisionDetails {
        modes,
        revision_notes,
    })
}

/// Converts one mode of a library revision, or the default revision when none is named,
/// into the fixture template new and updated fixtures are copied from.
fn library_template(
    library: &FixtureLibraryManager,
    make: &str,
    model: &str,
    revision: Option<&str>,
    mode: &str,
) -> Result<LibraryFixtureTemplate, CommandError> {
    let profile = library
        .find_revision(make, model, revision)
        .ok_or_else(|| fixture_profile_not_found(make, model))?;
    let asset_etag = profile.revision.clone();
    let (fixture, _) = library
        .create_fixture_from_revision(make, model, Some(&asset_etag), mode, 0)
        .map_err(|error| {
            CommandError::new(
                "fixture_library.create_failed",
                format!("Failed to create fixture: {error}"),
            )
        })?;
    Ok(LibraryFixtureTemplate {
        fixture,
        asset_etag,
    })
}

/// Broadcasts available fixtures when a library scan completes.
pub fn send_available_fixtures_on_change(
    library: Res<FixtureLibraryManager>,
    broadcaster: Res<ClientEventSink>,
    mut events: MessageReader<FixtureLibraryEvent>,
) {
    for event in events.read() {
        if !matches!(event, FixtureLibraryEvent::ScanCompleted { .. }) {
            continue;
        }
        publish_available_fixtures(&broadcaster, &available_fixtures(&library));
    }
}

/// Converts a fixture profile into its transport-facing summary.
fn available_fixture_info(profile: &FixtureProfile) -> AvailableFixtureInfo {
    AvailableFixtureInfo {
        make: profile.make.clone(),
        model: profile.model.clone(),
        modes: profile.mode_names(),
        source_format: match &profile.source {
            FixtureSource::Gdtf(_) => "GDTF".to_string(),
            FixtureSource::Ofl(_) => "OFL".to_string(),
            FixtureSource::BuiltIn { .. } => BUILTIN_SOURCE_FORMAT.to_string(),
        },
        asset_etag: profile.revision.clone(),
        gdtf_fixture_type_id: match &profile.source {
            FixtureSource::Gdtf(metadata) => metadata.fixture_type_id.clone(),
            FixtureSource::Ofl(_) | FixtureSource::BuiltIn { .. } => None,
        },
        gdtf_revision: match &profile.source {
            FixtureSource::Gdtf(metadata) => metadata.revision.clone(),
            FixtureSource::Ofl(_) | FixtureSource::BuiltIn { .. } => None,
        },
        gdtf_revision_date: match &profile.source {
            FixtureSource::Gdtf(metadata) => metadata.revision_date.clone(),
            FixtureSource::Ofl(_) | FixtureSource::BuiltIn { .. } => None,
        },
        gdtf_data_version: match &profile.source {
            FixtureSource::Gdtf(metadata) => metadata.data_version.clone(),
            FixtureSource::Ofl(_) | FixtureSource::BuiltIn { .. } => None,
        },
        file_name: profile
            .file_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        missing_3d_model: matches!(&profile.source, FixtureSource::Gdtf(metadata) if !metadata.has_models),
    }
}

#[cfg(test)]
mod tests {
    use bevy_app::{App, Update};
    use bevy_ecs::message::Messages;
    use nightfall_fixtures::library::commands::finish_fixture_library_commands;
    use nightfall_fixtures::prelude::FixtureDataProviderExt;
    use tempfile::TempDir;

    use super::*;

    /// Creates a focused app containing the fixture-library command lifecycle.
    fn fixture_library_app(temp_dir: &TempDir) -> App {
        let mut app = App::new();
        app.insert_resource(
            FixtureLibraryManager::with_path(temp_dir.path().to_path_buf())
                .expect("fixture library should initialize"),
        );
        app.init_resource::<FixtureDataProviderExt>();
        app.init_resource::<CommandTracker>();
        app.add_message::<CommandEnvelope<FixtureLibraryCommand>>();
        app.add_message::<FixtureLibraryCommandResult>();
        app.add_message::<FixtureLibraryEvent>();
        app.add_message::<CommandResult>();
        app.add_message::<CommandReply>();
        app.add_message::<FinishedCommand>();
        app.add_message::<CommandNoticeReply>();
        let (sender, _receiver) = async_channel::unbounded();
        app.insert_resource(ClientEventSink::new(sender));
        app.add_systems(
            Update,
            (
                handle_fixture_library_commands,
                finish_fixture_library_commands,
            )
                .chain(),
        );
        app
    }

    /// Registers and submits one fixture-library command to the focused app.
    fn submit_command(app: &mut App, command: FixtureLibraryCommand) -> CommandId {
        let envelope = CommandEnvelope::new(command, CommandOrigin::WebUi, ReplyTarget::Detached);
        let command_id = envelope.command_id;
        app.world_mut()
            .resource_mut::<CommandTracker>()
            .register(&envelope)
            .expect("fixture-library command should register");
        app.world_mut().write_message(envelope);
        command_id
    }

    /// Drains the terminal result produced by one fixture-library command.
    fn take_result(app: &mut App) -> CommandResult {
        app.world_mut()
            .resource_mut::<Messages<CommandResult>>()
            .drain()
            .next()
            .expect("fixture-library command should produce a terminal result")
    }

    /// Verifies fixture-list domain data is returned through the terminal result.
    #[test]
    fn list_available_fixtures_returns_typed_output() {
        let temp_dir = TempDir::new().expect("temporary library directory should exist");
        let mut app = fixture_library_app(&temp_dir);
        submit_command(&mut app, FixtureLibraryCommand::ListAvailableFixtures);

        app.update();

        assert!(matches!(
            take_result(&mut app).outcome,
            CommandOutcome::Succeeded { output: Some(ref output) }
                if output.value["fixtures"].as_array().is_some_and(|fixtures| !fixtures.is_empty())
        ));
    }

    /// Verifies revision details list every mode with the fixture it builds and the GDTF
    /// revision notes, oldest first.
    #[test]
    fn revision_details_list_modes_and_revision_notes() {
        use crate::testing::{ChannelSpec, GdtfBuilder, GeometrySpec, ModeSpec};

        let temp_dir = TempDir::new().expect("temporary library directory should exist");
        GdtfBuilder::new("Notes Test", "Wash")
            .geometry(GeometrySpec::generic("Body"))
            .mode(ModeSpec::new("Basic", "Body").channel(ChannelSpec::new("Body", "Dimmer", &[1])))
            .mode(ModeSpec::new("Extended", "Body").channel(ChannelSpec::new(
                "Body",
                "Dimmer",
                &[1, 2],
            )))
            .revision("Created")
            .revision("Added extended mode")
            .write_to(&temp_dir.path().join("wash.gdtf"));
        let mut app = fixture_library_app(&temp_dir);
        let revision = app
            .world()
            .resource::<FixtureLibraryManager>()
            .find_fixture("Notes Test", "Wash")
            .expect("test GDTF should be indexed")
            .revision
            .clone();
        submit_command(
            &mut app,
            FixtureLibraryCommand::GetRevisionDetails {
                make: "Notes Test".to_string(),
                model: "Wash".to_string(),
                asset_etag: revision,
            },
        );

        app.update();

        let CommandOutcome::Succeeded {
            output: Some(output),
        } = take_result(&mut app).outcome
        else {
            panic!("revision details should succeed with output");
        };
        let details: LibraryRevisionDetails =
            serde_json::from_value(output.value).expect("output should be revision details");
        assert_eq!(
            details
                .modes
                .iter()
                .map(|mode| (mode.name.as_str(), mode.fixture.is_some()))
                .collect::<Vec<_>>(),
            vec![("Basic", true), ("Extended", true)]
        );
        assert_eq!(
            details
                .revision_notes
                .iter()
                .map(|note| note.text.as_str())
                .collect::<Vec<_>>(),
            vec!["Created", "Added extended mode"]
        );
    }

    /// Verifies an unknown profile returns one stable fixture-library failure.
    #[test]
    fn get_missing_fixture_profile_returns_failure() {
        let temp_dir = TempDir::new().expect("temporary library directory should exist");
        let mut app = fixture_library_app(&temp_dir);
        submit_command(
            &mut app,
            FixtureLibraryCommand::GetFixtureProfile {
                asset_etag: None,
                make: "Missing".to_string(),
                model: "Fixture".to_string(),
                mode: None,
            },
        );

        app.update();

        assert!(matches!(
            take_result(&mut app).outcome,
            CommandOutcome::Failed(CommandError { ref code, .. })
                if code == "fixture_library.not_found"
        ));
    }

    /// Verifies a created fixture is stored before terminal success is published.
    #[test]
    fn create_fixture_mutates_before_success() {
        let temp_dir = TempDir::new().expect("temporary library directory should exist");
        let mut app = fixture_library_app(&temp_dir);
        let (make, model, mode) = {
            let library = app.world().resource::<FixtureLibraryManager>();
            let profile = library
                .list_fixtures()
                .into_iter()
                .next()
                .expect("built-in fixture should exist");
            (
                profile.make.clone(),
                profile.model.clone(),
                profile
                    .default_mode()
                    .expect("built-in fixture should expose a mode"),
            )
        };
        let command_id = submit_command(
            &mut app,
            FixtureLibraryCommand::CreateFixtureFromLibrary {
                asset_etag: None,
                id: 77,
                make,
                model,
                mode,
                label: Some("Lifecycle Fixture".to_string()),
                update_existing_ids: Vec::new(),
                update_existing_only: false,
            },
        );

        app.update();

        assert_eq!(
            app.world()
                .resource::<FixtureDataProviderExt>()
                .inner
                .from_id(77)
                .expect("created fixture should be stored")
                .identifiers
                .label,
            "Lifecycle Fixture"
        );
        let result = take_result(&mut app);
        assert_eq!(result.command_id, command_id);
        assert_eq!(result.outcome, CommandOutcome::succeeded());
    }

    /// Verifies a GDTF batch stores every instance, tagged with the revision, before
    /// terminal success is published.
    #[test]
    fn create_fixtures_batch_stores_every_gdtf_instance() {
        use crate::testing::{ChannelSpec, GdtfBuilder, GeometrySpec, ModeSpec};

        let temp_dir = TempDir::new().expect("temporary library directory should exist");
        GdtfBuilder::new("Batch Test", "Wash")
            .geometry(GeometrySpec::generic("Body"))
            .mode(ModeSpec::new("Mode", "Body").channel(ChannelSpec::new("Body", "Dimmer", &[1])))
            .write_to(&temp_dir.path().join("wash.gdtf"));
        let mut app = fixture_library_app(&temp_dir);
        let revision = app
            .world()
            .resource::<FixtureLibraryManager>()
            .find_fixture("Batch Test", "Wash")
            .expect("test GDTF should be indexed")
            .revision
            .clone();
        submit_command(
            &mut app,
            FixtureLibraryCommand::CreateFixturesFromLibrary {
                make: "Batch Test".to_string(),
                model: "Wash".to_string(),
                mode: "Mode".to_string(),
                asset_etag: Some(revision.clone()),
                fixtures: (10..13)
                    .map(
                        |id| nightfall_fixtures::library::commands::LibraryFixtureInstance {
                            id,
                            label: Some(format!("Wash {id}")),
                        },
                    )
                    .collect(),
                update_existing_ids: Vec::new(),
            },
        );

        app.update();

        assert_eq!(take_result(&mut app).outcome, CommandOutcome::succeeded());
        let fixtures = app.world().resource::<FixtureDataProviderExt>();
        for id in 10..13 {
            let fixture = fixtures
                .inner
                .from_id(id)
                .expect("batch instance should be stored");
            assert_eq!(fixture.identifiers.label, format!("Wash {id}"));
            assert_eq!(
                fixture.library_asset_etag.as_deref(),
                Some(revision.as_str())
            );
        }
    }

    /// Verifies a rejected multi-fixture update leaves earlier valid targets unchanged.
    #[test]
    fn rejected_fixture_update_is_atomic() {
        let temp_dir = TempDir::new().expect("temporary library directory should exist");
        let mut app = fixture_library_app(&temp_dir);
        let (make, model, mode, fixture) = {
            let library = app.world().resource::<FixtureLibraryManager>();
            let profile = library
                .list_fixtures()
                .into_iter()
                .next()
                .expect("built-in fixture should exist");
            let mode = profile
                .default_mode()
                .expect("built-in fixture should expose a mode");
            let fixture = library
                .create_fixture(&profile.make, &profile.model, &mode, 1)
                .expect("built-in fixture should instantiate")
                .0;
            (profile.make.clone(), profile.model.clone(), mode, fixture)
        };
        app.world_mut()
            .resource_mut::<FixtureDataProviderExt>()
            .inner
            .add(fixture)
            .expect("existing fixture should be stored");
        submit_command(
            &mut app,
            FixtureLibraryCommand::CreateFixtureFromLibrary {
                asset_etag: None,
                id: 99,
                make,
                model,
                mode,
                label: None,
                update_existing_ids: vec![1, 404],
                update_existing_only: true,
            },
        );

        app.update();

        let stored = app
            .world()
            .resource::<FixtureDataProviderExt>()
            .inner
            .from_id(1)
            .expect("existing fixture should remain");
        assert_eq!(stored.library_asset_etag, None);
        drop(stored);
        assert!(matches!(
            take_result(&mut app).outcome,
            CommandOutcome::Failed(CommandError { ref code, .. })
                if code == "fixture_library.fixture_not_found"
        ));
    }
}
