// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Connects AI agents that only speak MCP over stdio to the desk's MCP endpoint, which speaks
//! Streamable HTTP. `nightfall-cli mcp` runs it.
//!
//! Each JSON-RPC message read from stdin is posted to the endpoint with the agent's token,
//! and every message the desk answers with is written to stdout, one per line. Requests run
//! concurrently, so a cancellation reaches the desk while a long tool call is still waiting.
//! When the desk drops an idle session, the bridge opens a new one by replaying the agent's
//! initialize request. Problems are reported on stderr, since stdout carries the protocol.

use std::sync::Arc;
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
// Leaf crate: mark the cargo-hakari workspace-hack as used so cargo's unused_dependencies lint passes.
use nightfall_workspace_hack as _;
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, RwLock};

/// Header the desk names the MCP session in.
const SESSION_HEADER: &str = "mcp-session-id";

/// Longest the bridge waits to connect to the desk.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Longest one request may take, from sending it to the end of the desk's answer. The
/// desk's longest wait is learn_control's 60 seconds, so this leaves it room while still
/// answering an agent whose connection stalled without closing.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);

/// Environment variable holding the agent token, so it stays out of process listings.
pub const TOKEN_ENV: &str = "NIGHTFALL_AGENT_TOKEN";

/// Returns the usage shown for `<program> mcp --help` and argument errors.
fn usage(program: &str) -> String {
    format!(
        "Usage: {program} mcp [--url <endpoint>] [--token <token>]

Connects an AI agent that runs MCP servers over stdio to the desk.
Create a token under AI agents in the I/O Transports panel, then give it with --token or
the {TOKEN_ENV} environment variable. The endpoint defaults to the desk on this computer."
    )
}

/// Where the bridge connects and how it authenticates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeOptions {
    /// The desk's MCP endpoint.
    pub url: String,
    /// The agent token.
    pub token: String,
}

/// What the bridge's arguments ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeArgs {
    /// Run the bridge.
    Run(BridgeOptions),
    /// Show this usage text and exit.
    Help(String),
}

/// Reads the bridge's arguments, those after `mcp`, falling back to the token environment
/// variable and the local desk's endpoint. Fails with the usage text, naming `program`, when
/// the arguments are wrong.
pub fn parse_args(
    program: &str,
    args: impl IntoIterator<Item = String>,
    env_token: Option<String>,
    server_port: u16,
) -> Result<BridgeArgs, String> {
    let mut url = None;
    let mut token = env_token.filter(|token| !token.is_empty());
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => return Ok(BridgeArgs::Help(usage(program))),
            "--url" => url = Some(args.next().ok_or_else(|| usage(program))?),
            "--token" => token = Some(args.next().ok_or_else(|| usage(program))?),
            _ => return Err(usage(program)),
        }
    }
    Ok(BridgeArgs::Run(BridgeOptions {
        url: url.unwrap_or_else(|| format!("http://localhost:{server_port}/mcp")),
        token: token.ok_or_else(|| format!("No agent token given.\n\n{}", usage(program)))?,
    }))
}

/// Splits a Server-Sent Events body into the JSON-RPC messages its events carry.
///
/// An event's data lines join with newlines; events without data, such as the priming event
/// the desk sends first, carry nothing.
pub fn sse_messages(body: &str) -> Vec<String> {
    let mut messages = Vec::new();
    let mut data: Vec<&str> = Vec::new();
    for line in body.lines().chain(std::iter::once("")) {
        if line.is_empty() {
            let joined = data.join("\n");
            if !joined.trim().is_empty() {
                messages.push(joined);
            }
            data.clear();
        } else if let Some(value) = line.strip_prefix("data:") {
            data.push(value.strip_prefix(' ').unwrap_or(value));
        }
    }
    messages
}

/// Returns a JSON-RPC error answering `request`, or `None` for notifications, which take no
/// answer.
fn error_reply(request: &Value, message: &str) -> Option<String> {
    let id = request.get("id")?;
    Some(
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32000, "message": message },
        })
        .to_string(),
    )
}

