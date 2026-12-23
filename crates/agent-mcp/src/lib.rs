// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! MCP server that lets AI agents drive the desk.
//!
//! The server is an `/mcp` route on the backend's HTTP server. Agents connect with a token the
//! user creates under External control, and a token is either read-only or may also change the show.
//! Agents work on the live show through the same command ingress, undo and shared programmer
//! as every other client.

use bevy_app::{App, Plugin};
use nightfall_websocket::prelude::HttpRouteRegistry;

mod access;
mod bridge;
mod lists;
mod mapping_batch;
mod mappings;
mod programming;
mod reads;
mod rig;
mod server;

pub use access::{
    AgentAccessCommand, AgentAccessSettings, AgentAccessState, AgentToken, AgentTokenCreated,
    AgentTokenInfo,
};

/// Path agents connect to on the backend's HTTP server.
pub const ENDPOINT_PATH: &str = "/mcp";

/// Serves the agent MCP endpoint and manages agent access.
pub struct AgentMcpPlugin;

impl Plugin for AgentMcpPlugin {
    /// Loads saved agent access, registers its command and client feed, and connects the
    /// endpoint to the engine.
    ///
    /// Runs after the engine's client bridge is built and before the HTTP server takes the
    /// registered routes at startup.
    fn build(&self, app: &mut App) {
        access::build(app, ENDPOINT_PATH);
        mapping_batch::build(app);
        let bridge = bridge::build(app);
        let access = app.world().resource::<access::SharedAgentAccess>().clone();
        app.world_mut()
            .resource_mut::<HttpRouteRegistry>()
            .register(ENDPOINT_PATH, server::route(bridge, access));
    }
}
