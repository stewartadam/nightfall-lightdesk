// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! A candidate world owns its mount and any files it prepared until the swap commits.

use std::path::{Path, PathBuf};

use bevy_app::App;
use bevy_ecs::prelude::*;
use nightfall::prelude::*;
use tempfile::TempDir;

use super::{
    ShowfileSnapshot,
    assets::{Unreferenced, remove_unreferenced_assets},
    folders::replace_showfile_dir_with_temp,
    paths::{showfile_name_from_dir, validate_new_showfile_name},
};

/// Keeps the candidate's asset lookups separate from the HTTP server and outgoing world.
#[derive(Resource, Default)]
pub(crate) struct CandidateShowStorage(ShowMount);

impl CandidateShowStorage {
    /// The CLI installs its unnamed sample after startup, outside the swap loop.
    pub(crate) fn install_sample(
        app: &mut App,
        assets: &[super::InitialShowfileAsset],
    ) -> Result<(), String> {
        let mut storage = Self::default();
        storage.0.scope(|| {
            super::persist_new_showfile_draft_from_world(app.world_mut(), None, assets)
        })?;
        app.insert_resource(storage);
        Self::promote(app)
    }

    /// Builds the app in a private mount, discarding the mount on any bootstrap error.
    pub(crate) fn stage(build: impl FnOnce() -> Result<App, String>) -> Result<App, String> {
        let mut storage = Self::default();
        let mut app = storage.0.scope(build)?;
        app.insert_resource(storage);
        Ok(app)
    }

    /// Runs the candidate's synchronous engine ticks against its own media.
    pub(crate) fn warm_up(app: &mut App, run: impl FnOnce(&mut App)) {
        let Some(mut storage) = app.world_mut().remove_resource::<Self>() else {
            return run(app);
        };
        storage.0.scope(|| run(app));
        app.insert_resource(storage);
    }

    /// Installs the draft before publishing the mount. A failed install leaves the active
    /// mount untouched and returns through the orchestrator's normal rejection path.
    pub(crate) fn promote(app: &mut App) -> Result<(), String> {
        let Some(mut storage) = app.world_mut().remove_resource::<Self>() else {
            return Ok(());
        };
        if let Some(draft) = app.world_mut().remove_resource::<PendingDraft>() {
            storage.0.scope(|| draft.install())?;
            #[cfg(feature = "fixture-library")]
            if let Some(mut library) =
                app.world_mut()
                    .get_resource_mut::<nightfall_fixture_library::FixtureLibraryManager>()
                && let Some(directory) = storage.0.scope(nightfall::active_show_data_dir)
            {
                library.relocate_showfile_directory(directory);
            }
        }
        storage.0.publish();
        Ok(())
    }
}

/// A resumed draft can be read in place. Pruning its undo assets and replacing any existing
/// draft must both wait until all systems have accepted the candidate.
#[derive(Resource)]
pub(super) enum PendingDraft {
    Resume(Box<ShowfileSnapshot>),
    Replace {
        temp: TempDir,
        source: PathBuf,
        target: PathBuf,
    },
    New {
        temp: TempDir,
        target: PathBuf,
    },
}

impl PendingDraft {
    /// Keeps a checkout beside its draft, or beside the show if the destination does not
    /// exist yet. A rejected import must not reserve a show name with an empty folder.
    pub(super) fn staging_folder(show: &Path) -> Result<TempDir, String> {
        let parent = if show.try_exists().map_err(|error| error.to_string())? {
            show
        } else {
            let root = show.parent().ok_or("Missing show storage root")?;
            std::fs::create_dir_all(root).map_err(|error| error.to_string())?;
            root
        };
        TempDir::with_prefix_in(
            nightfall_showfile_storage::draft::STAGED_DRAFT_PREFIX,
            parent,
        )
        .map_err(|error| error.to_string())
    }

    /// Makes a new draft visible only to the candidate, retaining ownership of the temp folder.
    pub(super) fn new_show(temp: TempDir, target: PathBuf) -> Self {
        nightfall::set_active_show_data_dir(temp.path());
        Self::New { temp, target }
    }

    /// Selects the temporary checkout for fixture scanning and warm-up.
    pub(super) fn replacement(temp: TempDir, source: PathBuf, target: PathBuf) -> Self {
        nightfall::set_active_show_data_dir(&source);
        Self::Replace {
            temp,
            source,
            target,
        }
    }

    /// Installs the prepared contents and points the private mount at their permanent path.
    pub(super) fn install(self) -> Result<(), String> {
        let target = match self {
            Self::Resume(snapshot) => {
                prune(&snapshot);
                return Ok(());
            }
            Self::Replace {
                temp,
                source,
                target,
            } => {
                let show = target.parent().ok_or("Missing show directory")?;
                if show.try_exists().map_err(|error| error.to_string())? {
                    replace_showfile_dir_with_temp(&source, &target)?;
                } else {
                    std::fs::create_dir(show).map_err(|error| error.to_string())?;
                    if let Err(error) = std::fs::rename(&source, &target) {
                        let _ = std::fs::remove_dir(show);
                        return Err(format!("Cannot install draft: {error}"));
                    }
                }
                drop(temp);
                target
            }
            Self::New { temp, target } => {
                install_new_show(temp.path(), &target)?;
                target
            }
        };
        nightfall::set_active_show_data_dir(target);
        Ok(())
    }
}

/// A new undo history no longer needs files referenced only by the previous one.
pub(super) fn prune(snapshot: &ShowfileSnapshot) {
    if let Some(path) = nightfall::active_show_data_dir()
        && let Err(error) = remove_unreferenced_assets(snapshot, &path, Unreferenced::All)
    {
        tracing::warn!("Opened the draft with unused assets because cleanup failed: {error}");
    }
}

/// Reserve the name exclusively at commit, cleaning up only a folder we created ourselves.
fn install_new_show(temp: &Path, target: &Path) -> Result<(), String> {
    let show = target.parent().ok_or("Missing show directory")?;
    validate_new_showfile_name(Some(&showfile_name_from_dir(show)?))?;
    std::fs::create_dir(show).map_err(|error| format!("Cannot create new show: {error}"))?;
    let result = std::fs::create_dir(show.join(nightfall_showfile_storage::ASSETS))
        .and_then(|()| std::fs::create_dir(show.join(nightfall_showfile_storage::REVISIONS)))
        .and_then(|()| std::fs::rename(temp, target));
    if let Err(error) = result {
        let _ = std::fs::remove_dir_all(show);
        return Err(format!("Cannot install new show: {error}"));
    }
    Ok(())
}