/// Writes messages to stdout one per line, in one piece each.
#[derive(Clone)]
struct Output(Arc<Mutex<tokio::io::Stdout>>);

impl Output {
    /// Writes one JSON-RPC message and flushes it, so the agent sees it at once.
    async fn send(&self, message: &str) {
        let compact = serde_json::from_str::<Value>(message)
            .map_or_else(|_| message.replace('\n', " "), |value| value.to_string());
        let mut stdout = self.0.lock().await;
        let written = async {
            stdout.write_all(compact.as_bytes()).await?;
            stdout.write_all(b"\n").await?;
            stdout.flush().await
        };
        if let Err(error) = written.await {
            eprintln!("nightfall mcp: could not write to the agent: {error}");
        }
    }
}

/// What one post to the desk came back with.
enum Posted {
    /// The desk answered; these are the messages for the agent.
    Messages(Vec<String>),
    /// The desk no longer knows the session the post named, given here.
    SessionExpired(String),
    /// The post failed; this explains why.
    Failed(String),
}

/// One bridge between stdio and the desk.
struct Bridge {
    /// HTTP client for the endpoint.
    client: reqwest::Client,
    /// Longest one request may take before the agent gets an error instead.
    request_timeout: Duration,
    /// Endpoint and token.
    options: BridgeOptions,
    /// MCP session the desk opened when the agent initialized.
    session: RwLock<Option<String>>,
    /// The agent's initialize request, replayed to open a new session when the desk drops
    /// an idle one.
    initialize: RwLock<Option<String>>,
    /// Held while a new session opens, so requests that find the old one expired together
    /// open only one new session between them.
    reopening: Mutex<()>,
    /// Where messages for the agent go.
    output: Output,
}

