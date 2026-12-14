// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The dashboard's HTTP API, shared by the dashboard page, the `wt service`
//! alias, and (in process) the MCP tools.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Path as RoutePath, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};

use crate::command;
use crate::dashboard::{Action, Dashboard, path_from_id};
use crate::env_file;
use crate::request_guard::{self, RequestGuard};
use crate::services::{self, Service};
use crate::worktree_ops;

/// Query parameters, by name.
type Params = Query<HashMap<String, String>>;

/// Builds the API router; `mcp` is mounted at `/mcp` behind the same request guard.
pub fn router(dashboard: Arc<Dashboard>, guard: RequestGuard, mcp: Router) -> Router {
    Router::new()
        .route("/", get(api_info))
        .route(
            "/health",
            get(|| async { json_ok(StatusCode::OK, &json!({ "ok": true })) }),
        )
        .route("/api/worktrees", get(list_worktrees).post(create_worktree))
        .route("/api/events", get(events))
        .route("/api/worktrees/{id}/{action}", post(worktree_action))
        .with_state(dashboard)
        .merge(mcp)
        .fallback(|| async { text(StatusCode::NOT_FOUND, "Not found") })
        .layer(axum::middleware::from_fn_with_state(
            guard,
            request_guard::enforce,
        ))
}

/// A plain-text response.
fn text(status: StatusCode, body: impl Into<String>) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        body.into(),
    )
        .into_response()
}

/// A JSON response the browser must not cache.
fn json_ok(status: StatusCode, body: &impl serde::Serialize) -> Response {
    let encoded = serde_json::to_string(body).unwrap_or_else(|_| "null".into());
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        encoded,
    )
        .into_response()
}

/// Describes the API and suggests the dashboard page URL, served by the web
/// UI of the checkout running the dashboard.
async fn api_info(State(dashboard): State<Arc<Dashboard>>) -> Response {
    let env = env_file::read(&dashboard.config.root).await;
    let ui_port = Service::Ui.port_from_env(&env.values).unwrap_or(3031);
    let config = &dashboard.config;
    text(
        StatusCode::OK,
        format!(
            "nightfall worktree dashboard API\nAPI base: http://{}:{}/api\nMCP endpoint: http://{}:{}/mcp\nSuggested UI (via Vite): http://localhost:{ui_port}/worktree-dashboard.html",
            config.host, config.port, config.host, config.port,
        ),
    )
}

/// Returns the snapshot of every worktree.
async fn list_worktrees(State(dashboard): State<Arc<Dashboard>>) -> Response {
    match dashboard.snapshot().await {
        Ok(snapshot) => json_ok(StatusCode::OK, &snapshot),
        Err(error) => text(StatusCode::INTERNAL_SERVER_ERROR, error),
    }
}

/// Streams snapshots to the page as Server-Sent Events.
async fn events(State(dashboard): State<Arc<Dashboard>>) -> impl IntoResponse {
    dashboard.stream.subscribe()
}

/// Creates a worktree for the `branch` query parameter.
async fn create_worktree(
    State(dashboard): State<Arc<Dashboard>>,
    Query(params): Params,
) -> Response {
    let branch = params.get("branch").map_or("", String::as_str);
    let created = worktree_ops::create(&command::System, &dashboard.config.root, branch).await;
    dashboard.invalidate_worktree_list().await;
    dashboard.stream.notify();
    let status = match (created.ok, created.reason) {
        (true, _) => StatusCode::OK,
        (false, Some("invalid")) => StatusCode::BAD_REQUEST,
        (false, _) => StatusCode::CONFLICT,
    };
    json_ok(status, &created)
}

/// Dispatches the per-worktree POST routes.
async fn worktree_action(
    State(dashboard): State<Arc<Dashboard>>,
    RoutePath((id, action)): RoutePath<(String, String)>,
    Query(params): Params,
) -> Response {
    let response = match path_from_id(&id) {
        Some(path) => match handle_worktree_action(&dashboard, path, &action, &params).await {
            Ok(response) | Err(response) => response,
        },
        None => text(StatusCode::NOT_FOUND, "Unknown worktree id"),
    };
    dashboard.stream.notify();
    response
}

