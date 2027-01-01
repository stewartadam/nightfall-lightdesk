// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! A candidate owns its temporary files until the orchestrator commits the swap.

use std::{
    fs,
    path::{Path, PathBuf},
};

use nightfall_show_assets::prelude::*;
use nightfall_showfile_storage::AssetStore;
use tempfile::TempDir;

use super::{
    ShowfileSnapshot, assets::remove_unreferenced_assets, folders::replace_showfile_dir_with_temp,
    paths::*,
};

/// A staged show either resumes a draft, replaces one, or reserves a new show at commit.
pub(crate) struct CandidateStorage {
    pub(super) target: PathBuf,
    pub(crate) failover: bool,
    pub(super) action: DraftAction,
}

pub(super) enum DraftAction {
    Resume(Box<ShowfileSnapshot>),
    Replace(TempDir),
    Create(TempDir),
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

    /// Existing stores hold immutable files. Only the new draft manifest stays private.
    #[cfg(feature = "fixture-library")]
    pub(super) fn assets(&self) -> ShowAssets {
        match &self.action {
            DraftAction::Resume(_) => ShowAssets::at(&self.target),
            DraftAction::Replace(temp) => ShowAssets::preparing(
                &draft_dir_in_show(temp.path()),
                self.target.parent().unwrap(),
            ),
            DraftAction::Create(temp) => ShowAssets::at(&draft_dir_in_show(temp.path())),
        }
    }

    /// Publish the namespace and folder only if the draft installation succeeds.
    pub(crate) fn install(self) -> Result<PathBuf, String> {
        let Self {
            target,
            failover,
            action,
        } = self;
        let show = target.parent().ok_or("Missing show folder")?;
        nightfall::install_show_mount(Some(target.clone()), failover, || {
            match action {
                DraftAction::Resume(snapshot) => {
                    if let Err(error) =
                        remove_unreferenced_assets(&snapshot, &ShowAssets::at(&target))
                    {
                        tracing::warn!(
                            "Opened the draft with unused assets because cleanup failed: {error}"
                        );
                    }
                }
                DraftAction::Replace(temp) => {
                    let _writer = AssetStore::new(show).lock().map_err(|e| e.to_string())?;
                    replace_showfile_dir_with_temp(&draft_dir_in_show(temp.path()), &target)?;
                }
                DraftAction::Create(temp) => {
                    if !failover {
                        validate_new_showfile_name(Some(&showfile_name_from_dir(show)?))?;
                    }
                    install_new_show(temp.path(), show)?;
                }
            }
            Ok(())
        })?;
        Ok(target)
    }
}

/// Reserve the name exclusively. On failure clean up only a directory we created.
fn install_new_show(staging: &Path, show: &Path) -> Result<(), String> {
    fs::create_dir(show).map_err(|error| format!("Cannot create new show: {error}"))?;
    let install = || -> std::io::Result<()> {
        for part in fs::read_dir(staging)? {
            let part = part?;
            fs::rename(part.path(), show.join(part.file_name()))?;
        }
        Ok(())
    };
    if let Err(error) = install() {
        let _ = fs::remove_dir_all(show);
        return Err(format!("Cannot install new show: {error}"));
    }
    Ok(())
}
