// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Select the incoming show's storage without changing the active show's mount.

use std::path::PathBuf;

use nightfall_show_assets::prelude::*;
use nightfall_showfile_storage::PreparedDraft;

use super::{ShowfileSnapshot, assets::remove_unreferenced_assets, paths::*};

/// The draft to mount if the world becomes active. Dropping it leaves the current mount intact.
pub(crate) struct PendingDraftMount {
    pub(crate) failover: bool,
    action: DraftAction,
}

/// Resuming reuses a draft in place. Creating a show or opening a save installs a private copy.
enum DraftAction {
    Resume {
        target: PathBuf,
        snapshot: Box<ShowfileSnapshot>,
    },
    Install(PreparedDraft),
}

impl PendingDraftMount {
    /// Keep files that undo might still need until the load succeeds.
    pub(super) fn resume(target: PathBuf, failover: bool, snapshot: &ShowfileSnapshot) -> Self {
        Self {
            failover,
            action: DraftAction::Resume {
                target,
                snapshot: Box::new(snapshot.clone()),
            },
        }
    }

    /// Take ownership of a new or replacement draft until the host mounts it.
    pub(super) fn from_staged_draft(draft: PreparedDraft, failover: bool) -> Self {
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
                ShowAssets::preparing(&draft.staging_dir(), draft.asset_store_root())
            }
        }
    }

    /// Return the permanent draft path, even while a replacement lives in a temporary folder.
    pub(super) fn draft_dir(&self) -> PathBuf {
        match &self.action {
            DraftAction::Resume { target, .. } => target.clone(),
            DraftAction::Install(draft) => draft_dir_in_show(draft.show_dir()),
        }
    }

    /// Install the staged files or prune a resumed draft, then switch the active directory
    /// and failover setting together. Cleanup errors leave extra files in the resumed draft.
    pub(crate) fn mount(self) -> Result<PathBuf, String> {
        let target = self.draft_dir();
        nightfall::install_show_mount(Some(target.clone()), self.failover, || match self.action {
            DraftAction::Install(draft) => {
                if draft.creates_show() && !self.failover {
                    validate_new_showfile_name(Some(&showfile_name_from_dir(draft.show_dir())?))?;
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
