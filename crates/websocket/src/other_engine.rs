// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Recognizes another Nightfall engine on this computer, asks it to quit, and ends it when the
//! operator decides that it must go.
//!
//! Recognizing and asking use the messages that every engine since the first beta sends and
//! accepts, so they also work with an older copy. A frozen engine answers neither, so it is
//! recognized by the name of the process that listens on the port.

use std::{net::Ipv4Addr, time::Duration};

use futures_util::{SinkExt, StreamExt};
use listeners::{Protocol, SocketState};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};
use uuid::Uuid;

/// How long another program has to introduce itself as an engine.
const GREETING_TIMEOUT: Duration = Duration::from_secs(2);
/// How long an engine has to say which showfile it has open.
const SHOWFILE_TIMEOUT: Duration = Duration::from_secs(2);
/// How long an engine has to save its draft and agree to quit.
const QUIT_TIMEOUT: Duration = Duration::from_secs(10);

/// Executables that run an engine: the desktop app and the headless one.
const ENGINE_HOSTS: [&str; 2] = ["nightfall-app", "nightfall-headless"];

type EngineSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Why another Nightfall engine still runs after it was asked to quit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuitRefusal {
    /// It never answered, as a frozen engine does.
    Unresponsive,
    /// It answered that it keeps running, with its reason, such as a draft that can't be saved.
    Refused(String),
}

/// A program that listens on a port of this computer.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PortHolder {
    /// The ID of its process.
    pub pid: u32,
    /// The name of its executable.
    pub name: String,
}

/// Another Nightfall engine on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OtherEngine {
    /// The name of the showfile it has open, when it says so.
    pub showfile: Option<String>,
}

/// Returns the Nightfall engine on `port` of this computer, if a program there is one: it answers
/// like an engine, or one of `holders` has a name that says so, which covers an engine that no
/// longer responds.
pub async fn find_engine(port: u16, holders: &[PortHolder]) -> Option<OtherEngine> {
    if let Some(mut socket) = connect(port).await {
        let showfile = timeout(SHOWFILE_TIMEOUT, open_showfile(&mut socket))
            .await
            .ok()
            .flatten();
        return Some(OtherEngine { showfile });
    }
    holders
        .iter()
        .any(is_named_nightfall)
        .then(OtherEngine::default)
}

/// Returns whether the executable of `holder` has a Nightfall name, such as `nightfall-app`.
fn is_named_nightfall(holder: &PortHolder) -> bool {
    holder.name.to_lowercase().starts_with("nightfall")
}

/// Asks the engine behind `socket` for its state and returns the name of the showfile it has
/// open, which it reports while it sends that state. `None` if it finishes without naming one.
async fn open_showfile(socket: &mut EngineSocket) -> Option<String> {
    let command_id = Uuid::new_v4();
    let command = json!({
        "command_id": command_id,
        "undo_id": command_id,
        "module": "EngineCommand",
        "command": { "type": "ResyncState" },
    });
    socket.send(Message::text(command.to_string())).await.ok()?;
    while let Some(Ok(message)) = socket.next().await {
        let Message::Binary(bytes) = message else {
            continue;
        };
        let Some(body) = bytes.get(1..) else {
            continue;
        };
        match minicbor_serde::from_slice::<StateMessage>(body) {
            Ok(StateMessage::ResyncComplete) => return None,
            Ok(StateMessage::UiNotification(Notification::CurrentShowfileChanged { name })) => {
                return Some(name.unwrap_or_else(|| "default".to_string()));
            }
            _ => {}
        }
    }
    None
}

/// The messages of an engine's state that tell which showfile it has open. They are read into
/// these types because they carry IDs as bytes, which [`decode`] can't represent.
#[derive(Deserialize)]
#[serde(tag = "type", content = "data")]
enum StateMessage {
    UiNotification(Notification),
    ResyncComplete,
    #[serde(other)]
    Other,
}

/// The notifications of a [`StateMessage`] that matter here.
#[derive(Deserialize)]
#[serde(tag = "type", content = "data")]
enum Notification {
    CurrentShowfileChanged {
        /// `None` for the default showfile.
        name: Option<String>,
    },
    #[serde(other)]
    Other,
}

/// Ends the other Nightfall that listens on `port` of this computer without letting it save.
///
/// Programs can share a port number on different addresses, so only the ones named like Nightfall
/// are ended. An engine under another name is ended only when it is the port's single program.
/// The error is the reason, for the operator.
pub fn force_quit_port_holders(port: u16) -> Result<(), String> {
    let holders = force_quit_targets(port, port_holders(port))?;
    for PortHolder { pid, name } in holders {
        tracing::warn!("Force quitting {name} (process {pid}), which uses port {port}");
        kill(pid).map_err(|error| format!("{name} (process {pid}): {error}"))?;
    }
    Ok(())
}

