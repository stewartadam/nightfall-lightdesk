// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! World swaps must preserve both the running show's asset paths and the files on disk.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use bevy_ecs::prelude::World;
use nightfall::prelude::*;
use nightfall_engine::prelude::*;
use nightfall_io::prelude::*;
use nightfall_timeline::prelude::*;
use uuid::Uuid;

use super::{SwapOrchestrator, WorldBootstrap, WorldFactory, lifecycle_state, test_log_config};

/// Builds a local show and a valid second draft in failover storage, with all transports off.
fn world_swap_asset_fixture(root: &Path) -> (WorldFactory, SwapOrchestrator, PathBuf, PathBuf) {
    nightfall::set_nightfall_data_dir(Some(root.to_owned()));
    nightfall::clear_active_show_data_dir();
    let factory = WorldFactory::new(test_log_config(), false, false, false);
    let active = factory
        .build(WorldBootstrap::Empty {
            showfile_name: Some("A".into()),
        })
        .unwrap();
    let a = root.join("shows/A.nightfall-show/draft");
    let b = root.join("failover/B.nightfall-show/draft");
    std::fs::create_dir_all(&b).unwrap();
    let mut incoming = crate::showfiles::read_showfile_snapshot_from_path(&a).unwrap();
    incoming.settings.insert(
        "io".into(),
        serde_json::json!({
            "network_output_enabled": false,
            "dmx_output_rate_hz": 27,
            "sacn_priority": 71
        }),
    );
    std::fs::write(
        b.join("showfile.json"),
        nightfall_showfile::serialize_showfile_snapshot_json(&incoming).unwrap(),
    )
    .unwrap();
    (factory, SwapOrchestrator::new(active), a, b)
}

/// Checks the engine's effective network policy without opening a network interface.
fn assert_network_output_off(world: &World) {
    let settings = world.resource::<IoRuntimeSettings>();
    assert!(!settings.network_output_enabled);
    assert!(
        !world
            .resource::<TransportRuntimePolicy>()
            .network_output_enabled(settings)
    );
    #[cfg(feature = "sacn")]
    assert!(world.resource::<SacnOutputIdentity>().cid.is_none());
}

