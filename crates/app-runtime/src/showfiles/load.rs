// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Load show data into a new or existing world and choose the show's working draft.

use nightfall_show_assets::prelude::*;
use nightfall_showfile_storage::PreparedDraft;

use super::{snapshot::write_showfile_snapshot_with_manifest_to_dir, *};

mod reset;
mod source;

use reset::reset_showfile_state;
pub(crate) use source::{DecodedShowfile, read_and_validate_showfile};

/// Selects show-owned entities while preserving observers, resources, and registered systems.
pub(super) type ShowfileEntityFilter = (
    Without<Observer>,
    Without<IsResource>,
    Without<bevy_ecs::system::SystemIdMarker>,
);

/// Bevy system parameters mutated while replacing runtime state from a showfile.
#[derive(bevy_ecs::system::SystemParam)]
pub(crate) struct ShowfileLoadState<'w, 's> {
    /// Show stores and settings the shared showfile apply step fills.
    pub(in crate::showfiles) apply: ShowfileApplyState<'w>,
    pub(in crate::showfiles) active_fx_module_ids: Option<ResMut<'w, ActiveFxModuleIds>>,
    pub(in crate::showfiles) all_entities: Query<'w, 's, Entity, ShowfileEntityFilter>,
    pub(in crate::showfiles) resolved_input_routes: Option<ResMut<'w, ResolvedInputRoutes>>,
    pub(in crate::showfiles) console_dmx_addresses: Option<ResMut<'w, ConsoleDmxAddresses>>,
    pub(in crate::showfiles) console_dmx_universes: Option<ResMut<'w, ConsoleDmxUniverses>>,
    pub(in crate::showfiles) input_dmx_universes: Option<ResMut<'w, InputDmxUniverses>>,
    pub(in crate::showfiles) output_routing: Option<ResMut<'w, OutputRouting>>,
    pub(in crate::showfiles) instance_index: Option<ResMut<'w, InstanceIndex>>,
    pub(in crate::showfiles) final_layer_attributed_assertions:
        Option<ResMut<'w, FinalLayerAttributedAssertions>>,
    pub(in crate::showfiles) pending_commands: ResMut<'w, PendingCommandBuffer>,
    pub(in crate::showfiles) scheduled_commands: Option<ResMut<'w, DelayedCommandQueue>>,
    pub(in crate::showfiles) undo_manager: Option<ResMut<'w, UndoManager>>,
    pub(in crate::showfiles) programmer: Option<ResMut<'w, Programmer>>,
    pub(in crate::showfiles) controller_mapping_mode:
        Option<ResMut<'w, nightfall_actions::ControllerMappingMode>>,
    pub(in crate::showfiles) control_holds: nightfall_actions::ControlHolds<'w>,
    pub(in crate::showfiles) macro_runs: Option<ResMut<'w, nightfall_macros::prelude::MacroRuns>>,
    pub(in crate::showfiles) armed_launches:
        Option<ResMut<'w, nightfall_clips::launch_quantize::ArmedLaunches>>,
}

/// Clears the current show from the world, then applies `showfile_snapshot` through the shared
/// showfile apply step. Fails without touching the world when the snapshot's asset versions are
/// unsupported.
pub(super) fn load_showfile_in_place(
    showfile_snapshot: ShowfileSnapshot,
    state: &mut ShowfileLoadState<'_, '_>,
    commands: &mut Commands,
) -> Result<(), String> {
    validate_showfile_asset_versions(&showfile_snapshot)?;

    tracing::trace!("Clearing existing state");
    reset_showfile_state(state, commands);

    tracing::trace!("Applying state loaded from showfile");
    apply_showfile_snapshot(showfile_snapshot, &mut state.apply, commands)
}

