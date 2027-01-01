// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Track the active draft and keep uploads bound to the show that accepted them.

use std::{path::PathBuf, sync::RwLock};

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

/// Identifies one opening of a show, even if a later mount reuses the same path.
#[derive(Clone, Copy)]
pub struct ShowMountToken(u64);

impl ShowMountToken {
    /// Capture the current mount generation without blocking a later switch.
    pub fn current() -> Self {
        Self(SHOW_MOUNT.read().unwrap().generation)
    }

    /// Reject a closed or replaced show, then hold the draft in place for the write.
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

/// Wait for active upload writes, run `install`, then publish the draft path and failover flag.
/// On failure the previous mount and its pending uploads remain valid.
pub fn install_show_mount(
    path: Option<PathBuf>,
    failover: bool,
    install: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let _switch = UPLOAD_GATE.write().unwrap();
    install()?;
    let mut mount = SHOW_MOUNT.write().unwrap();
    mount.path = path;
    mount.failover = failover;
    mount.generation += 1;
    Ok(())
}

/// Standalone tools use the default data folder without mounting a named show.
fn default_show_directory() -> Option<PathBuf> {
    showfile_library_dir().map(|shows| shows.join(crate::constants::SHOW_DATA_DIR))
}

/// Returns the mounted show data directory used for showfile-scoped runtime assets.
///
/// The backend normally points this at a working draft folder so browser-side
/// asset uploads and object snapshots cannot mutate the canonical saved
/// showfile folder until the user explicitly saves.
pub fn active_show_data_dir() -> Option<PathBuf> {
    SHOW_MOUNT
        .read()
        .unwrap()
        .path
        .clone()
        .or_else(default_show_directory)
}

/// Sets the mounted show data directory for showfile-scoped runtime assets.
pub fn set_active_show_data_dir(path: impl Into<PathBuf>) {
    let _switch = UPLOAD_GATE.write().unwrap();
    let mut mount = SHOW_MOUNT.write().unwrap();
    mount.path = Some(path.into());
    mount.generation += 1;
}

/// Clears the mounted show data directory override and returns to the default show folder.
pub fn clear_active_show_data_dir() {
    let _switch = UPLOAD_GATE.write().unwrap();
    let mut mount = SHOW_MOUNT.write().unwrap();
    mount.path = None;
    mount.generation += 1;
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

    /// Installation excludes uploads without holding the mount metadata lock during disk I/O.
    /// A failed install leaves the original upload valid.
    #[test]
    fn installation_preserves_read_access_and_only_invalidates_uploads_on_success() {
        let _guard = MOUNT_TEST.lock().unwrap();
        let original = PathBuf::from("original");
        let next = Some(PathBuf::from("next"));
        set_active_show_data_dir(original.clone());
        let upload = super::ShowMountToken::current();
        let error = super::install_show_mount(next.clone(), true, || {
            let mount = super::SHOW_MOUNT
                .try_read()
                .expect("mount must remain readable");
            assert_eq!(mount.path.as_ref(), Some(&original));
            assert!(super::UPLOAD_GATE.try_read().is_err());
            Err("install failed".into())
        });
        assert!(error.is_err());
        upload
            .with_draft_dir(|path| {
                assert_eq!(path, original);
                assert!(super::UPLOAD_GATE.try_write().is_err());
                Ok(())
            })
            .unwrap();
        super::install_show_mount(next.clone(), false, || Ok(())).unwrap();
        assert_eq!(active_show_data_dir(), next);
        assert!(
            upload
                .with_draft_dir::<()>(|_| panic!("stale upload"))
                .is_err()
        );
        clear_active_show_data_dir();
    }
}
