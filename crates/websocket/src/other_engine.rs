// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Recognizes another Nightfall engine on this computer and asks it to quit.
//!
//! Both use the messages that every engine since the first beta sends and accepts, so they also
//! work with an older copy.

use std::{net::Ipv4Addr, time::Duration};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};
use uuid::Uuid;

/// How long another program has to introduce itself as an engine.
const GREETING_TIMEOUT: Duration = Duration::from_secs(2);
/// How long an engine has to save its draft and agree to quit.
const QUIT_TIMEOUT: Duration = Duration::from_secs(10);

type EngineSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Returns whether the program on `port` of this computer is a Nightfall engine that responds.
pub async fn is_engine_running(port: u16) -> bool {
    connect(port).await.is_some()
}

/// Asks the Nightfall engine on `port` of this computer to save its draft and quit.
///
/// Returns once it agrees, which is before it releases the port. The error explains to the
/// operator why it keeps running, such as a draft that can't be saved.
pub async fn request_engine_quit(port: u16) -> Result<(), String> {
    let mut socket = connect(port)
        .await
        .ok_or("It isn't responding. You may have to force it to quit.".to_string())?;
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
        .map_err(|error| error.to_string())?;
    timeout(QUIT_TIMEOUT, quit_outcome(&mut socket, command_id))
        .await
        .unwrap_or_else(|_| {
            Err("It didn't respond in time. You may have to force it to quit.".to_string())
        })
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
async fn quit_outcome(socket: &mut EngineSocket, command_id: Uuid) -> Result<(), String> {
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
            return Err(outcome["data"]["message"]
                .as_str()
                .unwrap_or("It refused to quit.")
                .to_string());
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
            Err("disk full".to_string())
        );
    }

    /// Another WebSocket server is not an engine and is never sent the quit command.
    #[tokio::test]
    async fn other_programs_are_not_engines() {
        let port = stand_in(json!({ "type": "Hello" }), None).await;
        assert!(!is_engine_running(port).await);
        assert!(request_engine_quit(port).await.is_err());
    }
}
