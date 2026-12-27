// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Moves the data directory from the folder that earlier versions used to its current one.
//!
//! The move is a single rename before anything opens a file there. When it can't happen, this run
//! keeps using the former folder and the next start tries again, so the data is never split
//! between two folders.

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

use nightfall::{former_nightfall_data_dir, nightfall_data_dir, set_nightfall_data_dir};
use nightfall_config::RuntimeConfig;

/// How often a running Nightfall is checked again. An update starts the new version while the old
/// one is still quitting.
const QUIT_RETRIES: u32 = 12;
/// Wait before each check for a running Nightfall.
const QUIT_RETRY_INTERVAL: Duration = Duration::from_millis(250);

/// What happened to a data directory in its former folder.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DataDirMove {
    /// The former folder now has the current name.
    Moved { from: PathBuf, to: PathBuf },
    /// This run keeps using the former folder, for this reason.
    Postponed { former: PathBuf, reason: String },
    /// Both folders hold data, so the former one stays where it is, unused.
    BothExist { former: PathBuf, current: PathBuf },
}

impl DataDirMove {
    /// Logs the outcome. It is separate from the move because the log file is in the data
    /// directory, so logging starts later.
    pub(crate) fn log(&self) {
        match self {
            Self::Moved { from, to } => tracing::info!(
                "Moved the data folder from {} to {}",
                from.display(),
                to.display()
            ),
            Self::Postponed { former, reason } => tracing::warn!(
                "Could not move the data folder: {reason}. Using {} until the next start",
                former.display()
            ),
            Self::BothExist { former, current } => tracing::warn!(
                "Using the data folder {}; ignoring the one of an earlier version at {}",
                current.display(),
                former.display()
            ),
        }
    }
}

/// Moves the data directory out of its former folder, or selects the former folder for this run
/// when it can't be moved. Returns `None` when there is nothing to move, such as when the data
/// directory is configured.
pub(crate) fn move_former_data_dir(config: &RuntimeConfig) -> Option<DataDirMove> {
    if config.data_dir.is_some() {
        return None;
    }
    let outcome = move_data_dir(
        &former_nightfall_data_dir()?,
        &nightfall_data_dir()?,
        wait_for_other_nightfall,
    )?;
    match &outcome {
        DataDirMove::Postponed { former, .. } => set_nightfall_data_dir(Some(former.clone())),
        DataDirMove::Moved { from, .. } if cfg!(windows) => remove_empty_parents(from),
        _ => {}
    }
    Some(outcome)
}

/// Removes the two folders that held `former` on Windows, `nightfall\nightfall`, when nothing else
/// is in them.
fn remove_empty_parents(former: &Path) {
    for parent in former.ancestors().skip(1).take(2) {
        // Removing a folder fails when it isn't empty, which is a reason to keep it.
        if std::fs::remove_dir(parent).is_err() {
            return;
        }
    }
}

/// Renames `former` to `current` unless `current` holds data or `check_unused` gives a reason why
/// the folder is still in use. Returns `None` when there is no former folder.
fn move_data_dir(
    former: &Path,
    current: &Path,
    check_unused: impl FnOnce() -> Result<(), String>,
) -> Option<DataDirMove> {
    if !former.is_dir() {
        return None;
    }
    let postponed = |reason| {
        Some(DataDirMove::Postponed {
            former: former.to_path_buf(),
            reason,
        })
    };
    match remove_if_empty(current) {
        Ok(true) => {}
        Ok(false) => {
            return Some(DataDirMove::BothExist {
                former: former.to_path_buf(),
                current: current.to_path_buf(),
            });
        }
        Err(error) => return postponed(format!("{}: {error}", current.display())),
    }
    if let Err(reason) = check_unused() {
        return postponed(reason);
    }
    match std::fs::rename(former, current) {
        Ok(()) => Some(DataDirMove::Moved {
            from: former.to_path_buf(),
            to: current.to_path_buf(),
        }),
        Err(error) => postponed(error.to_string()),
    }
}

/// Removes `directory` when it has nothing in it, because Windows may not rename onto an existing
/// folder. Returns whether the path is free.
fn remove_if_empty(directory: &Path) -> std::io::Result<bool> {
    match std::fs::read_dir(directory) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Ok(false);
            }
            std::fs::remove_dir(directory).map(|()| true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}

