// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Choose the draft that uploads and autosaves will use if the show opens.

use std::path::PathBuf;

use nightfall_show_assets::prelude::*;
use nightfall_showfile_storage::PreparedDraft;

use super::{ShowfileSnapshot, assets::remove_unreferenced_assets, paths::*};

/// The draft to use once the show opens. Until then the open show keeps its
/// own draft, even when the two shows have the same name.
pub(crate) struct PendingDraftMount {
    pub(crate) failover: bool,
    action: DraftAction,
}

/// Opening a draft reuses its files. Opening a save or a new show replaces the draft.
enum DraftAction {
    Resume {
        target: PathBuf,
        snapshot: Box<ShowfileSnapshot>,
    },
    Install(PreparedDraft),
}

impl PendingDraftMount {
    /// Open the existing draft at `target`. Keep `snapshot` so we can remove unused files
    /// after the show opens. Until then the current show's undo history may need them.
    pub(super) fn resume(target: PathBuf, failover: bool, snapshot: &ShowfileSnapshot) -> Self {
        Self {
            failover,
            action: DraftAction::Resume {
                target,
                snapshot: Box::new(snapshot.clone()),
            },
        }
    }

    /// Keep the new draft in its temporary folder until the show opens.
    pub(super) fn from_staged_draft(draft: PreparedDraft, failover: bool) -> Self {
        Self {
            failover,
            action: DraftAction::Install(draft),
        }
    }

    /// Give the fixture library access to the new show's files before the show opens.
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

    /// Make this draft the one uploads and autosaves use. Replace the old draft
    /// on disk only if we made a new one. When reopening an existing draft,
    /// remove files the show no longer uses. A cleanup failure leaves them in place.
    pub(crate) fn mount(self) -> Result<PathBuf, String> {
        let target = self.draft_dir();
        let uploads = nightfall::pause_asset_uploads();
        match self.action {
            DraftAction::Install(draft) => {
                if draft.creates_show() && !self.failover {
                    validate_new_showfile_name(Some(&showfile_name_from_dir(draft.show_dir())?))?;
                }
                draft
                    .commit()
                    .map_err(|error| format!("Cannot install show: {error}"))?;
            }
            DraftAction::Resume { snapshot, .. } => {
                if let Err(error) = remove_unreferenced_assets(&snapshot, &ShowAssets::at(&target))
                {
                    tracing::warn!(
                        "Opened the draft with unused assets because cleanup failed: {error}"
                    );
                }
            }
        }
        uploads.switch_show_storage(Some(target.clone()), self.failover);
        Ok(target)
    }
}
