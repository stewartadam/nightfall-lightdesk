// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Tests for preflight and process-wide outputs across show swaps.

#[cfg(all(feature = "artnet", feature = "sacn"))]
use bevy_app::Update;
#[cfg(all(feature = "artnet", feature = "sacn"))]
use bevy_state::app::AppExtStates;
use bevy_state::prelude::State;

use super::*;
use crate::{SwapOrchestrator, WorldBootstrap, WorldFactory};

/// Build worlds without input listeners or hardware output.
fn factory(allow_network_output: bool) -> WorldFactory {
    WorldFactory::new(
        nightfall_engine::logging::LogConfig::disconnected(),
        allow_network_output,
        false,
        false,
    )
}

/// Target the disposable show without assuming where the operator keeps shows.
fn load(source: &Path) -> WorldBootstrap {
    WorldBootstrap::Showfile {
        name: Some("Tour".into()),
        source: source.to_owned(),
    }
}

#[cfg(all(feature = "artnet", feature = "sacn"))]
struct FakeOutputs;

#[cfg(all(feature = "artnet", feature = "sacn"))]
impl FakeOutputs {
    /// Intercept both protocols before either plugin can bind to the host.
    fn install() -> Self {
        nightfall_output_artnet::record_bindings(true);
        nightfall_output_sacn::record_bindings(true);
        Self
    }

    /// Check the complete binding history since the previous assertion, including transient changes.
    fn expect(&self, expected: &[(bool, Option<String>)]) {
        assert_eq!(nightfall_output_artnet::record_bindings(true), expected);
        assert_eq!(nightfall_output_sacn::record_bindings(true), expected);
    }
}

#[cfg(all(feature = "artnet", feature = "sacn"))]
impl Drop for FakeOutputs {
    /// Release the process-wide fakes even if an assertion unwinds.
    fn drop(&mut self) {
        nightfall_output_artnet::record_bindings(false);
        nightfall_output_sacn::record_bindings(false);
    }
}