/// Replaces current runtime state using resources borrowed from a showfile load state. Ends
/// controller mapping mode, held controls, and running macros first, since the show they target
/// goes away, and drops armed clip launches once the new show is in place.
pub(super) fn load_showfile_snapshot_from_state(
    showfile_snapshot: ShowfileSnapshot,
    showfile_load_state: &mut ShowfileLoadState<'_, '_>,
    commands: &mut Commands,
) -> Result<(), String> {
    // Reject an unloadable show before ending anything that belongs to the current one.
    validate_showfile_asset_versions(&showfile_snapshot)?;

    // A loaded show replaces every target a client may be about to bind, so mapping mode
    // ends for everyone instead of letting a pending bind land on the new show.
    if let Some(mode) = showfile_load_state.controller_mapping_mode.as_deref_mut() {
        if mode.is_active() {
            tracing::info!("controller_mapping_mode_released_on_show_load");
        }
        mode.end_for_show_load();
    }
    // Held controls and flashes point at the current show's targets, so the new show starts
    // with none instead of restoring old levels onto objects that reuse their IDs.
    showfile_load_state.control_holds.end_for_show_load();
    if let Some(runs) = showfile_load_state.macro_runs.as_deref_mut() {
        runs.end_all_for_show_load();
    }

    let loaded = load_showfile_in_place(showfile_snapshot, showfile_load_state, commands);
    // Armed launches address clips by ID, which the new show reuses for different clips. A
    // rejected load keeps the current show, so its launches stay armed.
    if loaded.is_ok()
        && let Some(armed) = showfile_load_state.armed_launches.as_deref_mut()
    {
        armed.drop_all_for_show_load();
    }
    loaded
}

/// Prepare the working draft of `showfile_name` from `show` without replacing its
/// current draft. Reopening the draft uses it as it stands. Opening a save of
/// the same show reuses its stored files. A different show needs its own copies.
fn stage_working_draft(
    show: DecodedShowfile,
    showfile_name: Option<&str>,
) -> Result<(ShowfileSnapshot, PendingDraftMount), String> {
    let source_dir = &show.source_dir;
    let snapshot = &show.contents.snapshot;
    let (target, failover) = draft_destination_for_load(source_dir, showfile_name)?;
    if assets::paths_refer_to_same_file(source_dir, &target) {
        let mount = PendingDraftMount::resume(target, failover, snapshot);
        return Ok((show.contents.snapshot, mount));
    }
    let saved_dir = target.parent().ok_or("Missing show directory")?;
    let draft = PreparedDraft::for_checkout(saved_dir).map_err(|e| e.to_string())?;
    let staged_dir = draft.staging_dir();
    let source_hash = hash_showfile_snapshot_with_metadata(snapshot, &snapshot.metadata)?;
    if let Some(id) = show.saved_id {
        let same_show = assets::paths_refer_to_same_file(source_dir, saved_dir);
        let encoded = snapshot::EncodedSnapshot::new(snapshot)?;
        let missing = draft
            .stage_contents(
                &nightfall_showfile_storage::AssetStore::new(source_dir),
                nightfall_showfile_storage::RevisionContents {
                    snapshot: encoded.bytes(),
                    assets: show.contents.assets,
                },
                source_hash,
                same_show,
            )
            .map_err(|error| format!("Cannot prepare the working draft: {error}"))?;
        for (name, error) in missing {
            tracing::warn!("Opened the show without {name}: {error}");
        }
        if same_show {
            manifest::set_draft_base_revision(&staged_dir, &id)?;
        }
    } else {
        if target.starts_with(source_dir) {
            return Err(format!(
                "{} is stored in the layout of an earlier Nightfall version and has not been converted yet",
                source_dir.display()
            ));
        }
        let saved_hash = read_showfile_snapshot_from_path(saved_dir)
            .and_then(|saved| hash_showfile_snapshot_with_metadata(&saved, &saved.metadata))
            .ok();
        ShowAssets::at(source_dir)
            .copy_to_show(&draft)
            .map_err(|error| format!("Cannot copy files from {}: {error}", source_dir.display()))?;
        write_showfile_snapshot_with_manifest_to_dir(
            snapshot,
            &staged_dir,
            source_hash,
            saved_hash,
        )?;
    }
    Ok((
        show.contents.snapshot,
        PendingDraftMount::from_staged_draft(draft, failover),
    ))
}