impl Bridge {
    /// Posts one message to the desk and writes what it answers. A request always gets an
    /// answer: the desk's, or an error saying why there is none.
    async fn forward(&self, line: String) {
        let request: Value = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(error) => {
                eprintln!("nightfall mcp: skipped a message that is not JSON: {error}");
                return;
            }
        };
        if request.get("method").and_then(Value::as_str) == Some("initialize") {
            *self.initialize.write().await = Some(line.clone());
        }
        let mut posted = self.post(&line).await;
        if let Posted::SessionExpired(expired) = &posted {
            posted = match self.reopen_session(expired).await {
                Ok(()) => self.post(&line).await,
                Err(error) => Posted::Failed(error),
            };
        }
        let messages = match posted {
            Posted::Messages(messages) => messages,
            Posted::SessionExpired(_) => {
                self.fail(
                    &request,
                    "The desk ended the MCP session. Reconnect the agent.",
                )
                .await;
                return;
            }
            Posted::Failed(error) => {
                self.fail(&request, &error).await;
                return;
            }
        };
        let id = request.get("id");
        let mut answered = id.is_none();
        for message in messages {
            answered |= id.is_some_and(|id| {
                serde_json::from_str::<Value>(&message)
                    .is_ok_and(|message| message.get("id") == Some(id))
            });
            self.output.send(&message).await;
        }
        if !answered {
            self.fail(
                &request,
                "The desk closed the connection before answering. Check that Nightfall is still running.",
            )
            .await;
        }
    }

    /// Posts one message to the desk in the current session and collects the messages it
    /// answers with.
    async fn post(&self, line: &str) -> Posted {
        let session = self.session.read().await.clone();
        self.post_in(line, session).await
    }

    /// Posts one message to the desk in `session`, or outside any session when it is `None`,
    /// and collects the messages it answers with. A session the desk names in its answer
    /// becomes the current one.
    async fn post_in(&self, line: &str, session: Option<String>) -> Posted {
        let mut http = self
            .client
            .post(&self.options.url)
            .header(AUTHORIZATION, format!("Bearer {}", self.options.token))
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .timeout(self.request_timeout)
            .body(line.to_string());
        if let Some(session) = &session {
            http = http.header(SESSION_HEADER, session);
        }
        let response = match http.send().await {
            Ok(response) => response,
            Err(error) if error.is_timeout() => return self.timed_out(),
            Err(error) => {
                return Posted::Failed(format!(
                    "Could not reach the desk at {}: {error}. Check that Nightfall is running and AI agent access is on.",
                    self.options.url
                ));
            }
        };
        let status = response.status();
        if status == StatusCode::NOT_FOUND
            && let Some(session) = session
        {
            return Posted::SessionExpired(session);
        }
        self.remember_session(response.headers()).await;
        let event_stream = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/event-stream"));
        let body = match response.text().await {
            Ok(body) => body,
            Err(error) if error.is_timeout() => return self.timed_out(),
            Err(error) => {
                return Posted::Failed(format!(
                    "The connection to the desk broke before it answered: {error}"
                ));
            }
        };
        if status == StatusCode::ACCEPTED {
            return Posted::Messages(Vec::new());
        }
        if !status.is_success() {
            return match serde_json::from_str::<Value>(&body) {
                Ok(message) if message.get("error").is_some() => Posted::Messages(vec![body]),
                _ if body.trim().is_empty() => {
                    Posted::Failed(format!("The desk refused the request ({status})"))
                }
                _ => Posted::Failed(format!(
                    "The desk refused the request ({status}): {}",
                    body.trim()
                )),
            };
        }
        if event_stream {
            Posted::Messages(sse_messages(&body))
        } else if body.trim().is_empty() {
            Posted::Messages(Vec::new())
        } else {
            Posted::Messages(vec![body])
        }
    }

    /// Explains a request that ran past the request timeout, whether the desk never
    /// answered or its answer stalled partway.
    fn timed_out(&self) -> Posted {
        Posted::Failed(format!(
            "The desk did not finish answering within {} seconds. Check that Nightfall is \
             still running, then try again.",
            self.request_timeout.as_secs_f32()
        ))
    }

    /// Opens a new session after the desk dropped the old one, because it sat idle or the desk
    /// restarted. Replays the agent's initialize request and acknowledges it, without showing
    /// the agent either answer.
    ///
    /// Requests that found `expired` gone at the same time take turns here, and only the
    /// first opens a session; the others find the session already replaced and retry in it.
    /// The old session stays current until the new one opens, so no request is ever posted
    /// without a session.
    async fn reopen_session(&self, expired: &str) -> Result<(), String> {
        let _reopening = self.reopening.lock().await;
        if self.session.read().await.as_deref() != Some(expired) {
            return Ok(());
        }
        let initialize = self
            .initialize
            .read()
            .await
            .clone()
            .ok_or("The desk ended the MCP session. Reconnect the agent.")?;
        match self.post_in(&initialize, None).await {
            Posted::Messages(_) if self.session.read().await.as_deref() != Some(expired) => {}
            Posted::Failed(error) => return Err(error),
            _ => return Err("The desk ended the MCP session. Reconnect the agent.".into()),
        }
        let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        match self.post(&initialized.to_string()).await {
            Posted::Failed(error) => Err(error),
            _ => {
                eprintln!(
                    "nightfall mcp: the desk no longer knew this session, so a new one was opened"
                );
                Ok(())
            }
        }
    }

    /// Keeps the session the desk names, so later messages join it.
    async fn remember_session(&self, headers: &HeaderMap) {
        if let Some(session) = headers
            .get(SESSION_HEADER)
            .and_then(|value| value.to_str().ok())
        {
            *self.session.write().await = Some(session.to_string());
        }
    }

    /// Reports a failure: as an error answer for a request, or on stderr for a notification.
    async fn fail(&self, request: &Value, message: &str) {
        eprintln!("nightfall mcp: {message}");
        if let Some(reply) = error_reply(request, message) {
            self.output.send(&reply).await;
        }
    }

    /// Ends the MCP session on the desk, once the agent closes stdin.
    async fn close(&self) {
        let Some(session) = self.session.read().await.clone() else {
            return;
        };
        let _ = self
            .client
            .delete(&self.options.url)
            .header(AUTHORIZATION, format!("Bearer {}", self.options.token))
            .header(SESSION_HEADER, session)
            .send()
            .await;
    }
}