/// Bad sources must not pause the current show, even briefly, or run its commit callback.
#[test]
fn show_swap_rejects_bad_snapshots_before_staging() {
    let (_guard, root) = managed_show_fixture();
    let corrupt = root.path().join("corrupt");
    let unreadable = root.path().join("unreadable");
    std::fs::create_dir(&corrupt).unwrap();
    std::fs::write(
        corrupt.join(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME),
        b"bad gzip",
    )
    .unwrap();
    std::fs::create_dir_all(unreadable.join(SHOWFILE_SNAPSHOT_FILENAME)).unwrap();
    let saved = save_managed_show("Tour", &collect_snapshot(&mut setup_world()));
    let (_, id) = revisions::selected(&saved).unwrap().unwrap();
    std::fs::write(saved.join("revisions").join(id).join("manifest.json"), b"{").unwrap();
    let damaged = save_managed_show("Damaged", &collect_snapshot(&mut setup_world()));
    let (_, id) = revisions::selected(&damaged).unwrap().unwrap();
    std::fs::write(
        damaged
            .join("revisions")
            .join(id)
            .join(nightfall_showfile_storage::SNAPSHOT),
        b"truncated",
    )
    .unwrap();

    let factory = factory(false);
    let mut swaps = SwapOrchestrator::new(App::new());
    swaps.active_app_mut().world_mut().clear_trackers();
    for source in [
        root.path().join("missing"),
        unreadable,
        corrupt,
        saved,
        damaged,
    ] {
        let result = swaps.stage_and_swap_with_before_commit(&factory, load(&source), 0, |_| {
            panic!("invalid show reached commit")
        });
        assert!(result.is_err(), "{}", source.display());
        let world = swaps.active_app().world();
        assert!(
            !world.is_resource_changed::<State<AppState>>(),
            "staged {}",
            source.display()
        );
    }
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Discarding a staged close leaves both workers live. Committing it must empty their
/// mailboxes without a render, even if the previous world tries to publish again.
#[cfg(all(feature = "artnet", feature = "sacn"))]
#[test]
fn show_swap_close_revokes_output_without_rendering() {
    use nightfall_output_artnet::{ArtNetFrame, ArtNetOutputClient};
    use nightfall_output_sacn::{SacnFrame, SacnOutputClient};

    let (_guard, _root) = managed_show_fixture();
    let outputs = FakeOutputs::install();
    let saved = save_managed_show("Tour", &collect_snapshot(&mut setup_world()));
    let factory = factory(true);
    let mut swaps = SwapOrchestrator::new(factory.build(load(&saved)).unwrap());
    let world = swaps.active_app().world();
    let artnet = world.resource::<ArtNetOutputClient>().clone();
    let sacn = world.resource::<SacnOutputClient>().clone();
    let publish = || {
        artnet.publish(vec![ArtNetFrame {
            universe: 1,
            unicast_ip: None,
            data: [42; 512],
        }]);
        sacn.publish(vec![SacnFrame {
            universe: 1,
            unicast_ip: None,
            data: [42; 512],
        }]);
    };
    publish();
    let close = WorldBootstrap::Empty {
        showfile_name: None,
    };
    drop(swaps.stage_world(&factory, close.clone(), 1).unwrap());
    assert_eq!(artnet.published()[0].data[0], 42);
    assert_eq!(sacn.published()[0].data[0], 42);
    let _retired = swaps
        .stage_and_swap_with_before_commit(&factory, close, 0, |_| {})
        .unwrap();
    publish();
    assert!(artnet.published().is_empty());
    assert!(sacn.published().is_empty());
    let _closed = swaps
        .stage_and_swap_with_before_commit(&factory, load(&saved), 0, |_| {})
        .unwrap();
    publish();
    assert!(artnet.published().is_empty());
    assert!(sacn.published().is_empty());
    outputs.expect(&[]);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// The first Ready transition must respect a stored backup role even before Startup runs.
#[cfg(all(feature = "artnet", feature = "sacn"))]
#[test]
fn show_swap_enters_ready_with_standby_policy() {
    let (_guard, root) = managed_show_fixture();
    std::fs::write(
        root.path().join("backup.json"),
        br#"{"primary_address":"primary:3000"}"#,
    )
    .unwrap();
    let mut source = setup_world();
    source.resource_mut::<IoRuntimeSettings>().network_interface = Some("incoming".into());
    let saved = save_managed_show("Tour", &collect_snapshot(&mut source));
    let outputs = FakeOutputs::install();
    let mut active = factory(true).build(load(&saved)).unwrap();
    outputs.expect(&[]);
    assert!(
        active
            .world()
            .resource::<nightfall_io::DmxOutputStandby>()
            .is_standby()
    );
    active
        .world_mut()
        .run_schedule(bevy_state::state::StateTransition);
    assert_eq!(
        nightfall_output_artnet::record_bindings(true),
        [(false, None)]
    );
    assert_eq!(
        nightfall_output_sacn::record_bindings(true),
        [(true, Some("incoming".to_owned()))]
    );
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Staging consumes the snapshot selected at preflight, even if its file changes afterward.
#[test]
fn show_swap_reuses_the_validated_revision() {
    let (_guard, _root) = managed_show_fixture();
    let mut world = setup_world();
    seed_world(&mut world);
    let snapshot = collect_snapshot(&mut world);
    let saved = save_managed_show("Tour", &snapshot);
    let (_, id) = revisions::selected(&saved).unwrap().unwrap();
    let prepared = load(&saved).preflight().unwrap();
    std::fs::write(
        saved
            .join("revisions")
            .join(id)
            .join(nightfall_showfile_storage::SNAPSHOT),
        b"changed",
    )
    .unwrap();
    let factory = factory(false);
    let app = factory
        .build_prepared(prepared)
        .expect("use the decoded revision");
    assert_eq!(
        app.app
            .world()
            .resource::<DataProvider<Cue>>()
            .iter()
            .count(),
        snapshot.cues.len()
    );
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A valid snapshot can still fail to install its draft. Neither output may be rebound to
/// the host defaults while the old show keeps network DMX off.
#[cfg(all(feature = "artnet", feature = "sacn"))]
#[test]
fn show_swap_late_failure_preserves_disabled_outputs_and_live_bindings() {
    let (_guard, root) = managed_show_fixture();
    let source = root.path().join("incoming");
    std::fs::create_dir(&source).unwrap();
    let json = serialize_showfile_snapshot_json(&collect_snapshot(&mut setup_world())).unwrap();
    std::fs::write(source.join(SHOWFILE_SNAPSHOT_FILENAME), json).unwrap();
    let blocked = showfile_dir_path(Some("Tour")).unwrap();
    std::fs::create_dir_all(blocked.parent().unwrap()).unwrap();
    std::fs::write(&blocked, b"cannot create draft here").unwrap();

    let factory = factory(true);
    let outputs = FakeOutputs::install();
    for enabled in [false, true] {
        let mut swaps = SwapOrchestrator::new(App::new());
        let active = swaps.active_app_mut();
        active.insert_state(AppState::Ready);
        active.insert_resource(IoRuntimeSettings {
            network_output_enabled: enabled,
            network_interface: Some("live".into()),
            ..Default::default()
        });
        active.insert_resource(nightfall_io::NetworkInterfaceState {
            available_interfaces: vec![],
            default_interface: None,
        });
        active.add_plugins((
            nightfall_output_artnet::OutputArtnetPlugin,
            nightfall_output_sacn::OutputSacnPlugin,
        ));
        active
            .world_mut()
            .run_schedule(nightfall_io::DmxTransportSync);
        let expected = (enabled, enabled.then(|| "live".to_owned()));
        outputs.expect(&[expected]);
        let live_id = active.world().id();
        let failure = swaps
            .stage_and_swap_with_before_commit(&factory, load(&source), 0, |_| {
                panic!("failed checkout reached commit")
            })
            .expect_err("draft installation should fail");
        assert!(
            failure.contains("Cannot create the show folder"),
            "{failure}"
        );
        let live = swaps.active_app().world();
        assert_eq!(live.id(), live_id);
        let settings = live.resource::<IoRuntimeSettings>();
        assert_eq!(settings.network_output_enabled, enabled);
        assert_eq!(settings.network_interface.as_deref(), Some("live"));
        assert_eq!(*live.resource::<State<AppState>>().get(), AppState::Ready);
        outputs.expect(&[]);
    }
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A package scan can fail after decoding. Keep the live show silent, then activate the
/// repaired show through the same transaction and check its mount before the first frame.
#[cfg(all(feature = "fixture-library", feature = "artnet", feature = "sacn"))]
#[test]
fn show_swap_retries_a_failed_fixture_scan_without_enabling_network_output() {
    let (_guard, _root) = managed_show_fixture();
    let audio = "timeline-audio/track.wav";
    let live = showfile_draft_dir_path(Some("Live")).unwrap();
    let incoming = showfile_draft_dir_path(Some("Tour")).unwrap();
    for (draft, bytes) in [(&live, b"live"), (&incoming, b"tour")] {
        std::fs::create_dir_all(draft.join("timeline-audio")).unwrap();
        std::fs::write(draft.join(audio), bytes).unwrap();
        let mut snapshot = snapshot_with_audio(audio);
        let settings = IoRuntimeSettings {
            network_output_enabled: draft == &incoming,
            network_interface: Some("tour-interface".into()),
            ..Default::default()
        };
        snapshot.settings.insert(
            IO_SETTINGS_SECTION.key().to_owned(),
            serde_json::to_value(settings).unwrap(),
        );
        let json = serialize_showfile_snapshot_json(&snapshot).unwrap();
        std::fs::write(draft.join(SHOWFILE_SNAPSHOT_FILENAME), json).unwrap();
    }
    // A regular file in place of the fixture directory makes the package scan fail
    // even when the test runner can read every file.
    std::fs::write(incoming.join("fixtures"), b"not a directory").unwrap();
    let outputs = FakeOutputs::install();
    let factory = factory(true);
    let mut active = factory
        .build(WorldBootstrap::Showfile {
            name: Some("Live".into()),
            source: live.clone(),
        })
        .unwrap();
    active.world_mut().run_schedule(Update);
    outputs.expect(&[(false, None)]);
    let mut swaps = SwapOrchestrator::new(active);
    let result = swaps.stage_and_swap_with_before_commit(&factory, load(&incoming), 0, |_| {
        panic!("failed scan reached commit")
    });
    assert!(result.is_err());
    assert!(
        !swaps
            .active_app()
            .world()
            .resource::<IoRuntimeSettings>()
            .network_output_enabled
    );
    outputs.expect(&[]);

    std::fs::rename(incoming.join("fixtures"), incoming.join("obstruction")).unwrap();
    drop(
        swaps
            .stage_and_swap_with_before_commit(&factory, load(&incoming), 0, |_| {
                outputs.expect(&[]);
            })
            .unwrap(),
    );
    assert_eq!(
        nightfall::active_show_data_dir().as_deref(),
        Some(incoming.as_path())
    );
    assert_eq!(
        std::fs::read(
            nightfall_show_assets::prelude::ShowAssets::at(&incoming)
                .path(audio)
                .unwrap()
        )
        .unwrap(),
        b"tour"
    );
    let app = swaps.active_app_mut();
    app.world_mut().run_schedule(Update);
    outputs.expect(&[(true, Some("tour-interface".to_owned()))]);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Warm-up must leave both network workers alone. The first render after activation must
/// already see the selected interface, even when the settings did not change during warm-up.
#[cfg(all(feature = "artnet", feature = "sacn"))]
#[test]
fn show_swap_configures_outputs_before_first_publication() {
    let (_guard, _root) = managed_show_fixture();
    let mut source = setup_world();
    source.resource_mut::<IoRuntimeSettings>().network_interface = Some("incoming".into());
    let saved = save_managed_show("Tour", &collect_snapshot(&mut source));
    let factory = factory(true);
    let mut swaps = SwapOrchestrator::new(App::new());
    let outputs = FakeOutputs::install();
    let staged = swaps.stage_world(&factory, load(&saved), 2).unwrap();
    outputs.expect(&[]);
    drop(swaps.commit(staged, |_| {}).unwrap());
    let active = swaps.active_app_mut();
    active
        .world_mut()
        .run_schedule(bevy_state::state::StateTransition);
    outputs.expect(&[(true, Some("incoming".to_owned()))]);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}
