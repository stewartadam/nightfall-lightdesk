// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Rigs that have been read and wait to be previewed, imported or discarded.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use bevy_ecs::prelude::*;
use nightfall_engine::prelude::DataRevision;
use uuid::Uuid;

use crate::preview::{RigImportOptions, RigImportPreview};
use crate::rig::RigFile;

/// Most rigs kept at once; reading another drops the oldest.
pub const MAX_SESSIONS: usize = 4;

/// Rigs read by the upload route, shared between the HTTP server and the engine.
///
/// Each rig is kept under a session ID until the client discards it, so a large file is
/// read once however often the preview changes. Only the last [`MAX_SESSIONS`] are kept,
/// so a client that never discards cannot fill the disk with extracted fixture types.
#[derive(Resource, Clone, Default)]
pub struct RigImportSessions(Arc<Mutex<Sessions>>);

/// Rigs by session, with the order they arrived in.
#[derive(Default)]
struct Sessions {
    /// Session IDs, oldest first.
    order: VecDeque<Uuid>,
    /// Rigs by session ID.
    rigs: HashMap<Uuid, Arc<RigFile>>,
    /// The latest plan previewed for each session, by session ID.
    staged: HashMap<Uuid, StagedImport>,
}

/// An import plan a preview showed, waiting to be committed exactly as shown.
#[derive(Debug, Clone)]
pub struct StagedImport {
    /// Session whose rig the plan imports.
    pub session: Uuid,
    /// Options the plan was made with.
    pub options: RigImportOptions,
    /// What the preview showed, carrying the plan ID.
    pub preview: RigImportPreview,
    /// Provider history at preview time, including changes invisible in the preview.
    pub(crate) revisions: ShowRevisions,
}

/// Positions in the change journals of the providers an import writes to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShowRevisions {
    pub(crate) fixtures: DataRevision,
    pub(crate) groups: DataRevision,
    pub(crate) scenery: DataRevision,
}

impl RigImportSessions {
    /// Keeps a rig under a new session ID and returns the ID.
    pub fn insert(&self, rig: RigFile) -> Uuid {
        let session = Uuid::new_v4();
        let mut sessions = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        sessions.order.push_back(session);
        sessions.rigs.insert(session, Arc::new(rig));
        while sessions.order.len() > MAX_SESSIONS {
            if let Some(oldest) = sessions.order.pop_front() {
                sessions.rigs.remove(&oldest);
                sessions.staged.remove(&oldest);
            }
        }
        session
    }

    /// Returns the rig kept under `session`.
    pub fn get(&self, session: Uuid) -> Option<Arc<RigFile>> {
        let sessions = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        sessions.rigs.get(&session).cloned()
    }

    /// Drops the rig kept under `session`, returning whether there was one.
    pub fn remove(&self, session: Uuid) -> bool {
        let mut sessions = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        sessions.order.retain(|candidate| *candidate != session);
        sessions.staged.remove(&session);
        sessions.rigs.remove(&session).is_some()
    }

    /// Keeps `preview` as the session's plan under a new plan ID, replacing any earlier plan,
    /// and returns the preview carrying that ID. Returns `None` when the session is gone.
    pub(crate) fn stage(
        &self,
        session: Uuid,
        options: RigImportOptions,
        mut preview: RigImportPreview,
        revisions: ShowRevisions,
    ) -> Option<RigImportPreview> {
        let mut sessions = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !sessions.rigs.contains_key(&session) {
            return None;
        }
        preview.plan = Uuid::new_v4();
        sessions.staged.insert(
            session,
            StagedImport {
                session,
                options,
                preview: preview.clone(),
                revisions,
            },
        );
        Some(preview)
    }

    /// Invalidates the previous plan when a new preview could not be built.
    pub(crate) fn unstage(&self, session: Uuid) {
        let mut sessions = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        sessions.staged.remove(&session);
    }

    /// Returns the plan staged under `plan` with its rig, or `None` when the plan is unknown
    /// or a later preview of its session replaced it.
    pub fn staged(&self, plan: Uuid) -> Option<(StagedImport, Arc<RigFile>)> {
        let sessions = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let staged = sessions
            .staged
            .values()
            .find(|staged| staged.preview.plan == plan)?
            .clone();
        let rig = sessions.rigs.get(&staged.session)?.clone();
        Some((staged, rig))
    }
}
