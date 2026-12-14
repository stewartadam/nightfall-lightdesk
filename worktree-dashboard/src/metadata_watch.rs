// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Watches Git's metadata for worktrees being added or removed and for branch
//! switches, so the cached worktree list stays current without asking Git on
//! every snapshot.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use notify::{Event, RecursiveMode, Watcher as _};
use tokio::sync::mpsc;

use crate::dashboard::Dashboard;
use crate::git;

/// Starts watching the repository's common Git directory for the life of the
/// dashboard. Index and ref updates are ignored, since they don't change the
/// worktree list.
pub async fn start(dashboard: Arc<Dashboard>) -> Result<(), String> {
    let common = git::common_dir(&dashboard.config.root).await?;
    let common = std::fs::canonicalize(&common).unwrap_or(common);
    let (events_tx, mut events_rx) = mpsc::unbounded_channel::<Event>();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        if let Ok(event) = event {
            let _ = events_tx.send(event);
        }
    })
    .map_err(|error| error.to_string())?;
    watcher
        .watch(&common, RecursiveMode::NonRecursive)
        .map_err(|error| error.to_string())?;
    let linked = common.join("worktrees");
    // Git creates this folder with the first linked worktree and deletes it with the last.
    let _ = watcher.watch(&linked, RecursiveMode::Recursive);
    dashboard.set_metadata_watched();

    tokio::spawn(async move {
        // The task owns the watcher, keeping it alive and able to re-add the linked watch.
        while let Some(event) = events_rx.recv().await {
            // Opening or reading a file changes nothing, and re-adding the watch below
            // opens the folder, so reacting to access events would loop forever.
            if event.kind.is_access() {
                continue;
            }
            let (changed, rewatch) = classify(&common, &event.paths);
            if rewatch {
                // A watch on a deleted folder goes silent, so each time the folder
                // comes or goes the recursive watch starts over.
                let _ = watcher.unwatch(&linked);
                let _ = watcher.watch(&linked, RecursiveMode::Recursive);
            }
            if changed {
                dashboard.invalidate_worktree_list().await;
                dashboard.stream.notify();
            }
        }
    });
    Ok(())
}

/// Decides whether events touching `paths` change the worktree list, and
/// whether the linked-worktrees folder itself came or went.
fn classify(common: &Path, paths: &[PathBuf]) -> (bool, bool) {
    let mut changed = false;
    let mut rewatch = false;
    for path in paths {
        let Ok(relative) = path.strip_prefix(common) else {
            continue;
        };
        let parts: Vec<_> = relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect();
        match parts.as_slice() {
            [head] if head == "HEAD" => changed = true,
            [folder] if folder == "worktrees" => {
                changed = true;
                rewatch = true;
            }
            [folder, _name] if folder == "worktrees" => changed = true,
            [folder, _name, file] if folder == "worktrees" && file == "HEAD" => changed = true,
            _ => {}
        }
    }
    (changed, rewatch)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks which metadata paths count as worktree list changes.
    #[test]
    fn classifies_metadata_paths() {
        let common = Path::new("/repo/.git");
        assert_eq!(classify(common, &[common.join("HEAD")]), (true, false));
        assert_eq!(classify(common, &[common.join("worktrees")]), (true, true));
        assert_eq!(
            classify(common, &[common.join("worktrees/feat")]),
            (true, false)
        );
        assert_eq!(
            classify(common, &[common.join("worktrees/feat/HEAD")]),
            (true, false)
        );
        assert_eq!(
            classify(common, &[common.join("worktrees/feat/index")]),
            (false, false)
        );
        assert_eq!(
            classify(common, &[common.join("refs/heads/x")]),
            (false, false)
        );
    }
}
