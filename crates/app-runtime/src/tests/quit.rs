// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::sync::{Arc, Mutex, mpsc};

use bevy_app::prelude::*;
use bevy_ecs::prelude::*;
use nightfall::prelude::VariableValue;
use nightfall_engine::prelude::*;

use super::{OutputTickCounter, test_log_config};
use crate::{
    DesktopQuit, DesktopQuitEvent, WorldBootstrap, WorldFactory,
    session::save_outgoing_show_draft,
    showfiles::{DraftSaveStatus, read_showfile_snapshot_from_path},
};
use crate::{OutputQuit, systems::quit_event::BeginQuit};

/// Builds an edited show with no prior save error and blocks the very next draft write.
fn block_final_save(root: &std::path::Path) -> App {
    nightfall::set_nightfall_data_dir(Some(root.to_path_buf()));
    nightfall::clear_active_show_data_dir();
    let mut app = WorldFactory::new(test_log_config(), false, false, false)
        .build(WorldBootstrap::Empty {
            showfile_name: Some("tour".into()),
        })
        .expect("create disposable show");
    app.insert_resource(BeginQuit(Box::new(|| OutputQuit::new(vec![]))));
    app.update();
    app.world()
        .resource::<GlobalVariables>()
        .set("unsaved", VariableValue::String("keep me".into()));
    let draft = root.join("shows/tour.nightfall-show/draft");
    std::fs::rename(&draft, root.join("original")).expect("move draft aside");
    std::fs::write(draft, b"not a folder").expect("block draft folder");
    app
}

/// The first write failure must leave a live world and a warning, even across later frames.
fn assert_quit_held(app: &mut App) {
    for _ in 0..3 {
        app.update();
        assert!(
            app.should_exit().is_none(),
            "failed save must hold the exit"
        );
        assert!(
            app.world().resource::<DraftSaveStatus>().error.is_some(),
            "clients must learn of the first failed write"
        );
    }
}