/// Chooses which of the `holders` of `port` a force quit ends, or says why none can be chosen.
fn force_quit_targets(port: u16, mut holders: Vec<PortHolder>) -> Result<Vec<PortHolder>, String> {
    if holders.iter().any(is_named_nightfall) {
        holders.retain(is_named_nightfall);
        return Ok(holders);
    }
    match holders.len() {
        0 => Err(format!("No program that uses port {port} was found.")),
        1 => Ok(holders),
        _ => Err(format!(
            "Several programs use port {port}, and none of them is named Nightfall."
        )),
    }
}

/// Lists every other program that listens on TCP `port` of this computer.
pub fn port_holders(port: u16) -> Vec<PortHolder> {
    let mut holders: Vec<_> = other_listeners()
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "Could not list listening programs; treating port {port} as held by an unknown program");
            Vec::new()
        })
        .into_iter()
        .filter(|(listening_port, _)| *listening_port == port)
        .map(|(_, holder)| holder)
        .collect();
    holders.sort();
    holders.dedup();
    holders
}

/// Returns whether another Nightfall engine runs on this computer, on any port. Every engine
/// listens on one for as long as it runs. The error says why the listening programs can't be
/// listed.
pub fn other_engine_runs() -> Result<bool, String> {
    let listeners = other_listeners()?;
    Ok(listeners.iter().any(|(_, holder)| is_engine_host(holder)))
}

/// Returns whether `holder` is one of the programs that run an engine. Other programs of this
/// project, such as the worktree dashboard, have Nightfall names too.
fn is_engine_host(holder: &PortHolder) -> bool {
    let name = holder.name.to_lowercase();
    ENGINE_HOSTS
        .iter()
        .any(|host| name.strip_suffix(".exe").unwrap_or(&name) == *host)
}

/// Lists the TCP ports that other programs on this computer listen on, with each program.
fn other_listeners() -> Result<Vec<(u16, PortHolder)>, String> {
    let own = std::process::id();
    let all = listeners::get_all().map_err(|error| error.to_string())?;
    Ok(all
        .into_iter()
        .filter(|listener| {
            listener.protocol == Protocol::TCP
                && listener.state == SocketState::Listen
                && listener.process.pid != own
        })
        .map(|listener| {
            let name = executable_name(&listener.process.path, listener.process.name);
            let pid = listener.process.pid;
            (listener.socket.port(), PortHolder { pid, name })
        })
        .collect())
}

/// Returns the file name of the executable at `path`, or `name` when the system gave no path.
/// Linux cuts the name it reports to 15 characters, so the path is preferred.
fn executable_name(path: &str, name: String) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|file| file.to_string_lossy().into_owned())
        .unwrap_or(name)
}

/// Ends the process `pid` at once.
#[cfg(unix)]
fn kill(pid: u32) -> Result<(), String> {
    use nix::{
        sys::signal::{Signal, kill},
        unistd::Pid,
    };
    let pid = i32::try_from(pid).map_err(|error| error.to_string())?;
    kill(Pid::from_raw(pid), Signal::SIGKILL).map_err(|error| error.desc().to_string())
}

