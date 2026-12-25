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
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};
use uuid::Uuid;

/// How long another program has to introduce itself as an engine.
const GREETING_TIMEOUT: Duration = Duration::from_secs(2);
/// How long an engine has to save its draft and agree to quit.
const QUIT_TIMEOUT: Duration = Duration::from_secs(10);

type EngineSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Why another Nightfall engine still runs after it was asked to quit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuitRefusal {
    /// It never answered, as a frozen engine does.
    Unresponsive,
    /// It answered that it keeps running, with its reason, such as a draft that can't be saved.
    Refused(String),
}

/// Returns whether the program on `port` of this computer is a Nightfall engine, including one
/// that no longer responds.
pub async fn is_engine_running(port: u16) -> bool {
    connect(port).await.is_some()
        || port_holders(port)
            .iter()
            .any(|(_, name)| name.to_lowercase().starts_with("nightfall"))
}

/// Ends every other program that listens on `port` of this computer without letting it save.
///
/// The error is the system's reason, for the operator.
pub fn force_quit_port_holders(port: u16) -> Result<(), String> {
    let holders = port_holders(port);
    if holders.is_empty() {
        return Err(format!("No program that uses port {port} was found."));
    }
    for (pid, name) in holders {
        tracing::warn!("Force quitting {name} (process {pid}), which uses port {port}");
        kill(pid).map_err(|error| format!("{name} (process {pid}): {error}"))?;
    }
    Ok(())
}

/// Lists the process ID and name of every other program that listens on TCP `port`.
fn port_holders(port: u16) -> Vec<(u32, String)> {
    let own = std::process::id();
    let all = listeners::get_all().unwrap_or_else(|error| {
        tracing::warn!(%error, "Could not list listening programs; treating port {port} as held by an unknown program");
        Default::default()
    });
    let mut holders: Vec<_> = all
        .into_iter()
        .filter(|listener| {
            listener.protocol == Protocol::TCP
                && listener.state == SocketState::Listen
                && listener.socket.port() == port
                && listener.process.pid != own
        })
        .map(|listener| (listener.process.pid, listener.process.name))
        .collect();
    holders.sort();
    holders.dedup();
    holders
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

    /// Starts a stand-in program that greets each connection with `greeting` and answers a quit
    /// command with `outcome`, using the hyphen-free ID of a real engine, or by closing the connection when there is none.
    async fn stand_in(greeting: Value, outcome: Option<Value>) -> u16 {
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

    /// Returns the first message every engine sends.
    fn engine_greeting() -> Value {
        json!({ "type": "ServerVersion", "data": "0.1.0-beta.2" })
    }

    /// An engine agrees to quit by saying so, or by closing the connection while it stops.
    #[tokio::test]
    async fn engine_agrees_to_quit() {
        for outcome in [Some(json!({ "type": "Succeeded" })), None] {
            let port = stand_in(engine_greeting(), outcome).await;
            assert!(is_engine_running(port).await);
            assert_eq!(request_engine_quit(port).await, Ok(()));
        }
    }

    /// An engine that can't save its draft keeps running, and its reason reaches the operator.
    #[tokio::test]
    async fn refused_quit_carries_the_reason() {
        let outcome = json!({ "type": "Failed", "data": { "code": "x", "message": "disk full" } });
        let port = stand_in(engine_greeting(), Some(outcome)).await;
        assert_eq!(
            request_engine_quit(port).await,
            Err(QuitRefusal::Refused("disk full".to_string()))
        );
    }

    /// Another WebSocket server is not an engine and is never sent the quit command.
    #[tokio::test]
    async fn other_programs_are_not_engines() {
        let port = stand_in(json!({ "type": "Hello" }), None).await;
        assert!(!is_engine_running(port).await);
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

        assert_eq!(force_quit_port_holders(port), Ok(()));
        assert!(!holder.wait().unwrap().success());
    }
}
