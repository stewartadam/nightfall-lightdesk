// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Showfile command routing for showfile lifecycle operations.

use nightfall_show_assets::prelude::*;

use super::{
    background::{ShowfileSaveJob, ShowfileSaver},
    draft::{DraftSaveJob, save_draft_showfile_if_dirty, working_draft_is_active},
    save::ShowSaveJob,
    *,
};
use crate::systems::backup_mirror::opens_a_show;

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

/// Has the fixture library look up the show's fixture files in the active show folder, after a save
/// under another name moved it.
#[cfg(feature = "fixture-library")]
fn follow_active_show(
    library: Option<&mut ResMut<nightfall_fixture_library::manager::FixtureLibraryManager>>,
) {
    let (Some(library), Some(active)) = (library, nightfall::active_show_data_dir()) else {
        return;
    };
    // Clients reload the library after every change, so only a real move may count as one.
    if library
        .show()
        .is_some_and(|show| *show != ShowAssets::at(&active))
    {
        library.follow_show(&active);
    }
}

/// Routes showfile save/load commands and emits their terminal command results.
pub fn handle_events(
    mut showfile_state: ParamSet<(ShowfileSaveState, ShowfileLoadState)>,
    mut pending_world_swap_request: Option<ResMut<crate::PendingWorldSwapRequest>>,
    mut current_showfile: ResMut<CurrentShowfile>,
    settings_registry: Option<Res<SettingsRegistry>>,
    app_state: Res<bevy_state::state::State<AppState>>,
    mut commands: Commands,
    mut events: MessageReader<CommandEnvelope<ShowfileCommand>>,
    mut saver: ShowfileSaver,
    #[cfg(feature = "fixture-library")] mut fixture_library: Option<
        ResMut<nightfall_fixture_library::manager::FixtureLibraryManager>,
    >,
) {
    for event in events.read() {
        // A world swap waits for a running write itself. Everything else here uses its files.
        if pending_world_swap_request.is_none() || !opens_a_show(&event.command) {
            saver.finish();
        }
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
                    &mut saver.responder,
                    event.command_id,
                    "new showfile requires world swap support".to_string(),
                );
            }

            ShowfileCommand::SaveShowfile | ShowfileCommand::SaveNamedShowfile(_) => {
                let showfile_name =
                    match effective_save_showfile_name(&event.command, &current_showfile) {
                        Ok(showfile_name) => showfile_name,
                        Err(error) => {
                            fail_showfile_command(&mut saver.responder, event.command_id, error);
                            continue;
                        }
                    };
                let is_current_name = showfile_name.as_deref() == current_showfile.name();
                if !is_current_name
                    && let Err(error) = validate_new_showfile_name(showfile_name.as_deref())
                {
                    fail_showfile_command(&mut saver.responder, event.command_id, error);
                    continue;
                }
                // Saving a failover pair's show under a new name makes it one of this
                // computer's own showfiles.
                let leaves_failover_storage =
                    nightfall::show_storage_is_failover() && !is_current_name;
                if leaves_failover_storage {
                    select_library_show_storage();
                }
                let job = ShowSaveJob::new(&showfile_state.p0(), showfile_name.as_deref())
                    .for_show(current_showfile.id());
                #[cfg(feature = "fixture-library")]
                let job = match fixture_library.as_deref() {
                    Some(library) => job.with_fixture_profiles(library),
                    None => job,
                };
                if is_current_name
                    && working_draft_is_active(current_showfile.id(), showfile_name.as_deref())
                {
                    let mut job = job;
                    // An earlier save holds the show's files until it ends.
                    saver.finish();
                    // Check for manual copies before writing any files into the active draft.
                    if let Some(id) = current_showfile.id()
                        && let Err(error) =
                            super::paths::save_folder(showfile_name.as_deref(), Some(id))
                    {
                        fail_showfile_command(&mut saver.responder, event.command_id, error);
                        continue;
                    }
                    match ShowAssets::open_show() {
                        Ok(assets) => job.copy_library_files(&assets),
                        Err(error) => tracing::warn!(
                            "Cannot copy library files before the save: {error}. The save copies \
                             them while it runs."
                        ),
                    }
                    saver.start(ShowfileSaveJob::Show(job), Some(event.command_id));
                    continue;
                }
                // A new name moves the active show folder, which other systems read, so this
                // save runs before they do.
                let result = saver.record_saved_show(if is_current_name {
                    job.run()
                } else {
                    job.save_as()
                });
                #[cfg(feature = "fixture-library")]
                follow_active_show(fixture_library.as_mut());
                if result.is_err() && leaves_failover_storage {
                    nightfall::set_show_storage_failover(true);
                }
                if result.is_ok() && matches!(&event.command, ShowfileCommand::SaveNamedShowfile(_))
                {
                    if let Err(error) = current_showfile.bind_draft() {
                        fail_showfile_command(&mut saver.responder, event.command_id, error);
                        continue;
                    }
                    saver.ui_notifications.write(
                        UiNotification::current_showfile_renamed(
                            showfile_name.clone(),
                            current_showfile.name(),
                        )
                        .with_showfile_id(current_showfile.id()),
                    );
                    current_showfile.name = showfile_name;
                }
                saver.answer_save_command(event.command_id, result);
            }

            ShowfileCommand::SaveDraftShowfile => {
                let showfile_name = current_showfile.name().map(str::to_owned);
                if *app_state.get() == AppState::Ready
                    && working_draft_is_active(current_showfile.id(), showfile_name.as_deref())
                {
                    let job = DraftSaveJob::new(
                        &showfile_state.p0(),
                        showfile_name.as_deref(),
                        current_showfile.id(),
                        &saver.clean_snapshot_hash,
                    );
                    saver.start(ShowfileSaveJob::Draft(job), Some(event.command_id));
                    continue;
                }
                let result = save_draft_showfile_if_dirty(
                    &showfile_state.p0(),
                    app_state.get(),
                    showfile_name.as_deref(),
                    current_showfile.id(),
                    &saver.clean_snapshot_hash,
                );
                let result = saver.record_draft(result);
                #[cfg(feature = "fixture-library")]
                follow_active_show(fixture_library.as_mut());
                saver.answer_draft_command(event.command_id, result);
            }

            ShowfileCommand::LoadShowfile
            | ShowfileCommand::LoadNamedShowfile(_)
            | ShowfileCommand::LoadDraftShowfile(_)
            | ShowfileCommand::LoadShowfileRevision(_)
            | ShowfileCommand::OpenLibraryShow(_) => {
                let selection = match &event.command {
                    ShowfileCommand::OpenLibraryShow(request) => library_selection(request),
                    ShowfileCommand::LoadShowfile => {
                        library_showfile_dir_path(None).and_then(|path| {
                            let name = showfile_name_from_dir(&path)?;
                            Ok((current_showfile_name(Some(&name))?, path))
                        })
                    }
                    ShowfileCommand::LoadNamedShowfile(name) => current_showfile_name(Some(name))
                        .and_then(|name| {
                            library_showfile_dir_path(Some(
                                name.as_deref().unwrap_or(DEFAULT_SHOWFILE_NAME),
                            ))
                            .and_then(|path| {
                                let label = showfile_name_from_dir(&path)?;
                                Ok((current_showfile_name(Some(&label))?, path))
                            })
                        }),
                    ShowfileCommand::LoadDraftShowfile(name) => current_showfile_name(Some(name))
                        .and_then(|name| {
                            library_showfile_draft_dir_path(Some(
                                name.as_deref().unwrap_or(DEFAULT_SHOWFILE_NAME),
                            ))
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
                        fail_showfile_command(&mut saver.responder, event.command_id, error);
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
                        fail_showfile_command(&mut saver.responder, event.command_id, error);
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
                    fail_showfile_command(&mut saver.responder, event.command_id, error);
                    continue;
                }
                if let Err(error) = current_showfile
                    .set_name(showfile_name.as_deref())
                    .and_then(|()| current_showfile.bind_draft())
                {
                    fail_showfile_command(&mut saver.responder, event.command_id, error);
                    continue;
                }
                let clean_hash_result = state::mounted_show_id()
                    .and_then(|id| save_folder(showfile_name.as_deref(), id))
                    .and_then(|saved_dir| {
                        if assets::paths_refer_to_same_file(&source, &saved_dir) {
                            update_clean_snapshot_hash(&mut saver.clean_snapshot_hash, &snapshot)
                        } else {
                            update_clean_snapshot_hash_from_saved_show(
                                &mut saver.clean_snapshot_hash,
                                &saved_dir,
                                settings_registry.as_deref(),
                            )
                        }
                    });
                if let Err(error) = clean_hash_result {
                    tracing::warn!("Failed to update clean showfile hash: {}", error);
                }
                succeed_showfile_command(&mut saver.responder, event.command_id);
                write_current_showfile_changed(
                    current_showfile.name().map(str::to_string),
                    current_showfile.id(),
                    &mut saver.ui_notifications,
                );
            }

            ShowfileCommand::RepairShowfile(request) => {
                let result = showfile_library_root_path()
                    .and_then(|root| library::Library::open(&root)?.repair(request));
                match result {
                    Ok(()) => succeed_showfile_command(&mut saver.responder, event.command_id),
                    Err(error) => {
                        fail_showfile_command(&mut saver.responder, event.command_id, error)
                    }
                }
            }

            ShowfileCommand::DiscardDraftShowfile(id) => match remove_draft_showfile(*id) {
                Ok(()) => succeed_showfile_command(&mut saver.responder, event.command_id),
                Err(error) => fail_showfile_command(&mut saver.responder, event.command_id, error),
            },

            ShowfileCommand::DeleteShowfile(id) => {
                let result = showfile_library_root_path().and_then(|root| {
                    if current_showfile.id() == Some(*id) {
                        return Err("Open another show before deleting this one.".into());
                    }
                    trash_showfile_in_root(&root, *id, trash::now_ms())
                });
                match result {
                    Ok(_) => succeed_showfile_command(&mut saver.responder, event.command_id),
                    Err(error) => {
                        fail_showfile_command(&mut saver.responder, event.command_id, error)
                    }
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
                    Ok(_) => succeed_showfile_command(&mut saver.responder, event.command_id),
                    Err(error) => {
                        fail_showfile_command(&mut saver.responder, event.command_id, error)
                    }
                }
            }

            ShowfileCommand::EmptyShowfileTrash => {
                match showfile_library_root_path()
                    .and_then(|root| empty_showfile_trash_in_root(&root))
                {
                    Ok(()) => succeed_showfile_command(&mut saver.responder, event.command_id),
                    Err(error) => {
                        fail_showfile_command(&mut saver.responder, event.command_id, error)
                    }
                }
            }

            ShowfileCommand::ImportShowfile(options) => {
                let import_path = match import_showfile_path(options) {
                    Ok(path) => path,
                    Err(error) => {
                        fail_showfile_command(&mut saver.responder, event.command_id, error);
                        continue;
                    }
                };
                let imported_snapshot = match read_showfile_snapshot_from_path(&import_path) {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        fail_showfile_command(&mut saver.responder, event.command_id, error);
                        continue;
                    }
                };

                let current_snapshot = {
                    let showfile_save_state = showfile_state.p0();
                    snapshot_from_save_state(&showfile_save_state)
                };

                let current_assets = match ShowAssets::open_show() {
                    Ok(assets) => assets,
                    Err(error) => {
                        fail_showfile_command(
                            &mut saver.responder,
                            event.command_id,
                            error.to_string(),
                        );
                        continue;
                    }
                };

                if let Err(error) = prepare_imported_showfile_assets(
                    &imported_snapshot,
                    &current_snapshot,
                    options,
                    &import_path,
                    &current_assets,
                ) {
                    fail_showfile_command(&mut saver.responder, event.command_id, error);
                    continue;
                }

                let merged_snapshot =
                    match merge_showfile_snapshots(current_snapshot, imported_snapshot, options) {
                        Ok(snapshot) => snapshot,
                        Err(error) => {
                            fail_showfile_command(&mut saver.responder, event.command_id, error);
                            continue;
                        }
                    };

                let mut showfile_load_state = showfile_state.p1();
                if let Err(error) = load_showfile_snapshot_from_state(
                    merged_snapshot,
                    &mut showfile_load_state,
                    &mut commands,
                ) {
                    fail_showfile_command(&mut saver.responder, event.command_id, error);
                    continue;
                }
                write_showfile_imported_feedback(
                    event,
                    &mut saver.responder,
                    &mut saver.ui_notifications,
                );
            }
        }
    }
}

/// Resolve the exact folder selected by the UI. The queued path keeps its ID through the swap.
fn library_selection(
    request: &nightfall_showfile::LibrarySelection,
) -> Result<(Option<String>, std::path::PathBuf), String> {
    let library = library::Library::open(&showfile_library_root_path()?)?;
    let entry = library.by_id(request.id)?;
    let path = match (request.draft, &request.revision) {
        (true, Some(_)) => return Err("Select either the draft or a save.".into()),
        (true, None) => draft_dir_in_show(&entry.path),
        (false, Some(revision)) => revisions::selected_revision(&entry.path, revision)?,
        (false, None) => entry.path.clone(),
    };
    Ok((Some(entry.show.name.clone()), path))
}
