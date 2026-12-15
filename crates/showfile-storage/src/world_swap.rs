// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! World swap requests that showfile commands queue for a host able to rebuild the world.
//!
//! Hosts that rebuild the world per show insert [`PendingWorldSwapRequest`] and drain it after
//! each frame. Hosts without it load shows into the running world instead.

use bevy_ecs::prelude::*;
use uuid::Uuid;

/// One deferred world swap a showfile command requested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingWorldSwap {
    /// Starts a new show, optionally seeded with sample data.
    NewShowfile {
        /// Command that requested the swap.
        correlation_id: Uuid,
        /// Name of the new show, or the default show when absent.
        showfile_name: Option<String>,
        /// Whether the new show starts with sample data.
        include_sample_data: bool,
    },
    /// Loads a stored show folder.
    LoadShowfile {
        /// Command that requested the swap.
        correlation_id: Uuid,
        /// Name the loaded show runs under.
        showfile_name: Option<String>,
        /// Show folder, draft folder or revision to load from.
        source: std::path::PathBuf,
    },
    /// Closes the open show, leaving an empty world that waits for a show like a freshly started
    /// one, so clients return to the welcome screen.
    CloseShowfile {
        /// Command that requested the swap.
        correlation_id: Uuid,
    },
}

impl PendingWorldSwap {
    /// Return the command correlation ID that requested this swap.
    pub fn correlation_id(&self) -> Uuid {
        match self {
            Self::NewShowfile { correlation_id, .. } => *correlation_id,
            Self::LoadShowfile { correlation_id, .. } => *correlation_id,
            Self::CloseShowfile { correlation_id } => *correlation_id,
        }
    }

    /// Return a short description for logs and error messages.
    pub fn description(&self) -> &'static str {
        match self {
            Self::NewShowfile { .. } => "new showfile",
            Self::LoadShowfile { .. } => "showfile load",
            Self::CloseShowfile { .. } => "showfile close",
        }
    }
}

/// Deferred world swap requests produced by in-world systems.
#[derive(Resource, Debug, Clone, Default)]
pub struct PendingWorldSwapRequest {
    requests: Vec<PendingWorldSwap>,
}

impl PendingWorldSwapRequest {
    /// Queue a fresh-showfile world swap request for a command correlation id.
    pub fn request_new_showfile(
        &mut self,
        correlation_id: Uuid,
        showfile_name: Option<&str>,
        include_sample_data: bool,
    ) {
        self.requests.push(PendingWorldSwap::NewShowfile {
            correlation_id,
            showfile_name: showfile_name.map(str::to_string),
            include_sample_data,
        });
    }

    /// Queue a showfile world swap request for a command correlation id.
    pub fn request_load_showfile(
        &mut self,
        correlation_id: Uuid,
        showfile_name: Option<&str>,
        source: std::path::PathBuf,
    ) {
        self.requests.push(PendingWorldSwap::LoadShowfile {
            correlation_id,
            showfile_name: showfile_name.map(str::to_string),
            source,
        });
    }

    /// Queue a world swap that closes the open show for a command correlation id.
    pub fn request_close_showfile(&mut self, correlation_id: Uuid) {
        self.requests
            .push(PendingWorldSwap::CloseShowfile { correlation_id });
    }

    /// Drain queued world swap requests in FIFO order.
    pub fn take_requests(&mut self) -> Vec<PendingWorldSwap> {
        std::mem::take(&mut self.requests)
    }
}