/// Waits a few seconds for other copies of Nightfall to quit. One that keeps running may be an
/// earlier version, which would go on saving to the former folder after it was moved.
fn wait_for_other_nightfall() -> Result<(), String> {
    for _ in 0..QUIT_RETRIES {
        if !nightfall_websocket::other_engine_runs()? {
            return Ok(());
        }
        std::thread::sleep(QUIT_RETRY_INTERVAL);
    }
    if nightfall_websocket::other_engine_runs()? {
        return Err("another Nightfall is running".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Creates a parent folder with a former data directory that holds one show.
    fn former_data() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let parent = tempfile::tempdir().unwrap();
        let former = parent.path().join("com.nightfall.nightfall");
        let current = parent.path().join("live.nightfall.lightdesk");
        std::fs::create_dir_all(former.join("Tour.nightfall-show")).unwrap();
        std::fs::write(former.join("Tour.nightfall-show/showfile.json"), "{}").unwrap();
        (parent, former, current)
    }

    /// The whole folder moves, and the next start has nothing left to do.
    #[test]
    fn former_folder_moves_once() {
        let (_parent, former, current) = former_data();
        let outcome = move_data_dir(&former, &current, || Ok(()));
        assert_eq!(
            outcome,
            Some(DataDirMove::Moved {
                from: former.clone(),
                to: current.clone(),
            })
        );
        assert!(!former.exists());
        assert!(current.join("Tour.nightfall-show/showfile.json").is_file());
        assert_eq!(move_data_dir(&former, &current, || Ok(())), None);
    }

    /// An empty folder with the current name holds nothing worth keeping and is replaced.
    #[test]
    fn empty_current_folder_is_replaced() {
        let (_parent, former, current) = former_data();
        std::fs::create_dir(&current).unwrap();
        let outcome = move_data_dir(&former, &current, || Ok(()));
        assert!(matches!(outcome, Some(DataDirMove::Moved { .. })));
        assert!(current.join("Tour.nightfall-show/showfile.json").is_file());
    }

    /// Data in the current folder is never overwritten or mixed with the former folder's.
    #[test]
    fn current_folder_with_data_is_kept() {
        let (_parent, former, current) = former_data();
        std::fs::create_dir(&current).unwrap();
        std::fs::write(current.join("updates.json"), "{}").unwrap();
        let outcome = move_data_dir(&former, &current, || Ok(()));
        assert!(matches!(outcome, Some(DataDirMove::BothExist { .. })));
        assert!(former.join("Tour.nightfall-show/showfile.json").is_file());
        assert!(!current.join("Tour.nightfall-show").exists());
    }

    /// A folder that another copy still uses stays in place for this run.
    #[test]
    fn folder_in_use_is_not_moved() {
        let (_parent, former, current) = former_data();
        let outcome = move_data_dir(&former, &current, || Err("in use".to_string()));
        assert_eq!(
            outcome,
            Some(DataDirMove::Postponed {
                former: former.clone(),
                reason: "in use".to_string(),
            })
        );
        assert!(former.join("Tour.nightfall-show/showfile.json").is_file());
        assert!(!current.exists());
    }

    /// The emptied folders around the former Windows folder go away, but not one with other files.
    #[test]
    fn only_empty_parents_are_removed() {
        let root = tempfile::tempdir().unwrap();
        let organization = root.path().join("nightfall");
        let application = organization.join("nightfall");
        let former = application.join("data");

        std::fs::create_dir_all(&application).unwrap();
        std::fs::write(organization.join("other.txt"), "").unwrap();
        remove_empty_parents(&former);
        assert!(!application.exists());
        assert!(organization.join("other.txt").is_file());

        std::fs::remove_file(organization.join("other.txt")).unwrap();
        std::fs::create_dir(&application).unwrap();
        remove_empty_parents(&former);
        assert!(!organization.exists());
        assert!(root.path().is_dir());
    }

    /// A failed rename leaves the former folder in use.
    #[test]
    fn failed_move_is_postponed() {
        let (parent, former, _) = former_data();
        let unreachable = parent.path().join("missing").join("current");
        let outcome = move_data_dir(&former, &unreachable, || Ok(()));
        assert!(matches!(outcome, Some(DataDirMove::Postponed { .. })));
        assert!(former.join("Tour.nightfall-show/showfile.json").is_file());
    }
}
