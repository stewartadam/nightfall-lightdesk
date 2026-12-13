// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Carries agent requests from the HTTP server into the engine and their results back.
//!
//! Reads run as closures on the engine thread with the world borrowed, between frames' other
//! systems, so an agent sees the same state clients do. Writes go through the same command
//! ingress as the Web UI, attributed to the agent, and wait for the command's terminal result.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bevy_app::{App, Last, PreUpdate};
use bevy_ecs::prelude::*;
use nightfall_engine::prelude::*;
use serde_json::Value;
use tokio::sync::oneshot;

/// How long a read waits for the engine to run it.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a command waits for its terminal result.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Work run on the engine thread with the world borrowed.
type WorldTask = Box<dyn FnOnce(&mut World) + Send>;

/// Terminal result of one agent command, with the notices it produced on the way.
#[derive(Debug, Clone)]
pub struct CommandReport {
    /// Success, with any domain output, or the structured failure.
    pub outcome: CommandOutcome,
    /// Operator feedback the command produced, such as command line output.
    pub notices: Vec<String>,
}

/// A command waiting for its terminal result.
struct Waiter {
    /// Notices received so far.
    notices: Vec<String>,
    /// Receives the report once the command finishes.
    done: oneshot::Sender<CommandReport>,
}

/// Commands agents submitted that have not finished yet, keyed by command identity.
#[derive(Clone, Default, Resource)]
struct CommandWaiters(Arc<Mutex<HashMap<CommandId, Waiter>>>);

/// Queue of reads waiting for the engine thread.
#[derive(Resource)]
struct WorldTasks(async_channel::Receiver<WorldTask>);

/// Handle the HTTP server uses to read state and submit commands.
#[derive(Clone)]
pub struct AgentBridge {
    tasks: async_channel::Sender<WorldTask>,
    waker: FrameWaker,
    commands: CommandSender,
    waiters: CommandWaiters,
}

impl AgentBridge {
    /// Runs `read` on the engine thread and returns its result.
    pub async fn read<T, F>(&self, read: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&mut World) -> T + Send + 'static,
    {
        let (reply, result) = oneshot::channel();
        let task: WorldTask = Box::new(move |world| {
            let _ = reply.send(read(world));
        });
        self.tasks
            .send(task)
            .await
            .map_err(|_| "The desk is shutting down".to_string())?;
        self.waker.wake();
        match tokio::time::timeout(READ_TIMEOUT, result).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(_)) => Err("The desk dropped the request".to_string()),
            Err(_) => Err("The desk did not answer in time".to_string()),
        }
    }

    /// Submits one command through client ingress and waits for its terminal result.
    ///
    /// `module` and `command` take the same JSON the Web UI sends. Commands that share an
    /// `undo_id` undo together.
    pub async fn submit(
        &self,
        module: &str,
        command: Value,
        origin: CommandOrigin,
        undo_id: Option<UndoId>,
    ) -> Result<CommandReport, String> {
        let command_id = CommandId::new();
        let report = self.waiters.expect(command_id);
        let envelope = CommandJsonEnvelope {
            command_id,
            undo_id,
            module: module.to_string(),
            command,
            reply_target: ReplyTarget::Detached,
            origin,
        };
        if self.commands.send(envelope).await.is_err() {
            self.waiters.lock().remove(&command_id);
            return Err("The desk is shutting down".to_string());
        }
        self.wait(PendingReport { command_id, report }).await
    }

    /// Waits for a command registered with [`expect_report`] to finish.
    pub async fn wait(&self, pending: PendingReport) -> Result<CommandReport, String> {
        match tokio::time::timeout(COMMAND_TIMEOUT, pending.report).await {
            Ok(Ok(report)) => Ok(report),
            Ok(Err(_)) => Err("The desk dropped the command".to_string()),
            Err(_) => {
                self.waiters.lock().remove(&pending.command_id);
                Err("The command did not finish in time. It may still complete.".to_string())
            }
        }
    }
}

/// A command the bridge is collecting the terminal result of.
pub struct PendingReport {
    command_id: CommandId,
    report: oneshot::Receiver<CommandReport>,
}

/// Starts collecting the terminal result of a command submitted on the engine thread.
///
/// Call it in the same world task that submitted the command, before the frame's commands
/// run, so the result cannot arrive first. Await it with [`AgentBridge::wait`].
pub fn expect_report(world: &World, command_id: CommandId) -> PendingReport {
    let report = world.resource::<CommandWaiters>().expect(command_id);
    PendingReport { command_id, report }
}

impl CommandWaiters {
    /// Registers a waiter for `command_id` and returns where its report arrives.
    fn expect(&self, command_id: CommandId) -> oneshot::Receiver<CommandReport> {
        let (done, report) = oneshot::channel();
        self.lock().insert(
            command_id,
            Waiter {
                notices: Vec::new(),
                done,
            },
        );
        report
    }

    /// Locks the waiter table.
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<CommandId, Waiter>> {
        self.0
            .lock()
            .expect("agent command waiters should not be poisoned")
    }
}

/// Installs the engine side of the bridge and returns the handle for the HTTP server.
///
/// Call it once the engine's client bridge exists.
pub(crate) fn build(app: &mut App) -> AgentBridge {
    let (tasks, receiver) = async_channel::unbounded();
    let waiters = CommandWaiters::default();
    app.insert_resource(WorldTasks(receiver));
    app.insert_resource(waiters.clone());
    app.add_systems(PreUpdate, run_world_tasks);
    app.add_systems(Last, deliver_command_reports);
    let world = app.world();
    AgentBridge {
        tasks,
        waker: world.resource::<FrameWaker>().clone(),
        commands: world.resource::<ClientBridgeHost>().command_sender(),
        waiters,
    }
}

/// Runs every queued read against the world.
fn run_world_tasks(world: &mut World) {
    let tasks: Vec<WorldTask> = {
        let receiver = &world.resource::<WorldTasks>().0;
        std::iter::from_fn(|| receiver.try_recv().ok()).collect()
    };
    for task in tasks {
        task(world);
    }
}

/// Collects notices for agent commands and hands each finished command its report.
fn deliver_command_reports(
    mut results: MessageReader<CommandResult>,
    mut notices: MessageReader<CommandNoticeReply>,
    waiters: Res<CommandWaiters>,
) {
    let mut waiters = waiters.lock();
    if waiters.is_empty() {
        results.clear();
        notices.clear();
        return;
    }
    for reply in notices.read() {
        if let Some(waiter) = waiters.get_mut(&reply.notice.command_id) {
            waiter.notices.push(reply.notice.message.clone());
        }
    }
    for result in results.read() {
        if let Some(waiter) = waiters.remove(&result.command_id) {
            let _ = waiter.done.send(CommandReport {
                outcome: result.outcome.clone(),
                notices: waiter.notices,
            });
        }
    }
}
