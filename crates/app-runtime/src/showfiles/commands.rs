// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Showfile command routing for showfile lifecycle operations.

use super::*;

/// Resolves the showfile name targeted by a save command.
pub(super) fn effective_save_showfile_name(
    command: &ShowfileCommand,
    current_showfile: &CurrentShowfile,
) -> Result<Option<String>, String> {
    match command {
        ShowfileCommand::SaveNamedShowfile(name) => current_showfile_name(Some(name)),
        ShowfileCommand::SaveShowfile => Ok(current_showfile.name().map(str::to_string)),
        _ => Ok(None),
    }
}

/// Have the fixture library look up the show's fixture files again after a save moved them out
/// of the draft, since it remembers the path of each file it loaded.
fn refresh_fixture_files(commands: &mut Commands, stored_assets: &[String]) {
    #[cfg(feature = "fixture-library")]
    if let Some(name) = stored_assets
        .iter()
        .find(|name| name.starts_with("fixtures/"))
    {
        use nightfall_fixture_library::watcher::FixtureLibraryEvent;
        let path = std::path::PathBuf::from(name);
        commands.queue(move |world: &mut World| {
            if let Some(mut events) = world.get_resource_mut::<Messages<FixtureLibraryEvent>>() {
                events.write(FixtureLibraryEvent::FileRemoved { path });
            }
        });
    }
    #[cfg(not(feature = "fixture-library"))]
    let _ = (commands, stored_assets);
}

