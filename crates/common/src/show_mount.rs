// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Track which draft receives uploads and autosaves when the operator switches shows.

use std::{
    path::PathBuf,
    sync::{RwLock, RwLockWriteGuard},
};

use crate::{failover_data_dir, showfile_library_dir};

#[derive(Default)]
struct ShowMount {
    path: Option<PathBuf>,
    failover: bool,
    generation: u64,
}

// Uploads share this guard. A switch drains them before changing files. Always take
// it before SHOW_MOUNT so readers can still resolve the current path during preparation.
static UPLOAD_GATE: RwLock<()> = RwLock::new(());
static SHOW_MOUNT: RwLock<ShowMount> = RwLock::new(ShowMount {
    path: None,
    failover: false,
    generation: 0,
});

/// Identifies the show that accepted an upload. Reopening the same folder gives it a new token.
#[derive(Clone, Copy)]
pub struct ShowMountToken(u64);

impl ShowMountToken {
    /// Remember which show is open while the server receives the file.
    pub fn current() -> Self {
        Self(SHOW_MOUNT.read().unwrap().generation)
    }

    /// Run `write` in the original draft if the show is still open. A switch waits for `write` to finish.
    pub fn with_draft_dir<T>(
        self,
        write: impl FnOnce(&std::path::Path) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        let _upload = UPLOAD_GATE.read().unwrap();
        let mount = SHOW_MOUNT.read().unwrap();
        if mount.generation != self.0 {
            return Err(std::io::Error::other(
                "The open show changed during the upload",
            ));
        }
        let path = mount
            .path
            .clone()
            .ok_or_else(|| std::io::Error::other("No show is open"))?;
        drop(mount);
        write(&path)
    }
}

/// Prevents uploads from writing while the app copies or replaces the open draft.
/// If the operation fails, dropping this guard lets uploads continue on the original show.
#[must_use = "hold this guard until the storage switch is complete"]
pub struct PausedUploads {
    _guard: RwLockWriteGuard<'static, ()>,
}

/// Wait for uploads already writing to finish. Other uploads can receive data
/// while the caller copies files, but must wait to write it.
pub fn pause_asset_uploads() -> PausedUploads {
    PausedUploads {
        _guard: UPLOAD_GATE.write().unwrap(),
    }
}

impl PausedUploads {
    /// Send future uploads to the draft at `path`, or reject them if the show closed.
    /// With `failover` set, future saves go to the backup pair's folder. Otherwise
    /// they go to the local library. Unfinished uploads from the previous show
    /// cannot write to this draft, even if the two shows use the same path.
    pub fn switch_show_storage(self, path: Option<PathBuf>, failover: bool) {
        let mut mount = SHOW_MOUNT.write().unwrap();
        mount.path = path;
        mount.failover = failover;
        mount.generation += 1;
    }
}

/// Standalone tools use the default data folder without mounting a named show.
fn default_show_directory() -> Option<PathBuf> {
    showfile_library_dir().map(|shows| shows.join(crate::constants::SHOW_DATA_DIR))
}

/// Return the open show's draft folder. Tools that run without an open show
/// use the default show folder. Uploads require an open show.
pub fn active_show_data_dir() -> Option<PathBuf> {
    SHOW_MOUNT
        .read()
        .unwrap()
        .path
        .clone()
        .or_else(default_show_directory)
}

/// Use `path` as the working draft without changing where saves go.
pub fn set_active_show_data_dir(path: impl Into<PathBuf>) {
    pause_asset_uploads().switch_show_storage(Some(path.into()), show_storage_is_failover());
}

/// Clears the mounted show data directory override and returns to the default show folder.
pub fn clear_active_show_data_dir() {
    pause_asset_uploads().switch_show_storage(None, show_storage_is_failover());
}

/// Returns the folder that holds the open show's saved copy, working draft and backups. Use the
/// failover folder while this computer runs a failover pair's show, otherwise its own showfiles.
pub fn show_storage_root() -> Option<PathBuf> {
    if show_storage_is_failover() {
        failover_data_dir()
    } else {
        showfile_library_dir()
    }
}

/// Returns whether the open show is stored in the failover folder rather than with this
/// computer's own showfiles.
pub fn show_storage_is_failover() -> bool {
    SHOW_MOUNT.read().unwrap().failover
}

/// Select the failover folder or this computer's show library for the open show.
pub fn set_show_storage_failover(failover: bool) {
    let _switch = UPLOAD_GATE.write().unwrap();
    SHOW_MOUNT.write().unwrap().failover = failover;
}

#[cfg(test)]
mod tests {
    use super::*;

    static MOUNT_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Verifies show-local runtime paths use the mounted draft override when present.
    #[test]
    fn active_show_data_dir_prefers_process_override() {
        let _guard = MOUNT_TEST.lock().unwrap();
        set_active_show_data_dir("/tmp/nightfall/drafts/default.nightfall-show");

        assert_eq!(
            active_show_data_dir(),
            Some(PathBuf::from(
                "/tmp/nightfall/drafts/default.nightfall-show"
            ))
        );

        clear_active_show_data_dir();
    }

    /// While uploads wait, readers can still find the open show. An upload can finish
    /// if the switch is abandoned, but cannot write to the next show.
    #[test]
    fn installation_preserves_read_access_and_only_invalidates_uploads_on_success() {
        let _guard = MOUNT_TEST.lock().unwrap();
        let original = PathBuf::from("original");
        let next = Some(PathBuf::from("next"));
        set_active_show_data_dir(original.clone());
        let upload = super::ShowMountToken::current();
        {
            let _uploads = pause_asset_uploads();
            let mount = super::SHOW_MOUNT
                .try_read()
                .expect("mount must remain readable");
            assert_eq!(mount.path.as_ref(), Some(&original));
            assert!(super::UPLOAD_GATE.try_read().is_err());
        }
        upload
            .with_draft_dir(|path| {
                assert_eq!(path, original);
                assert!(super::UPLOAD_GATE.try_write().is_err());
                Ok(())
            })
            .unwrap();
        pause_asset_uploads().switch_show_storage(next.clone(), false);
        assert_eq!(active_show_data_dir(), next);
        assert!(
            upload
                .with_draft_dir::<()>(|_| panic!("stale upload"))
                .is_err()
        );
        clear_active_show_data_dir();
    }
}