/// Runs one per-worktree action, answering 404 for paths Git no longer lists.
async fn handle_worktree_action(
    dashboard: &Dashboard,
    path: PathBuf,
    action: &str,
    params: &HashMap<String, String>,
) -> Result<Response, Response> {
    let internal = |error: String| text(StatusCode::INTERNAL_SERVER_ERROR, error);
    let worktree = dashboard
        .find(&path)
        .await
        .map_err(internal)?
        .ok_or_else(|| text(StatusCode::NOT_FOUND, "Unknown worktree id"))?;
    let flag = |name: &str| {
        params
            .get(name)
            .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"))
    };

    if let Some(lifecycle) = Action::parse(action) {
        let target = params.get("service").map_or("both", String::as_str);
        let Some(services) = services::resolve_target(target) else {
            return Err(text(
                StatusCode::BAD_REQUEST,
                format!(
                    "service must be one of: {}",
                    services::target_names().join(", ")
                ),
            ));
        };
        if lifecycle != Action::Stop && !worktree.env_exists {
            return Err(text(
                StatusCode::BAD_REQUEST,
                "Worktree is missing .env; run wt hook pre-start setup-env in that worktree before managing services",
            ));
        }
        let results = dashboard
            .run_action(&path, lifecycle, &services, flag("sample-data"))
            .await;
        let failure = results
            .iter()
            .find(|result| !result.ok)
            .map(|result| result.message.clone());
        let mut body = json!({ "ok": failure.is_none(), "action": lifecycle.name(), "service": target, "result": results });
        let status = match failure {
            Some(error) => {
                body["error"] = Value::String(error);
                StatusCode::BAD_REQUEST
            }
            None => StatusCode::OK,
        };
        return Ok(json_ok(status, &body));
    }

    match action {
        "open-editor" => {
            worktree_ops::open_in_editor(&dashboard.config.root, &path).map_err(internal)?;
            let message = format!("opened editor for {}", path.display());
            Ok(json_ok(
                StatusCode::OK,
                &json!({ "ok": true, "action": action, "result": { "ok": true, "message": message } }),
            ))
        }
        "open-log" => {
            let name = params.get("service").map_or("backend", String::as_str);
            let Some(service) = name
                .parse::<Service>()
                .ok()
                .filter(|service| service.has_log())
            else {
                let names: Vec<_> = Service::ALL
                    .iter()
                    .filter(|service| service.has_log())
                    .map(|service| service.name())
                    .collect();
                return Err(text(
                    StatusCode::BAD_REQUEST,
                    format!("service must be one of: {}", names.join(", ")),
                ));
            };
            let log_path = dashboard
                .supervisor
                .state(&path, service)
                .log_path
                .ok_or_else(|| internal(format!("No {service} log file is available yet")))?;
            if !log_path.exists() {
                return Err(internal(format!(
                    "{service} log file not found: {}",
                    log_path.display()
                )));
            }
            worktree_ops::open_in_editor(&dashboard.config.root, &log_path).map_err(internal)?;
            let message = format!("opened {service} log for {}", path.display());
            Ok(json_ok(
                StatusCode::OK,
                &json!({ "ok": true, "action": action, "service": name, "result": { "ok": true, "message": message } }),
            ))
        }
        "reseed-data-dir" => {
            let output = worktree_ops::reseed_data_dir(&dashboard.config.root, &path)
                .await
                .map_err(internal)?;
            let result = json!({ "ok": true, "message": "ran wt hook post-start copy-data-dir", "output": output });
            Ok(json_ok(
                StatusCode::OK,
                &json!({ "ok": true, "action": action, "result": result }),
            ))
        }
        "remove" => {
            if !worktree.can_remove {
                return Err(text(
                    StatusCode::BAD_REQUEST,
                    "The primary worktree and the checkout running the dashboard can't be removed",
                ));
            }
            let removed = worktree_ops::remove(
                &command::System,
                &dashboard.config.root,
                &path,
                worktree.branch.as_deref(),
                flag("force"),
            )
            .await;
            dashboard.invalidate_worktree_list().await;
            // A failed removal can still have deleted the worktree before erroring.
            if removed.ok || matches!(dashboard.find(&path).await, Ok(None)) {
                dashboard.supervisor.forget(&path);
            }
            let status = if removed.ok {
                StatusCode::OK
            } else {
                StatusCode::CONFLICT
            };
            let mut body = serde_json::to_value(&removed).unwrap_or_default();
            body["action"] = json!("remove");
            Ok(json_ok(status, &body))
        }
        _ => Err(text(StatusCode::NOT_FOUND, "Not found")),
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::dashboard::Config;
    use crate::mcp;

    /// Serves the API and MCP routes, guarded as in `main`, on an ephemeral
    /// loopback port in an empty directory, returning the port.
    async fn serve(scratch: &std::path::Path) -> u16 {
        let dashboard = Dashboard::new(Config {
            root: scratch.to_path_buf(),
            host: "127.0.0.1".into(),
            port: 0,
            log_dir: scratch.join("logs"),
        })
        .unwrap();
        let guard = RequestGuard::new("127.0.0.1", "https://dash.example.test");
        let app = router(
            Arc::clone(&dashboard),
            guard,
            mcp::router(Arc::clone(&dashboard)),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await });
        port
    }

    /// Sends a bodyless POST with exact headers, which HTTP clients normally
    /// fill in themselves, and returns the status code and body.
    async fn post(port: u16, path: &str, headers: &[(&str, String)]) -> (u16, String) {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let mut request = format!("POST {path} HTTP/1.1\r\n");
        if !headers.iter().any(|(name, _)| *name == "Host") {
            request.push_str(&format!("Host: 127.0.0.1:{port}\r\n"));
        }
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("Content-Length: 0\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        let status = response
            .split(' ')
            .nth(1)
            .and_then(|code| code.parse().ok())
            .unwrap();
        let body = response
            .split_once("\r\n\r\n")
            .map(|(_, body)| body.to_owned())
            .unwrap_or_default();
        (status, body)
    }

    /// Checks that a cross-origin or rebound POST is answered 403 before it
    /// reaches a route, for both the API and the MCP endpoint, while allowed
    /// requests are routed.
    #[tokio::test]
    async fn refuses_cross_origin_and_rebound_posts() {
        let scratch = std::env::temp_dir().join(format!(
            "nightfall-dashboard-guard-{}-{}",
            std::process::id(),
            jiff::Timestamp::now().as_nanosecond()
        ));
        std::fs::create_dir_all(&scratch).unwrap();
        let port = serve(&scratch).await;

        for path in ["/api/worktrees?branch=pwned", "/mcp"] {
            let (status, body) =
                post(port, path, &[("Origin", "https://evil.example.com".into())]).await;
            assert_eq!(status, 403, "{path}");
            assert!(body.contains("Origin not allowed"), "{path}: {body}");

            let (status, body) =
                post(port, path, &[("Host", format!("evil.example.com:{port}"))]).await;
            assert_eq!(status, 403, "{path}");
            assert!(body.contains("Host not allowed"), "{path}: {body}");
        }

        // Allowed requests are routed: an unknown path answers 404, not 403.
        for origin in [
            None,
            Some(format!("http://localhost:{}", port + 1)),
            Some("https://dash.example.test".to_owned()),
        ] {
            let headers: Vec<_> = origin
                .iter()
                .map(|origin| ("Origin", origin.clone()))
                .collect();
            let (status, _) = post(port, "/not-a-route", &headers).await;
            assert_eq!(status, 404, "{origin:?}");
        }
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
