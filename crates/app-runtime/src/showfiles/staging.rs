// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Select the incoming show's storage without changing the active show's mount.

use std::path::{Path, PathBuf};

use nightfall_show_assets::prelude::*;
use nightfall_showfile_storage::PreparedDraft;

use super::{ShowfileSnapshot, assets::remove_unreferenced_assets, paths::*};

/// A prepared draft and the namespace to publish when the show opens.
pub(crate) struct CandidateStorage {
    pub(crate) failover: bool,
    action: DraftAction,
}

/// A resumed draft keeps its undo-only files until the previous world retires.
enum DraftAction {
    Resume {
        target: PathBuf,
        snapshot: Box<ShowfileSnapshot>,
    },
    Install(PreparedDraft),
}

impl CandidateStorage {
    /// Resolve the destination without switching the running show's namespace.
    pub(super) fn destination(
        source: &Path,
        name: Option<&str>,
    ) -> Result<(PathBuf, bool), String> {
        if let Some(root) = nightfall::failover_data_dir().filter(|root| source.starts_with(root)) {
            Ok((showfile_draft_dir_path_in_root(&root, name)?, true))
        } else {
            Ok((library_showfile_draft_dir_path(name)?, false))
        }
    }

    /// Defer pruning until the show has passed validation.
    pub(super) fn resume(target: PathBuf, failover: bool, snapshot: &ShowfileSnapshot) -> Self {
        Self {
            failover,
            action: DraftAction::Resume {
                target,
                snapshot: Box::new(snapshot.clone()),
            },
        }
    }

    /// Keep the checkout private until the orchestrator accepts the world.
    pub(super) fn prepared(draft: PreparedDraft, failover: bool) -> Self {
        Self {
            failover,
            action: DraftAction::Install(draft),
        }
    }

    /// Read the candidate's assets during fixture scanning.
    #[cfg(feature = "fixture-library")]
    pub(super) fn assets(&self) -> ShowAssets {
        match &self.action {
            DraftAction::Resume { target, .. } => ShowAssets::at(target),
            DraftAction::Install(draft) => {
                ShowAssets::preparing(&draft.folder(), draft.store_root())
            }
        }
    }

    /// Publish the selected namespace and draft together after installation succeeds.
    pub(crate) fn install(self) -> Result<PathBuf, String> {
        let target = match &self.action {
            DraftAction::Resume { target, .. } => target.clone(),
            DraftAction::Install(draft) => draft_dir_in_show(draft.show()),
        };
        nightfall::install_show_mount(Some(target.clone()), self.failover, || match self.action {
            DraftAction::Install(draft) => {
                if draft.creates_show() && !self.failover {
                    validate_new_showfile_name(Some(&showfile_name_from_dir(draft.show())?))?;
                }
                draft
                    .commit()
                    .map_err(|error| format!("Cannot install show: {error}"))
            }
            DraftAction::Resume { snapshot, .. } => {
                if let Err(error) = remove_unreferenced_assets(&snapshot, &ShowAssets::at(&target))
                {
                    tracing::warn!(
                        "Opened the draft with unused assets because cleanup failed: {error}"
                    );
                }
                Ok(())
            }
        })?;
        Ok(target)
    }
}