/// Routes showfile save/load commands and emits their terminal command results.
pub fn handle_events(
    mut showfile_state: ParamSet<(ShowfileSaveState, ShowfileLoadState)>,
    mut pending_world_swap_request: Option<ResMut<crate::PendingWorldSwapRequest>>,
    mut current_showfile: ResMut<CurrentShowfile>,
    mut clean_snapshot_hash: ResMut<ShowfileCleanSnapshotHash>,
    mut draft_save_status: ResMut<DraftSaveStatus>,
    settings_registry: Option<Res<SettingsRegistry>>,
    app_state: Res<bevy_state::state::State<AppState>>,
    mut commands: Commands,
    mut events: MessageReader<CommandEnvelope<ShowfileCommand>>,
    mut responder: CommandResponder,
    mut ui_notifications: MessageWriter<UiNotification>,
) {
    for event in events.read() {
        match &event.command {
            ShowfileCommand::NewShowfile | ShowfileCommand::NewNamedShowfile(_) => {
                if let Some(pending_world_swap_request) = pending_world_swap_request.as_deref_mut()
                {
                    let (showfile_name, include_sample_data) = match &event.command {
                        ShowfileCommand::NewNamedShowfile(options) => {
                            (Some(options.name.as_str()), options.include_sample_data)
                        }
                        _ => (None, false),
                    };
                    pending_world_swap_request.request_new_showfile(
                        event.command_id.into(),
                        showfile_name,
                        include_sample_data,
                    );
                    continue;
                }

                fail_showfile_command(
                    &mut responder,
                    event.command_id,
                    "new showfile requires world swap support".to_string(),
                );
            }

            ShowfileCommand::SaveShowfile | ShowfileCommand::SaveNamedShowfile(_) => {
                let showfile_name =
                    match effective_save_showfile_name(&event.command, &current_showfile) {
                        Ok(showfile_name) => showfile_name,
                        Err(error) => {
                            fail_showfile_command(&mut responder, event.command_id, error);
                            continue;
                        }
                    };
                // Saving a failover pair's show under a new name makes it one of this
                // computer's own showfiles.
                let leaves_failover_storage = nightfall::show_storage_is_failover()
                    && showfile_name.as_deref() != current_showfile.name();
                if leaves_failover_storage {
                    select_library_show_storage();
                }
                let mut showfile_save_state = showfile_state.p0();
                match save_showfile(&mut showfile_save_state, showfile_name.as_deref()) {
                    Err(error) => {
                        if leaves_failover_storage {
                            nightfall::set_show_storage_failover(true);
                        }
                        tracing::error!("Failed to save showfile: {}", error);
                        fail_showfile_command(&mut responder, event.command_id, error);
                    }
                    Ok(SavedShowfile {
                        baseline,
                        stored_assets,
                        left_out,
                    }) => {
                        refresh_fixture_files(&mut commands, &stored_assets);
                        if matches!(&event.command, ShowfileCommand::SaveNamedShowfile(_)) {
                            ui_notifications.write(UiNotification::current_showfile_renamed(
                                showfile_name.clone(),
                                current_showfile.name(),
                            ));
                            current_showfile.name = showfile_name.clone();
                        }
                        *clean_snapshot_hash = baseline;
                        clear_draft_save_failure(&mut draft_save_status);
                        write_showfile_saved_feedback(event, &mut responder, &mut ui_notifications);
                        write_files_left_out_feedback(&left_out, &mut ui_notifications);
                    }
                }
            }

            ShowfileCommand::SaveDraftShowfile | ShowfileCommand::SaveNamedDraftShowfile(_) => {
                let showfile_name = match &event.command {
                    ShowfileCommand::SaveNamedDraftShowfile(name) => {
                        current_showfile_name(Some(name))
                    }
                    ShowfileCommand::SaveDraftShowfile => {
                        Ok(current_showfile.name().map(str::to_string))
                    }
                    _ => Ok(None),
                };
                let showfile_name = match showfile_name {
                    Ok(showfile_name) => showfile_name,
                    Err(error) => {
                        fail_showfile_command(&mut responder, event.command_id, error);
                        continue;
                    }
                };
                let mut showfile_save_state = showfile_state.p0();
                let result = save_draft_showfile_if_dirty(
                    &mut showfile_save_state,
                    app_state.get(),
                    showfile_name.as_deref(),
                    &mut clean_snapshot_hash,
                );
                record_draft_save_result(&mut draft_save_status, &result);
                match result {
                    Ok(DraftSaveOutcome::NoShowOpen) => {
                        fail_showfile_command(
                            &mut responder,
                            event.command_id,
                            "Open a show before saving its draft.".to_string(),
                        );
                    }
                    Ok(_) => {
                        succeed_showfile_command(&mut responder, event.command_id);
                    }
                    Err(error) => {
                        tracing::warn!("Failed to save showfile draft: {}", error);
                        fail_showfile_command(&mut responder, event.command_id, error);
                    }
                }
            }

            ShowfileCommand::LoadShowfile
            | ShowfileCommand::LoadNamedShowfile(_)
            | ShowfileCommand::LoadDraftShowfile(_)
            | ShowfileCommand::LoadShowfileRevision(_) => {
                let selection = match &event.command {
                    ShowfileCommand::LoadShowfile => {
                        library_showfile_dir_path(None).map(|path| (None, path))
                    }
                    ShowfileCommand::LoadNamedShowfile(name) => current_showfile_name(Some(name))
                        .and_then(|name| {
                            library_showfile_dir_path(name.as_deref()).map(|path| (name, path))
                        }),
                    ShowfileCommand::LoadDraftShowfile(name) => current_showfile_name(Some(name))
                        .and_then(|name| {
                            library_showfile_draft_dir_path(name.as_deref())
                                .map(|path| (name, path))
                        }),
                    ShowfileCommand::LoadShowfileRevision(selection) => {
                        current_showfile_name(Some(&selection.showfile_name)).and_then(|name| {
                            revisions::resolve_showfile_revision_directory(selection)
                                .map(|path| (name, path))
                        })
                    }
                    _ => unreachable!("showfile load branch received a non-load command"),
                };
                let (showfile_name, source) = match selection {
                    Ok(selection) => selection,
                    Err(error) => {
                        fail_showfile_command(&mut responder, event.command_id, error);
                        continue;
                    }
                };
                if let Some(pending) = pending_world_swap_request.as_deref_mut() {
                    pending.request_load_showfile(
                        event.command_id.into(),
                        showfile_name.as_deref(),
                        source,
                    );
                    continue;
                }
                let mut snapshot = match prepare_showfile_session(&source, showfile_name.as_deref())
                {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        fail_showfile_command(&mut responder, event.command_id, error);
                        continue;
                    }
                };
                // The clean hash compares against snapshots of the world, where every settings
                // section is complete.
                if let Some(registry) = settings_registry.as_deref() {
                    snapshot.settings = registry.canonical_saved(&snapshot.settings);
                }
                let mut showfile_load_state = showfile_state.p1();
                if let Err(error) = load_showfile_snapshot_from_state(
                    snapshot.clone(),
                    &mut showfile_load_state,
                    &mut commands,
                ) {
                    fail_showfile_command(&mut responder, event.command_id, error);
                    continue;
                }
                if let Err(error) = current_showfile.set_name(showfile_name.as_deref()) {
                    fail_showfile_command(&mut responder, event.command_id, error);
                    continue;
                }
                let clean_hash_result =
                    showfile_dir_path(showfile_name.as_deref()).and_then(|saved_dir| {
                        if assets::paths_refer_to_same_file(&source, &saved_dir) {
                            update_clean_snapshot_hash(&mut clean_snapshot_hash, &snapshot)
                        } else {
                            update_clean_snapshot_hash_from_saved_show(
                                &mut clean_snapshot_hash,
                                showfile_name.as_deref(),
                                settings_registry.as_deref(),
                            )
                        }
                    });
                if let Err(error) = clean_hash_result {
                    tracing::warn!("Failed to update clean showfile hash: {}", error);
                }
                succeed_showfile_command(&mut responder, event.command_id);
                write_current_showfile_changed(
                    current_showfile.name().map(str::to_string),
                    &mut ui_notifications,
                );
            }

            ShowfileCommand::DiscardDraftShowfile(name) => {
                match current_showfile_name(Some(name))
                    .and_then(|showfile_name| remove_draft_showfile(showfile_name.as_deref()))
                {
                    Ok(()) => {
                        succeed_showfile_command(&mut responder, event.command_id);
                    }
                    Err(error) => {
                        fail_showfile_command(&mut responder, event.command_id, error);
                    }
                }
            }

            ShowfileCommand::DeleteShowfile(name) => {
                let result = current_showfile_name(Some(name)).and_then(|showfile_name| {
                    if showfile_name.as_deref() == current_showfile.name() {
                        return Err(format!(
                            "Cannot delete \"{}\" while it is open. Open another show first.",
                            showfile_name_stem(showfile_name.as_deref())?
                        ));
                    }
                    trash_showfile_in_root(
                        &showfile_library_root_path()?,
                        showfile_name.as_deref(),
                        trash::now_ms(),
                    )
                });
                match result {
                    Ok(_) => succeed_showfile_command(&mut responder, event.command_id),
                    Err(error) => fail_showfile_command(&mut responder, event.command_id, error),
                }
            }

            ShowfileCommand::RestoreDeletedShowfile(restore) => {
                match showfile_library_root_path().and_then(|root| {
                    restore_trashed_showfile_in_root(
                        &root,
                        &restore.entry_id,
                        restore.restore_as.as_deref(),
                    )
                    .map_err(|error| error.to_string())
                }) {
                    Ok(_) => succeed_showfile_command(&mut responder, event.command_id),
                    Err(error) => fail_showfile_command(&mut responder, event.command_id, error),
                }
            }

            ShowfileCommand::EmptyShowfileTrash => {
                match showfile_library_root_path()
                    .and_then(|root| empty_showfile_trash_in_root(&root))
                {
                    Ok(()) => succeed_showfile_command(&mut responder, event.command_id),
                    Err(error) => fail_showfile_command(&mut responder, event.command_id, error),
                }
            }

            ShowfileCommand::ImportShowfile(options) => {
                let import_path = match import_showfile_path(options) {
                    Ok(path) => path,
                    Err(error) => {
                        fail_showfile_command(&mut responder, event.command_id, error);
                        continue;
                    }
                };
                let mut imported_snapshot = match read_showfile_snapshot_from_path(&import_path) {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        fail_showfile_command(&mut responder, event.command_id, error);
                        continue;
                    }
                };

                let current_snapshot = {
                    let showfile_save_state = showfile_state.p0();
                    snapshot_from_save_state(&showfile_save_state)
                };

                let current_show_data_dir = match show_data_dir_path() {
                    Ok(path) => path,
                    Err(error) => {
                        fail_showfile_command(&mut responder, event.command_id, error);
                        continue;
                    }
                };

                if let Err(error) = prepare_imported_showfile_assets(
                    &mut imported_snapshot,
                    &current_snapshot,
                    options,
                    &import_path,
                    &current_show_data_dir,
                ) {
                    fail_showfile_command(&mut responder, event.command_id, error);
                    continue;
                }

                let merged_snapshot =
                    match merge_showfile_snapshots(current_snapshot, imported_snapshot, options) {
                        Ok(snapshot) => snapshot,
                        Err(error) => {
                            fail_showfile_command(&mut responder, event.command_id, error);
                            continue;
                        }
                    };

                let mut showfile_load_state = showfile_state.p1();
                if let Err(error) = load_showfile_snapshot_from_state(
                    merged_snapshot,
                    &mut showfile_load_state,
                    &mut commands,
                ) {
                    fail_showfile_command(&mut responder, event.command_id, error);
                    continue;
                }
                write_showfile_imported_feedback(event, &mut responder, &mut ui_notifications);
            }
        }
    }
}
