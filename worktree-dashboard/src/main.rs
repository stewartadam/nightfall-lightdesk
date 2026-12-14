// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The nightfall worktree dashboard: one process that runs every worktree's
//! dev services, serves the HTTP API the dashboard page and `wt service` use,
//! and serves the MCP server agents use at `/mcp`.

mod api;
mod command;
mod dashboard;
mod env_file;
mod git;
mod mcp;
mod metadata_watch;
mod ports;
mod request_guard;
mod services;
mod state_stream;
mod status;
mod supervisor;
mod worktree_ops;

use std::sync::Arc;
use std::time::Duration;

use tracing_subscriber::EnvFilter;

use crate::dashboard::{Config, Dashboard};
use crate::request_guard::RequestGuard;

/// Formats the current time like JavaScript's `toISOString`, with milliseconds in UTC.
pub fn timestamp() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// Reads the dashboard's settings from its environment. It never loads its
/// own `.env`, so it can't hand one checkout's port to another.
fn config_from_env() -> std::io::Result<Config> {
    let env = |name: &str| {
        std::env::var(name)
            .ok()
            .filter(|value| !value.trim().is_empty())
    };
    Ok(Config {
        root: std::env::current_dir()?,
        host: env("NIGHTFALL_WORKTREE_DASHBOARD_HOST").unwrap_or_else(|| "127.0.0.1".into()),
        port: env("NIGHTFALL_WORKTREE_DASHBOARD_PORT")
            .and_then(|port| port.parse().ok())
            .unwrap_or(4780),
        log_dir: std::env::temp_dir().join("nightfall-worktree-dashboard"),
    })
}

/// Resolves on Ctrl+C or SIGTERM, returning the signal's name.
async fn shutdown_signal() -> &'static str {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("SIGTERM handler installs");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => "SIGINT",
            _ = terminate.recv() => "SIGTERM",
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        "SIGINT"
    }
}

/// Starts the dashboard and serves until a shutdown signal, then stops every
/// process it started so none outlive it.
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,rmcp=warn")),
        )
        .init();
    let config = config_from_env()?;
    let guard = RequestGuard::new(
        &config.host,
        &std::env::var("NIGHTFALL_WORKTREE_DASHBOARD_ALLOWED_ORIGINS").unwrap_or_default(),
    );
    let address = format!("{}:{}", config.host, config.port);
    let dashboard = Dashboard::new(config)?;

    if let Err(error) = metadata_watch::start(Arc::clone(&dashboard)).await {
        tracing::warn!(
            "could not watch Git metadata; worktree changes appear on manual refresh: {error}"
        );
    }
    tokio::spawn(Arc::clone(&dashboard.stream).run(Arc::clone(&dashboard)));

    let mcp = mcp::router(Arc::clone(&dashboard));
    let app = api::router(Arc::clone(&dashboard), guard, mcp);
    let listener = tokio::net::TcpListener::bind(&address).await?;
    let url = format!("http://{}", listener.local_addr()?);
    tracing::info!("nightfall worktree dashboard listening on {url}");
    tracing::info!("API endpoint: {url}/api/worktrees, MCP endpoint: {url}/mcp");
    tracing::info!("Start Vite and open /worktree-dashboard.html for the dashboard page.");

    let (stopped_tx, stopped_rx) = tokio::sync::oneshot::channel();
    let supervisor = Arc::clone(&dashboard.supervisor);
    tokio::spawn(async move {
        let signal = shutdown_signal().await;
        tracing::info!("received {signal}, stopping managed processes...");
        supervisor.terminate_all(signal);
        let _ = stopped_tx.send(());
        // Open event streams never end on their own, so don't wait on them for long.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        std::process::exit(0);
    });
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = stopped_rx.await;
        })
        .await?;
    Ok(())
}