/// Read the show at `source_dir` and start using its draft immediately. Use this
/// when loading into the current world. A new world can wait until loading succeeds.
pub(super) fn read_showfile_and_mount_draft(
    source_dir: &std::path::Path,
    showfile_name: Option<&str>,
) -> Result<ShowfileSnapshot, String> {
    let show = read_and_validate_showfile(source_dir)?;
    let (snapshot, mount) = stage_working_draft(show, showfile_name)?;
    mount.mount()?;
    Ok(snapshot)
}

/// Decide what counts as an unsaved edit. Opening a show from its own folder
/// or receiving it from a primary starts with no edits. When the operator opens
/// a draft or an earlier save, compare it with the latest save.
fn set_clean_baseline_after_load(
    world: &mut World,
    source: &std::path::Path,
    mount: &PendingDraftMount,
) -> Result<(), String> {
    let target = mount.draft_dir();
    let saved_dir = target.parent().ok_or("Missing show directory")?;
    // A copy received from a primary sits inside the show's folder in the failover folder. It is
    // the saved state of that show until this computer saves the show itself.
    let received_copy = mount.failover
        && !revisions::managed(saved_dir)
        && source != target
        && source
            .parent()
            .is_some_and(|parent| assets::paths_refer_to_same_file(parent, saved_dir));
    if received_copy || assets::paths_refer_to_same_file(source, saved_dir) {
        refresh_clean_snapshot_hash_from_world(world)
    } else {
        if !world.contains_resource::<ShowfileCleanSnapshotHash>() {
            return Err("showfile clean hash resource is missing".to_string());
        }
        let result = world.resource_scope(
            |world, mut clean_snapshot_hash: Mut<ShowfileCleanSnapshotHash>| {
                save::update_clean_hash_from_path(
                    &mut clean_snapshot_hash,
                    saved_dir,
                    world.get_resource::<SettingsRegistry>(),
                )
            },
        );
        if let Err(error) = result {
            tracing::warn!(
                "Could not read the saved show for comparison. The draft will count as changed: {}",
                error
            );
        }
        Ok(())
    }
}

/// Load `show` and its fixture profiles into `world` and record which edits count
/// as unsaved. Return the draft to use if the new world replaces the current one.
pub(crate) fn load_showfile_into_world(
    world: &mut World,
    showfile_name: Option<&str>,
    show: DecodedShowfile,
) -> Result<PendingDraftMount, String> {
    let requested_dir = show.requested_dir.clone();
    let (snapshot, mount) = stage_working_draft(show, showfile_name)?;
    #[cfg(feature = "fixture-library")]
    if let Some(mut library) =
        world.get_resource_mut::<nightfall_fixture_library::manager::FixtureLibraryManager>()
    {
        library
            .set_show_assets(Some(mount.assets()))
            .map_err(|error| error.to_string())?;
    }
    let load_result = world
        .run_system_once_with(
            |In(snapshot): In<ShowfileSnapshot>,
             mut state: ShowfileLoadState,
             mut commands: Commands| {
                load_showfile_snapshot_from_state(snapshot, &mut state, &mut commands)
            },
            snapshot,
        )
        .map_err(|error| format!("failed to run showfile load system: {}", error))?;
    load_result?;

    if let Some(mut current_showfile) = world.get_resource_mut::<CurrentShowfile>() {
        current_showfile.set_name(showfile_name)?;
    } else {
        world.insert_resource(CurrentShowfile {
            name: current_showfile_name(showfile_name)?,
        });
    }

    set_clean_baseline_after_load(world, &requested_dir, &mount)?;
    Ok(mount)
}