/// Ends the process `pid` at once.
#[cfg(windows)]
fn kill(pid: u32) -> Result<(), String> {
    let output = std::process::Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// Asks the Nightfall engine on `port` of this computer to save its draft and quit.
///
/// Returns once it agrees, which is before it releases the port.
pub async fn request_engine_quit(port: u16) -> Result<(), QuitRefusal> {
    let mut socket = connect(port).await.ok_or(QuitRefusal::Unresponsive)?;
    let command_id = Uuid::new_v4();
    let command = json!({
        "command_id": command_id,
        "undo_id": command_id,
        "module": "EngineCommand",
        "command": { "type": "Quit" },
    });
    socket
        .send(Message::text(command.to_string()))
        .await
        .map_err(|_| QuitRefusal::Unresponsive)?;
    timeout(QUIT_TIMEOUT, quit_outcome(&mut socket, command_id))
        .await
        .unwrap_or(Err(QuitRefusal::Unresponsive))
}

/// Connects to the program on `port` and returns the connection if it greets like an engine, whose
/// first message is always its version.
async fn connect(port: u16) -> Option<EngineSocket> {
    timeout(GREETING_TIMEOUT, async {
        let url = format!("ws://{}:{port}/ws", Ipv4Addr::LOCALHOST);
        let (mut socket, _) = connect_async(url).await.ok()?;
        let greeting = decode(&socket.next().await?.ok()?)?;
        (greeting["type"] == "ServerVersion").then_some(socket)
    })
    .await
    .ok()
    .flatten()
}

/// Waits for the engine's answer to the quit command. An engine that closes the connection first
/// is already quitting.
async fn quit_outcome(socket: &mut EngineSocket, command_id: Uuid) -> Result<(), QuitRefusal> {
    while let Some(Ok(message)) = socket.next().await {
        let Some(message) = decode(&message) else {
            continue;
        };
        let result = &message["data"];
        // Engines write the ID without hyphens, so compare its value and not its text.
        let answered = result["command_id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok());
        if message["type"] != "CommandResult" || answered != Some(command_id) {
            continue;
        }
        let outcome = &result["outcome"];
        if outcome["type"] == "Failed" {
            let reason = outcome["data"]["message"].as_str().unwrap_or_default();
            return Err(QuitRefusal::Refused(reason.to_string()));
        }
        return Ok(());
    }
    Ok(())
}

/// Decodes an engine message: one delivery byte followed by CBOR.
fn decode(message: &Message) -> Option<Value> {
    let Message::Binary(bytes) = message else {
        return None;
    };
    minicbor_serde::from_slice(bytes.get(1..)?).ok()
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    use super::*;

    /// Encodes `message` the way an engine sends it.
    fn encode(message: &Value) -> Message {
        let mut bytes = vec![nightfall_engine::prelude::DISCRIMINATOR_NON_DROPPABLE];
        bytes.extend(minicbor_serde::to_vec(message).unwrap());
        Message::Binary(bytes.into())
    }

    /// Starts a stand-in program that greets each connection with `greeting`, answers a request
    /// for its state by naming `SHOWFILE` when `names_showfile`, and answers a quit command with
    /// `outcome`, using the hyphen-free ID of a real engine, or by closing the connection when
    /// there is none.
    async fn stand_in(greeting: Value, outcome: Option<Value>, names_showfile: bool) -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut socket = accept_async(stream).await.unwrap();
                socket.send(encode(&greeting)).await.unwrap();
                let Some(Ok(Message::Text(command))) = socket.next().await else {
                    continue;
                };
                let command: Value = serde_json::from_str(&command).unwrap();
                assert_eq!(command["module"], "EngineCommand");
                if command["command"] == json!({ "type": "ResyncState" }) {
                    if names_showfile {
                        socket.send(showfile_notice()).await.unwrap();
                    }
                    let complete = json!({ "type": "ResyncComplete" });
                    socket.send(encode(&complete)).await.unwrap();
                    continue;
                }
                assert_eq!(command["command"], json!({ "type": "Quit" }));
                if let Some(outcome) = &outcome {
                    let id = command["command_id"].as_str().unwrap();
                    let id = Uuid::parse_str(id).unwrap().simple().to_string();
                    let result = json!({
                        "type": "CommandResult",
                        "data": { "command_id": id, "outcome": outcome },
                    });
                    socket.send(encode(&result)).await.unwrap();
                }
            }
        });
        port
    }

    /// A force quit spares another application that shares the port number with Nightfall, and
    /// ends a program under another name only when it holds the port alone.
    #[test]
    fn force_quit_spares_other_applications() {
        let holder = |pid, name: &str| PortHolder {
            pid,
            name: name.to_string(),
        };
        let nightfall = holder(1, "Nightfall-app");
        let other = holder(2, "python3");
        assert_eq!(
            force_quit_targets(1, vec![nightfall.clone(), other.clone()]),
            Ok(vec![nightfall])
        );
        assert_eq!(
            force_quit_targets(1, vec![other.clone()]),
            Ok(vec![other.clone()])
        );
        assert!(force_quit_targets(1, vec![other, holder(3, "node")]).is_err());
        assert!(force_quit_targets(1, vec![]).is_err());
    }

    /// Only the programs that run an engine count as one, not every program of this project.
    #[test]
    fn engine_hosts_are_told_from_other_nightfall_programs() {
        let holder = |name: &str| PortHolder {
            pid: 1,
            name: name.to_string(),
        };
        assert!(is_engine_host(&holder("nightfall-app")));
        assert!(is_engine_host(&holder("nightfall-headless.exe")));
        assert!(!is_engine_host(&holder("nightfall-cli")));
        assert!(!is_engine_host(&holder("node")));
    }

    /// The showfile that a stand-in engine says it has open.
    const SHOWFILE: &str = "Friday night";

    /// The message with which an engine names its open showfile, as it encodes it: the change ID
    /// travels as bytes.
    #[derive(serde::Serialize)]
    struct ShowfileNotice {
        r#type: &'static str,
        data: ShowfileNotification,
    }

    /// The notification inside a [`ShowfileNotice`].
    #[derive(serde::Serialize)]
    struct ShowfileNotification {
        r#type: &'static str,
        data: ShowfileChange,
    }

    /// The showfile named by a [`ShowfileNotification`].
    #[derive(serde::Serialize)]
    struct ShowfileChange {
        name: &'static str,
        change_id: Uuid,
    }

    /// Encodes the message with which an engine names `SHOWFILE` as its open showfile.
    fn showfile_notice() -> Message {
        let notice = ShowfileNotice {
            r#type: "UiNotification",
            data: ShowfileNotification {
                r#type: "CurrentShowfileChanged",
                data: ShowfileChange {
                    name: SHOWFILE,
                    change_id: Uuid::new_v4(),
                },
            },
        };
        let mut bytes = vec![nightfall_engine::prelude::DISCRIMINATOR_NON_DROPPABLE];
        bytes.extend(minicbor_serde::to_vec(&notice).unwrap());
        Message::Binary(bytes.into())
    }

    /// An engine's open showfile is read from the state it sends on request.
    #[tokio::test]
    async fn engine_names_its_showfile() {
        let port = stand_in(engine_greeting(), None, true).await;
        let engine = find_engine(port, &[]).await.unwrap();
        assert_eq!(engine.showfile.as_deref(), Some(SHOWFILE));
    }

    /// Returns the first message every engine sends.
    fn engine_greeting() -> Value {
        json!({ "type": "ServerVersion", "data": "0.1.0-beta.2" })
    }

    /// An engine agrees to quit by saying so, or by closing the connection while it stops.
    #[tokio::test]
    async fn engine_agrees_to_quit() {
        for outcome in [Some(json!({ "type": "Succeeded" })), None] {
            let port = stand_in(engine_greeting(), outcome, false).await;
            assert_eq!(find_engine(port, &[]).await, Some(OtherEngine::default()));
            assert_eq!(request_engine_quit(port).await, Ok(()));
        }
    }

    /// An engine that can't save its draft keeps running, and its reason reaches the operator.
    #[tokio::test]
    async fn refused_quit_carries_the_reason() {
        let outcome = json!({ "type": "Failed", "data": { "code": "x", "message": "disk full" } });
        let port = stand_in(engine_greeting(), Some(outcome), false).await;
        assert_eq!(
            request_engine_quit(port).await,
            Err(QuitRefusal::Refused("disk full".to_string()))
        );
    }

    /// Another WebSocket server is not an engine and is never sent the quit command.
    #[tokio::test]
    async fn other_programs_are_not_engines() {
        let port = stand_in(json!({ "type": "Hello" }), None, false).await;
        assert_eq!(find_engine(port, &[]).await, None);
        let holder = |name: &str| PortHolder {
            pid: 1,
            name: name.to_string(),
        };
        assert_eq!(find_engine(port, &[holder("python3")]).await, None);
        assert_eq!(
            find_engine(port, &[holder("nightfall-headless")]).await,
            Some(OtherEngine::default())
        );
        assert_eq!(
            request_engine_quit(port).await,
            Err(QuitRefusal::Unresponsive)
        );
    }

    /// Force quitting ends the program on the port, and reports when there is none.
    #[cfg(unix)]
    #[tokio::test]
    async fn force_quit_ends_the_program_on_the_port() {
        let port = {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            listener.local_addr().unwrap().port()
        };
        assert!(force_quit_port_holders(port).is_err());

        let script = format!(
            "import socket,time\ns=socket.socket()\ns.bind(('127.0.0.1',{port}))\ns.listen()\nprint('ready',flush=True)\ntime.sleep(60)"
        );
        let mut holder = std::process::Command::new("python3")
            .args(["-c", &script])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = [0; 5];
        std::io::Read::read_exact(holder.stdout.as_mut().unwrap(), &mut ready).unwrap();

        let holders = port_holders(port);
        assert_eq!(holders.len(), 1);
        assert_eq!(holders[0].pid, holder.id());
        // A framework build of Python on macOS runs as `Python`.
        assert!(holders[0].name.to_lowercase().starts_with("python"));
        assert_eq!(force_quit_port_holders(port), Ok(()));
        assert!(!holder.wait().unwrap().success());
    }
}