/// When B's package scan fails after decoding its snapshot, A's next autosave must still
/// write in place, keeping the uploaded audio that exists only in its draft.
#[cfg(feature = "fixture-library")]
#[test]
fn world_swap_asset_mount_survives_failed_fixture_scan_and_autosave() {
    use bevy_ecs::system::RunSystemOnce;

    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (factory, mut swaps, a, b) = world_swap_asset_fixture(root.path());
    let audio = "timeline-audio/track.wav";
    let original_settings = swaps
        .active_app()
        .world()
        .resource::<IoRuntimeSettings>()
        .clone();
    assert_network_output_off(swaps.active_app().world());
    std::fs::create_dir_all(a.join("timeline-audio")).unwrap();
    std::fs::write(a.join(audio), b"draft-only audio").unwrap();
    std::fs::write(b.join("fixtures"), b"not a directory").unwrap();
    let error = swaps
        .stage_and_swap_with_before_commit(
            &factory,
            WorldBootstrap::Showfile {
                name: Some("B".into()),
                source: b.clone(),
            },
            0,
            |_| panic!("a failed stage cannot commit"),
        )
        .expect_err("fixture package scan must fail");
    assert!(error.contains("IO error"), "{error}");
    let mount_after_failure = nightfall::active_show_data_dir();
    assert!(!nightfall::show_storage_is_failover());
    assert_eq!(lifecycle_state(swaps.active_app()), AppState::Ready);
    let world = swaps.active_app_mut().world_mut();
    assert_eq!(world.resource::<IoRuntimeSettings>(), &original_settings);
    assert_network_output_off(world);
    assert_eq!(
        world.resource::<crate::showfiles::CurrentShowfile>().name(),
        Some("A")
    );
    world
        .resource_mut::<DataProvider<Timeline>>()
        .add(Timeline {
            identifiers: Identifiers {
                id: 1,
                uid: Uuid::new_v4(),
                label: "Upload".into(),
            },
            audio_path: audio.into(),
            ..Default::default()
        })
        .unwrap();
    world
        .resource_mut::<bevy_time::Time>()
        .advance_by(Duration::from_secs(60));
    world
        .run_system_once(crate::composition::handle_periodic_draft_autosave)
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while world
        .resource::<crate::showfiles::BackgroundShowfileWrite>()
        .is_active()
    {
        assert!(std::time::Instant::now() < deadline, "autosave timed out");
        world
            .run_system_once(crate::showfiles::record_finished_showfile_write)
            .unwrap();
        std::thread::yield_now();
    }
    assert_eq!(
        world.resource::<crate::showfiles::DraftSaveStatus>().error,
        None
    );
    let saved = crate::showfiles::read_showfile_snapshot_from_path(&a).unwrap();
    assert_network_output_off(world);
    assert_eq!(saved.timelines[0].audio_path, audio);
    assert_eq!(
        std::fs::read(a.join(audio)).expect("A's draft-only audio"),
        b"draft-only audio"
    );
    assert!(!a.join("fixtures").exists());
    assert_eq!(mount_after_failure.as_ref(), Some(&a));
    assert_eq!(nightfall::active_show_data_dir(), Some(a));
    assert!(
        crate::showfiles::read_showfile_snapshot_from_path(&b)
            .unwrap()
            .timelines
            .is_empty()
    );
    // Loading the same broken package under a fresh name must not reserve that name.
    assert!(
        swaps
            .stage_world(
                &factory,
                WorldBootstrap::Showfile {
                    name: Some("Copy".into()),
                    source: b,
                },
                0
            )
            .is_err()
    );
    assert!(!root.path().join("failover/Copy.nightfall-show").exists());
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Staging and dropping B leaves A mounted. Only committing B switches both storage paths.
#[test]
fn world_swap_asset_mount_changes_only_at_commit() {
    use bevy_ecs::schedule::ScheduleLabel;

    // Exercise a real update tick without starting the websocket or device plugins.
    #[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
    struct CheckMount;

    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (factory, mut swaps, a, b) = world_swap_asset_fixture(root.path());
    let undo_only = b.join("timeline-audio/undo.wav");
    std::fs::create_dir_all(b.join("timeline-audio")).unwrap();
    std::fs::write(&undo_only, b"previous take").unwrap();
    let bootstrap = WorldBootstrap::Showfile {
        name: Some("B".into()),
        source: b.clone(),
    };
    let mut candidate = swaps.stage_world(&factory, bootstrap.clone(), 0).unwrap();
    let (observed, mounts) = std::sync::mpsc::channel();
    candidate.main_mut().update_schedule = Some(CheckMount.intern());
    candidate.add_systems(CheckMount, move || {
        let local = (
            nightfall::active_show_data_dir(),
            nightfall::show_storage_is_failover(),
        );
        let reader = std::thread::spawn(|| {
            (
                nightfall::active_show_data_dir(),
                nightfall::show_storage_is_failover(),
            )
        });
        observed.send((local, reader.join().unwrap())).unwrap();
    });
    factory.warm_up(&mut candidate, 1);
    assert_eq!(
        mounts.try_recv().unwrap(),
        ((Some(b.clone()), true), (Some(a.clone()), false))
    );
    #[cfg(feature = "fixture-library")]
    assert_eq!(
        candidate
            .world()
            .resource::<nightfall_fixture_library::FixtureLibraryManager>()
            .showfile_directory(),
        Some(b.as_path())
    );
    assert_eq!(nightfall::active_show_data_dir().as_ref(), Some(&a));
    assert!(!nightfall::show_storage_is_failover());
    drop(candidate);
    assert_eq!(std::fs::read(&undo_only).unwrap(), b"previous take");
    let _previous = swaps
        .stage_and_swap_with_before_commit(&factory, bootstrap, 0, |outgoing| {
            assert_eq!(nightfall::active_show_data_dir().as_ref(), Some(&b));
            assert!(nightfall::show_storage_is_failover());
            assert_network_output_off(outgoing.world());
        })
        .unwrap();
    let incoming = swaps.active_app().world();
    assert_network_output_off(incoming);
    assert_eq!(
        incoming.resource::<IoRuntimeSettings>().dmx_output_rate_hz,
        27
    );
    assert_eq!(incoming.resource::<IoRuntimeSettings>().sacn_priority, 71);
    assert!(!undo_only.exists());
    assert_eq!(nightfall::active_show_data_dir(), Some(b));
    assert!(nightfall::show_storage_is_failover());
    nightfall::set_show_storage_failover(false);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Reloading a different copy of the open show must leave its current draft intact until
/// installation, even when the source and destination use the same show name.
#[test]
fn world_swap_asset_replacement_waits_for_commit() {
    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (factory, mut swaps, a, _) = world_swap_asset_fixture(root.path());
    let source = root.path().join("incoming");
    std::fs::create_dir(&source).unwrap();
    std::fs::copy(a.join("showfile.json.gz"), source.join("showfile.json.gz")).unwrap();
    std::fs::write(a.join("local"), b"original").unwrap();
    std::fs::write(source.join("local"), b"replacement").unwrap();
    let bootstrap = WorldBootstrap::Showfile {
        name: Some("A".into()),
        source,
    };
    let candidate = swaps.stage_world(&factory, bootstrap.clone(), 0).unwrap();
    assert_eq!(std::fs::read(a.join("local")).unwrap(), b"original");
    drop(candidate);
    assert_eq!(std::fs::read(a.join("local")).unwrap(), b"original");
    let _previous = swaps
        .stage_and_swap_with_before_commit(&factory, bootstrap, 0, |_| {})
        .unwrap();
    assert_eq!(std::fs::read(a.join("local")).unwrap(), b"replacement");
    #[cfg(feature = "fixture-library")]
    assert_eq!(
        swaps
            .active_app()
            .world()
            .resource::<nightfall_fixture_library::FixtureLibraryManager>()
            .showfile_directory(),
        Some(a.as_path())
    );
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Dropping an uncommitted new show leaves the name free. Closing the committed show
/// releases its draft, so uploads cannot keep targeting a closed show.
#[test]
fn world_swap_asset_mount_follows_new_and_close() {
    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (factory, mut swaps, a, _) = world_swap_asset_fixture(root.path());
    let new_show = WorldBootstrap::Empty {
        showfile_name: Some("New".into()),
    };
    let folder = root.path().join("shows/New.nightfall-show");
    drop(swaps.stage_world(&factory, new_show.clone(), 0).unwrap());
    assert!(!folder.exists());
    assert_eq!(nightfall::active_show_data_dir(), Some(a));
    let _previous = swaps
        .stage_and_swap_with_before_commit(&factory, new_show, 0, |_| {})
        .unwrap();
    assert_eq!(
        nightfall::active_show_data_dir(),
        Some(folder.join("draft"))
    );
    let _previous = swaps
        .stage_and_swap_with_before_commit(
            &factory,
            WorldBootstrap::Empty {
                showfile_name: None,
            },
            0,
            |_| {},
        )
        .unwrap();
    assert_eq!(
        nightfall::active_show_data_dir(),
        nightfall::showfile_library_dir().map(|dir| dir.join(nightfall::constants::SHOW_DATA_DIR))
    );
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// If another writer takes the candidate name after staging, promotion must reject it
/// without disturbing the newly created folder or the running show.
#[test]
fn world_swap_asset_promotion_rechecks_the_new_name() {
    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (factory, mut swaps, a, _) = world_swap_asset_fixture(root.path());
    let candidate = swaps
        .stage_world(
            &factory,
            WorldBootstrap::Empty {
                showfile_name: Some("Race".into()),
            },
            0,
        )
        .unwrap();
    let folder = root.path().join("shows/Race.nightfall-show");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("marker"), b"theirs").unwrap();
    let error = swaps.swap(candidate).expect_err("name was taken");
    assert!(error.contains("already exists"), "{error}");
    assert_eq!(std::fs::read(folder.join("marker")).unwrap(), b"theirs");
    assert_eq!(nightfall::active_show_data_dir(), Some(a));
    assert_eq!(lifecycle_state(swaps.active_app()), AppState::Ready);
    assert_network_output_off(swaps.active_app().world());
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}
