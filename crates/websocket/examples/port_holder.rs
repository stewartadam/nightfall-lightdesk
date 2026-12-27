// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Holds the backend port like another copy of Nightfall or another program would, to see how the
//! desktop app reacts when it starts on a taken port.
//!
//! Run it without arguments to list the cases.

use std::{
    env,
    net::{IpAddr, Ipv4Addr},
    process,
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use nightfall_config::RuntimeConfigLoader;
use nightfall_engine::prelude::DISCRIMINATOR_NON_DROPPABLE;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::{accept_async, tungstenite::Message};
use uuid::Uuid;

/// The showfile that the engine stand-ins say they have open.
const SHOWFILE: &str = "Friday night";
/// How long [`Case::QuitsSlowly`] keeps the port after it agrees to quit.
const SLOW_QUIT: Duration = Duration::from_secs(5);

/// How the program on the port behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    QuitsSlowly,
    RefusesToQuit,
    IgnoresQuit,
    HangsWhileQuitting,
    Silent,
    WebServer,
    OtherWebSocket,
}

impl Case {
    /// Every case with its command-line name and what it stands for.
    const ALL: [(&'static str, Self, &'static str); 7] = [
        (
            "quits-slowly",
            Self::QuitsSlowly,
            "Nightfall that agrees to quit and closes 5 seconds later",
        ),
        (
            "refuses-to-quit",
            Self::RefusesToQuit,
            "Nightfall that can't save its draft, so it keeps running",
        ),
        (
            "ignores-quit",
            Self::IgnoresQuit,
            "Nightfall whose engine hangs, so it never answers the quit command",
        ),
        (
            "hangs-while-quitting",
            Self::HangsWhileQuitting,
            "Nightfall that agrees to quit but never closes",
        ),
        (
            "silent",
            Self::Silent,
            "Program that accepts connections and never answers, like a frozen Nightfall",
        ),
        (
            "web-server",
            Self::WebServer,
            "Other program that serves web pages",
        ),
        (
            "other-websocket",
            Self::OtherWebSocket,
            "Other program that accepts WebSocket connections",
        ),
    ];

    /// Finds the case with the command-line name `name`.
    fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find_map(|(candidate, case, _)| (*candidate == name).then_some(*case))
    }
}

/// Holds the requested port and handles every connection as the chosen case does.
#[tokio::main]
async fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let (case, port, address) = parse_args(&args).unwrap_or_else(|| print_usage_and_exit());
    let listener = TcpListener::bind((address, port))
        .await
        .unwrap_or_else(|error| {
            eprintln!("Can't hold {address} port {port}: {error}");
            process::exit(1);
        });
    println!("Holding {address} port {port} as {case:?}. Press Ctrl+C to release it.");
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(serve(case, stream));
            }
            Err(error) => eprintln!("Can't accept a connection: {error}"),
        }
    }
}

/// Reads `<case> [port] [address]`. The port defaults to the one Nightfall would use
/// from here, and the address to the loopback address.
fn parse_args(args: &[String]) -> Option<(Case, u16, IpAddr)> {
    let case = Case::parse(args.first()?)?;
    let port = match args.get(1) {
        Some(port) => port.parse().ok()?,
        None => RuntimeConfigLoader::new().load().ok()?.server_port,
    };
    let address = match args.get(2) {
        Some(address) => address.parse().ok()?,
        None => Ipv4Addr::LOCALHOST.into(),
    };
    Some((case, port, address))
}

/// Lists the cases and exits with a usage error.
fn print_usage_and_exit() -> ! {
    eprintln!("Usage: port_holder <case> [port] [address]\n\nCases:");
    for (name, _, description) in Case::ALL {
        eprintln!("  {name:<22}{description}");
    }
    eprintln!(
        "\nThe port defaults to NIGHTFALL_PORT, also from .env. Use the address 0.0.0.0 to hold the port\non every network interface."
    );
    process::exit(2);
}

/// Handles one connection as `case` does, and keeps it open until the client leaves.
async fn serve(case: Case, mut stream: TcpStream) {
    match case {
        Case::Silent => {
            println!("Connected; staying silent");
            let _ = tokio::io::copy(&mut stream, &mut tokio::io::sink()).await;
        }
        Case::WebServer => {
            let _ = stream.read(&mut [0; 4096]).await;
            let _ = stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nHello\n",
                )
                .await;
            println!("Answered a web request");
        }
        Case::OtherWebSocket => serve_websocket(case, stream, Message::text("Hello")).await,
        _ => {
            let greeting = json!({ "type": "ServerVersion", "data": env!("CARGO_PKG_VERSION") });
            serve_websocket(case, stream, encode(&greeting)).await;
        }
    }
}

/// Greets a WebSocket client with `greeting`, then prints what it sends and answers quit commands.
async fn serve_websocket(case: Case, stream: TcpStream, greeting: Message) {
    let Ok(mut socket) = accept_async(stream).await else {
        return;
    };
    if socket.send(greeting).await.is_err() {
        return;
    }
    while let Some(Ok(message)) = socket.next().await {
        let Message::Text(text) = message else {
            continue;
        };
        println!("Received {text}");
        let command: Value = serde_json::from_str(&text).unwrap_or_default();
        if command["command"]["type"] == "ResyncState" {
            println!("Naming the open showfile, {SHOWFILE}");
            let _ = socket.send(showfile_notice()).await;
            let _ = socket
                .send(encode(&json!({ "type": "ResyncComplete" })))
                .await;
            continue;
        }
        if command["command"]["type"] != "Quit" {
            continue;
        }
        let outcome = match case {
            Case::QuitsSlowly | Case::HangsWhileQuitting => json!({ "type": "Succeeded" }),
            Case::RefusesToQuit => json!({
                "type": "Failed",
                "data": {
                    "code": "app.quit_draft_failed",
                    "message": "Failed to preserve showfile draft before quit: No space left on device",
                },
            }),
            _ => {
                println!("Ignoring the quit command");
                continue;
            }
        };
        println!("Answering {outcome}");
        // Engines write the ID without hyphens.
        let id = command["command_id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
            .unwrap_or_default()
            .simple()
            .to_string();
        let result = json!({
            "type": "CommandResult",
            "data": { "command_id": id, "outcome": outcome },
        });
        let _ = socket.send(encode(&result)).await;
        if case == Case::QuitsSlowly {
            tokio::time::sleep(SLOW_QUIT).await;
            println!("Closing");
            process::exit(0);
        }
    }
}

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
    let mut bytes = vec![DISCRIMINATOR_NON_DROPPABLE];
    bytes.extend(minicbor_serde::to_vec(&notice).unwrap());
    Message::Binary(bytes.into())
}

/// Encodes `message` the way an engine sends it.
fn encode(message: &Value) -> Message {
    let mut bytes = vec![DISCRIMINATOR_NON_DROPPABLE];
    bytes.extend(minicbor_serde::to_vec(message).expect("JSON values encode as CBOR"));
    Message::Binary(bytes.into())
}