/// Runs the bridge until the agent closes stdin.
pub async fn run(options: BridgeOptions) -> Result<(), Box<dyn std::error::Error>> {
    let bridge = Arc::new(Bridge {
        client: reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()?,
        request_timeout: REQUEST_TIMEOUT,
        options,
        session: RwLock::new(None),
        initialize: RwLock::new(None),
        reopening: Mutex::new(()),
        output: Output(Arc::new(Mutex::new(tokio::io::stdout()))),
    });
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut calls = tokio::task::JoinSet::new();
    let mut first = true;
    loop {
        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(error) => {
                eprintln!("nightfall mcp: stopped reading from the agent: {error}");
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        while calls.try_join_next().is_some() {}
        if first {
            // The first message is the agent's initialize request. It finishes before
            // anything else is sent, so later messages join the session it opens.
            first = false;
            bridge.forward(line).await;
            continue;
        }
        let bridge = bridge.clone();
        calls.spawn(async move { bridge.forward(line).await });
    }
    while calls.join_next().await.is_some() {}
    bridge.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::http::HeaderMap as AxumHeaders;
    use axum::response::IntoResponse;

    use super::*;

    /// Starts a stub MCP endpoint that has forgotten session `old`: it answers 404 there,
    /// opens session `new` for each initialize (counting them), accepts notifications, and
    /// echoes requests made in session `new`. Returns its URL and the initialize count.
    async fn stub_desk() -> (String, Arc<AtomicUsize>) {
        let initializes = Arc::new(AtomicUsize::new(0));
        let counter = initializes.clone();
        let app = axum::Router::new().route(
            "/mcp",
            axum::routing::post(move |headers: AxumHeaders, body: String| {
                let counter = counter.clone();
                async move {
                    let message: Value = serde_json::from_str(&body).unwrap();
                    let session = headers
                        .get(SESSION_HEADER)
                        .and_then(|value| value.to_str().ok());
                    if message["method"] == "initialize" {
                        assert_eq!(session, None, "initialize must open a fresh session");
                        counter.fetch_add(1, Ordering::SeqCst);
                        // Let concurrent reopens overlap if they aren't serialized.
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        let reply = json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} });
                        return ([(SESSION_HEADER, "new")], reply.to_string()).into_response();
                    }
                    match session {
                        Some("new") if message.get("id").is_none() => {
                            StatusCode::ACCEPTED.into_response()
                        }
                        Some("new") => {
                            json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })
                                .to_string()
                                .into_response()
                        }
                        _ => StatusCode::NOT_FOUND.into_response(),
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, initializes)
    }

    /// Builds a bridge to `url` that is in session `old` and remembers an initialize request.
    fn test_bridge(url: String, request_timeout: Duration) -> Bridge {
        Bridge {
            client: reqwest::Client::new(),
            request_timeout,
            options: BridgeOptions {
                url,
                token: "nf_test".into(),
            },
            session: RwLock::new(Some("old".into())),
            initialize: RwLock::new(Some(
                json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize" }).to_string(),
            )),
            reopening: Mutex::new(()),
            output: Output(Arc::new(Mutex::new(tokio::io::stdout()))),
        }
    }

    /// Verifies that a desk which starts an event stream and then stalls without closing
    /// fails the request once the timeout passes, instead of holding it forever.
    #[tokio::test]
    async fn stalled_answer_times_out() {
        let app = axum::Router::new().route(
            "/mcp",
            axum::routing::post(|| async {
                let first = futures_util::stream::once(async {
                    Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"data: {}\n\n"))
                });
                let body = axum::body::Body::from_stream(futures_util::StreamExt::chain(
                    first,
                    futures_util::stream::pending(),
                ));
                ([(CONTENT_TYPE.as_str(), "text/event-stream")], body).into_response()
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let bridge = test_bridge(url, Duration::from_millis(200));
        let line = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string();
        let posted = tokio::time::timeout(Duration::from_secs(5), bridge.post(&line))
            .await
            .expect("the bridge should give up on its own");
        assert!(
            matches!(&posted, Posted::Failed(message) if message.contains("did not finish answering")),
            "a stalled answer should fail the request"
        );
    }

    /// Verifies that requests finding the session expired at the same time open one new
    /// session between them, and both succeed in it.
    #[tokio::test]
    async fn concurrent_requests_reopen_one_session() {
        let (url, initializes) = stub_desk().await;
        let bridge = test_bridge(url, REQUEST_TIMEOUT);
        /// Posts a request and, when the session expired, reopens it and posts again, as
        /// `forward` does.
        async fn call(bridge: &Bridge, id: u32) -> bool {
            let line = json!({ "jsonrpc": "2.0", "id": id, "method": "tools/list" }).to_string();
            let mut posted = bridge.post(&line).await;
            if let Posted::SessionExpired(expired) = &posted {
                bridge.reopen_session(expired).await.unwrap();
                posted = bridge.post(&line).await;
            }
            matches!(posted, Posted::Messages(messages) if messages.len() == 1)
        }
        let (first, second) = tokio::join!(call(&bridge, 1), call(&bridge, 2));
        assert!(first && second, "both requests should be answered");
        assert_eq!(initializes.load(Ordering::SeqCst), 1);
        assert_eq!(bridge.session.read().await.as_deref(), Some("new"));
    }

    /// Verifies the token comes from the arguments or the environment, the endpoint defaults
    /// to the local desk, help is its own result, and a missing token or unknown argument
    /// fails with the usage.
    #[test]
    fn parses_bridge_arguments() {
        let parse = |args: &[&str], env: Option<&str>| {
            parse_args(
                "nightfall-cli",
                args.iter().map(|arg| arg.to_string()),
                env.map(str::to_string),
                3030,
            )
        };
        assert_eq!(
            parse(&[], Some("nf_env")).unwrap(),
            BridgeArgs::Run(BridgeOptions {
                url: "http://localhost:3030/mcp".into(),
                token: "nf_env".into(),
            })
        );
        assert_eq!(
            parse(
                &["--url", "http://desk:4000/mcp", "--token", "nf_arg"],
                None
            )
            .unwrap(),
            BridgeArgs::Run(BridgeOptions {
                url: "http://desk:4000/mcp".into(),
                token: "nf_arg".into(),
            })
        );
        assert!(parse(&[], None).unwrap_err().contains("No agent token"));
        assert!(matches!(
            parse(&["--help"], None),
            Ok(BridgeArgs::Help(usage)) if usage.starts_with("Usage: nightfall-cli mcp")
        ));
        assert!(parse(&["--token"], None).unwrap_err().starts_with("Usage"));
    }

    /// Verifies messages are taken from event data, skipping events without data and joining
    /// data split over several lines.
    #[test]
    fn reads_messages_from_event_streams() {
        let body = "id: 0\nretry: 3000\ndata:\n\nevent: message\ndata: {\"id\":1}\n\ndata: {\"a\":\ndata: 2}\n";
        assert_eq!(sse_messages(body), ["{\"id\":1}", "{\"a\":\n2}"]);
    }

    /// Verifies failures answer requests with a JSON-RPC error and leave notifications
    /// unanswered.
    #[test]
    fn answers_only_requests_with_errors() {
        let reply = error_reply(&json!({ "id": 7, "method": "tools/list" }), "down").unwrap();
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(reply["id"], 7);
        assert_eq!(reply["error"]["message"], "down");
        assert!(error_reply(&json!({ "method": "notifications/initialized" }), "down").is_none());
    }
}
