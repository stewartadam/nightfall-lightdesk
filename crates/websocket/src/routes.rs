// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! HTTP route registry for plugin-owned endpoint registration.
//!
//! This module provides a registry-based architecture where domain plugins
//! can register their own HTTP routes without the websocket crate needing
//! to depend on them directly.
//!
//! # Architecture
//!
//! Plugins register routes during their `build()` phase using the
//! `HttpRouteRegistry` resource. When the Axum server starts, it consumes
//! all registered routes and builds the final router.
//!
//! # Usage
//!
//! ```ignore
//! impl Plugin for MyPlugin {
//!     fn build(&self, app: &mut App) {
//!         app.world_mut()
//!             .resource_mut::<HttpRouteRegistry>()
//!             .register_api("/items/{id}", get(my_handler));
//!     }
//! }
//! ```

use axum::Router;
use bevy_ecs::prelude::*;

use crate::websocket::AxumAppState;

/// Shared major version for engine HTTP routes, independent of the socket and peer protocol.
pub const API_BASE: &str = "/api/v1";

/// Join a feature-owned absolute path to the engine API base.
pub fn api_path(path: &str) -> String {
    assert!(path.starts_with('/'));
    format!("{API_BASE}{path}")
}

/// Registry for feature-owned HTTP routes.
///
/// Plugins register their routes at app startup. When the websocket server
/// starts, it consumes all registered routes and merges them into the main
/// router.
///
/// Use stateless handlers unless the operation needs the engine command channel.
///
/// # Self-Registration
///
/// Each plugin registers its own routes in its `build()` method:
///
/// ```ignore
/// impl Plugin for MyPlugin {
///     fn build(&self, app: &mut App) {
///         app.world_mut()
///             .resource_mut::<HttpRouteRegistry>()
///             .register_api("/items/{id}", get(my_handler));
///     }
/// }
/// ```
#[derive(Resource, Default)]
pub struct HttpRouteRegistry {
    router: Router,
    stateful_router: Router<AxumAppState>,
}

impl HttpRouteRegistry {
    /// Register a feature path under the current HTTP contract.
    pub fn register_api(&mut self, path: &str, handler: axum::routing::MethodRouter) {
        self.mount(&api_path(path), handler);
    }

    /// Mount a separate protocol such as MCP without introducing unversioned engine routes.
    pub fn register(&mut self, path: &str, handler: axum::routing::MethodRouter) {
        assert!(
            path != "/api" && !path.starts_with("/api/"),
            "Use register_api for engine routes"
        );
        self.mount(path, handler);
    }

    /// Add a stateless route to this world's router.
    fn mount(&mut self, path: &str, handler: axum::routing::MethodRouter) {
        tracing::debug!(%path, "Registering HTTP route");
        self.router = std::mem::take(&mut self.router).route(path, handler);
    }

    /// Register a versioned operation that needs the engine command channel.
    pub fn register_stateful_api(
        &mut self,
        path: &str,
        handler: axum::routing::MethodRouter<AxumAppState>,
    ) {
        let path = api_path(path);
        tracing::debug!(%path, "Registering stateful HTTP route");
        self.stateful_router = std::mem::take(&mut self.stateful_router).route(&path, handler);
    }

    /// Create a new empty registry.
    pub fn new() -> Self {
        Self {
            router: Router::new(),
            stateful_router: Router::new(),
        }
    }

    /// Take the built router, consuming the routes from the registry.
    ///
    /// This is called when building the Axum router. After calling this,
    /// the registry will be empty.
    pub fn take_router(&mut self) -> Router {
        std::mem::take(&mut self.router)
    }

    /// Take the built stateful router, consuming the stateful routes from the registry.
    pub fn take_stateful_router(&mut self) -> Router<AxumAppState> {
        std::mem::take(&mut self.stateful_router)
    }

    /// Check if any routes are registered.
    pub fn is_empty(&self) -> bool {
        // Router doesn't expose a way to check this directly,
        // so we track it implicitly by the default state
        false // Conservative - assume routes may be registered
    }
}