/// Closing the last desktop window must wait even if all earlier saves worked.
#[tokio::test]
async fn desktop_quit_holds_on_first_write_failure() {
    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut app = block_final_save(root.path());
    let (tx, rx) = mpsc::channel();
    app.insert_resource(DesktopQuit(Arc::new(move |event| tx.send(event).unwrap())));
    assert!(request_graceful_exit("desktop app quit"));
    assert_quit_held(&mut app);
    let DesktopQuitEvent::SaveFailed { reply, .. } = rx.try_recv().unwrap() else {
        panic!("expected a decision before any deadline");
    };
    assert!(!request_graceful_exit("repeated close"));
    send_engine_command(&mut app, EngineCommand::Quit);
    assert_quit_held(&mut app);
    assert!(rx.try_recv().is_err(), "no second prompt or deadline");
    reply.send(QuitDecision::Cancel).unwrap();
    app.update();
    assert!(matches!(rx.try_recv(), Ok(DesktopQuitEvent::Cancelled)));
    assert!(!is_graceful_exit_requested());
    assert!(app.should_exit().is_none());
    assert!(
        app.world()
            .resource::<GlobalVariables>()
            .get("unsaved")
            .is_ok()
    );
    unblock_final_save(root.path());
    assert!(request_graceful_exit("new desktop quit"));
    app.update();
    assert!(matches!(rx.try_recv(), Ok(DesktopQuitEvent::Committed)));
    assert_eq!(app.should_exit(), Some(AppExit::Success));
    cancel_graceful_exit();
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Sends one tracked command without a client connection.
fn send_engine_command(app: &mut App, command: EngineCommand) {
    let envelope = CommandEnvelope::new(command, CommandOrigin::Cli, ReplyTarget::Detached);
    app.world_mut()
        .resource_mut::<CommandTracker>()
        .register(&envelope)
        .unwrap();
    app.world_mut().write_message(envelope);
}

/// Returns the exact failed attempt a connected client can answer.
fn pending_attempt(app: &App) -> String {
    app.world()
        .resource::<DraftSaveStatus>()
        .quit_attempt
        .clone()
        .expect("web decision")
}

/// A retry must save the latest edits. An answer to an older prompt cannot discard them.
#[tokio::test]
async fn engine_quit_holds_on_first_write_failure() {
    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut app = block_final_save(root.path());
    send_engine_command(&mut app, EngineCommand::Quit);
    assert_quit_held(&mut app);
    let attempt = pending_attempt(&app);
    send_engine_command(
        &mut app,
        EngineCommand::ResolveQuit {
            attempt: attempt.clone(),
            decision: QuitDecision::Retry,
        },
    );
    assert_quit_held(&mut app);
    let retry = pending_attempt(&app);
    assert_ne!(retry, attempt);
    send_engine_command(
        &mut app,
        EngineCommand::ResolveQuit {
            attempt,
            decision: QuitDecision::Discard,
        },
    );
    assert_quit_held(&mut app);
    let draft = unblock_final_save(root.path());
    app.world()
        .resource::<GlobalVariables>()
        .set("unsaved", VariableValue::String("latest".into()));
    send_engine_command(
        &mut app,
        EngineCommand::ResolveQuit {
            attempt: retry,
            decision: QuitDecision::Retry,
        },
    );
    app.update();
    assert_eq!(app.should_exit(), Some(AppExit::Success));
    let saved = read_showfile_snapshot_from_path(&draft).unwrap();
    assert!(
        matches!(&saved.variables["unsaved"], VariableValue::String(value) if value == "latest")
    );
    assert_eq!(app.world().resource::<CommandTracker>().active_count(), 0);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Restores the original folder and returns its path for checking the next save.
fn unblock_final_save(root: &std::path::Path) -> std::path::PathBuf {
    let draft = root.join("shows/tour.nightfall-show/draft");
    std::fs::remove_file(&draft).unwrap();
    std::fs::rename(root.join("original"), &draft).unwrap();
    draft
}

/// A background draft only covers edits made before it started. Quit must save newer edits too.
#[tokio::test]
async fn quit_saves_edits_made_after_a_background_draft_started() {
    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut app = block_final_save(root.path());
    let draft = unblock_final_save(root.path());
    app.world_mut().write_message(LastClientDisconnected);
    app.update();
    assert!(
        app.world()
            .resource::<crate::showfiles::BackgroundShowfileWrite>()
            .is_active()
    );
    app.world()
        .resource::<GlobalVariables>()
        .set("unsaved", VariableValue::String("after snapshot".into()));
    send_engine_command(&mut app, EngineCommand::Quit);
    app.update();
    assert_eq!(app.should_exit(), Some(AppExit::Success));
    assert!(
        !app.world()
            .resource::<crate::showfiles::BackgroundShowfileWrite>()
            .is_active()
    );
    let saved = read_showfile_snapshot_from_path(&draft).unwrap();
    assert!(matches!(
        &saved.variables["unsaved"],
        VariableValue::String(value) if value == "after snapshot"
    ));
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// An old failure cannot decide a new quit when the folder has become writable again.
#[tokio::test]
async fn quit_rechecks_a_previous_autosave_error() {
    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut app = block_final_save(root.path());
    assert!(save_outgoing_show_draft(&mut app).is_some());
    let draft = unblock_final_save(root.path());
    send_engine_command(&mut app, EngineCommand::Quit);
    app.update();
    assert_eq!(app.should_exit(), Some(AppExit::Success));
    let saved = read_showfile_snapshot_from_path(&draft).unwrap();
    assert!(matches!(
        &saved.variables["unsaved"],
        VariableValue::String(value) if value == "keep me"
    ));
    assert!(app.world().resource::<DraftSaveStatus>().error.is_none());
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Lets a test release each simulated worker individually, without binding a transport.
fn blocked_stop(worker: &mpsc::Sender<mpsc::Sender<()>>) -> OutputQuit {
    let (release, block) = mpsc::channel();
    worker.send(release).unwrap();
    OutputQuit::new(vec![std::thread::spawn(move || {
        let _ = block.recv();
    })])
}

/// A failed write must keep client replies running without feeding another DMX frame.
#[tokio::test]
async fn quit_suspends_dmx_but_keeps_client_feedback() {
    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut app = block_final_save(root.path());
    app.init_resource::<OutputTickCounter>();
    // Model a worker that repeats its last frame until the shutdown request withdraws it.
    let latest = Arc::new(Mutex::new(Some("old")));
    let cache = latest.clone();
    let (worker, requests) = mpsc::channel();
    app.insert_resource(BeginQuit(Box::new(move || {
        *cache.lock().unwrap() = None;
        blocked_stop(&worker)
    })));
    let cache = latest.clone();
    app.add_systems(
        Render,
        (move |mut counter: ResMut<OutputTickCounter>| {
            *cache.lock().unwrap() = Some("fresh");
            counter.dmx_output += 1;
        })
        .in_set(DmxOutput),
    );
    app.add_systems(
        PostUpdate,
        (|mut counter: ResMut<OutputTickCounter>| {
            counter.client_feedback += 1;
        })
        .in_set(ClientFeedback),
    );
    send_engine_command(&mut app, EngineCommand::Quit);
    for _ in 0..3 {
        app.world_mut()
            .resource_mut::<RenderPass>()
            .set_renders(true);
        app.update();
    }
    let counter = app.world().resource::<OutputTickCounter>();
    assert_eq!(counter.client_feedback, 3);
    assert_eq!(counter.dmx_output, 0);
    assert_eq!(*latest.lock().unwrap(), None);
    let attempt = pending_attempt(&app);
    send_engine_command(
        &mut app,
        EngineCommand::ResolveQuit {
            attempt,
            decision: QuitDecision::Cancel,
        },
    );
    app.world_mut()
        .resource_mut::<RenderPass>()
        .set_renders(false);
    app.update();
    assert_eq!(
        *latest.lock().unwrap(),
        None,
        "no replay on an input-only update"
    );
    assert!(matches!(
        *app.world().resource::<FinalSave>(),
        FinalSave::Cancelling
    ));
    assert!(app.world().resource::<DraftSaveStatus>().error.is_some());
    app.world_mut()
        .resource_mut::<RenderPass>()
        .set_renders(true);
    app.update();
    assert_eq!(*latest.lock().unwrap(), None, "worker is still stopping");
    requests.try_recv().unwrap().send(()).unwrap();
    app.world_mut()
        .resource_mut::<RenderPass>()
        .set_renders(false);
    for _ in 0..20 {
        app.update();
        if !app.world().resource::<FinalSave>().active() {
            break;
        }
    }
    assert!(!app.world().resource::<FinalSave>().active());
    assert_eq!(*latest.lock().unwrap(), None, "no stale frame after join");
    app.world_mut()
        .resource_mut::<RenderPass>()
        .set_renders(true);
    app.update();
    assert_eq!(*latest.lock().unwrap(), Some("fresh"));
    let policy = app
        .world()
        .resource::<nightfall_io::TransportRuntimePolicy>();
    assert!(!policy.allow_network_output && !policy.allow_usb_output);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Even when Cancel and a new quit overlap teardown, neither the first worker's late exit
/// nor repeated polls may acknowledge the second quit before its own worker exits.
#[tokio::test]
async fn delayed_stop_cannot_acknowledge_a_later_quit() {
    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut app = block_final_save(root.path());
    let (worker, requests) = mpsc::channel();
    app.insert_resource(BeginQuit(Box::new(move || blocked_stop(&worker))));
    send_engine_command(&mut app, EngineCommand::Quit);
    assert_quit_held(&mut app);
    let old = requests.try_recv().unwrap();
    let attempt = pending_attempt(&app);
    send_engine_command(
        &mut app,
        EngineCommand::ResolveQuit {
            attempt,
            decision: QuitDecision::Retry,
        },
    );
    assert_quit_held(&mut app);
    assert!(requests.try_recv().is_err(), "retry must reuse the stop");
    let attempt = pending_attempt(&app);
    send_engine_command(
        &mut app,
        EngineCommand::ResolveQuit {
            attempt,
            decision: QuitDecision::Cancel,
        },
    );
    app.update();
    assert!(app.world().resource::<FinalSave>().active());
    unblock_final_save(root.path());
    send_engine_command(&mut app, EngineCommand::Quit);
    app.update();
    let current = requests.try_recv().unwrap();
    old.send(()).unwrap();
    app.add_systems(
        Update,
        (|phase: Res<FinalSave>| assert!(*phase != FinalSave::Committed)).in_set(InputHandling),
    );
    for _ in 0..3 {
        app.update();
        assert!(app.should_exit().is_none());
        assert!(app.world().resource::<FinalSave>().active());
        assert_eq!(app.world().resource::<CommandTracker>().active_count(), 1);
    }
    current.send(()).unwrap();
    for _ in 0..20 {
        app.update();
        if app.should_exit().is_some() {
            break;
        }
    }
    assert_eq!(app.should_exit(), Some(AppExit::Success));
    assert_eq!(app.world().resource::<CommandTracker>().active_count(), 0);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// A worker failure cannot acknowledge a clean exit, even if the final save succeeded.
#[tokio::test]
async fn failed_stop_holds_exit() {
    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut app = block_final_save(root.path());
    unblock_final_save(root.path());
    app.insert_resource(BeginQuit(Box::new(OutputQuit::failed)));
    send_engine_command(&mut app, EngineCommand::Quit);
    for _ in 0..3 {
        app.update();
        assert!(app.should_exit().is_none());
        assert!(*app.world().resource::<FinalSave>() == FinalSave::Committed);
    }
    assert_eq!(app.world().resource::<CommandTracker>().active_count(), 0);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}

/// Discard must not rewrite the previous draft, even if a disconnect races the decision.
#[tokio::test]
async fn discard_leaves_last_good_draft_intact() {
    let _guard = crate::process_config_lock().lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut app = block_final_save(root.path());
    send_engine_command(&mut app, EngineCommand::Quit);
    assert_quit_held(&mut app);
    let attempt = pending_attempt(&app);
    let draft = unblock_final_save(root.path());
    let snapshot = draft.join("showfile.json.gz");
    let previous = std::fs::read(&snapshot).unwrap();
    app.world_mut().write_message(LastClientDisconnected);
    send_engine_command(
        &mut app,
        EngineCommand::ResolveQuit {
            attempt,
            decision: QuitDecision::Discard,
        },
    );
    app.update();
    assert_eq!(app.should_exit(), Some(AppExit::Success));
    assert!(app.world().resource::<FinalSave>().active());
    assert_eq!(std::fs::read(snapshot).unwrap(), previous);
    nightfall::clear_active_show_data_dir();
    nightfall::set_nightfall_data_dir(None);
}
