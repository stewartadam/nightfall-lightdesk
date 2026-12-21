// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Lists worktrees and the repository's primary branches through `git`.

use std::path::{Path, PathBuf};

use crate::command;

/// Branches listed first when the remote's default branch is unknown or besides it.
const FALLBACK_PRIMARY_BRANCHES: [&str; 2] = ["develop", "main"];

/// One entry of `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEntry {
    pub path: PathBuf,
    pub head: Option<String>,
    /// The short branch name, or `None` for a detached worktree.
    pub branch: Option<String>,
}

/// Asks Git for every worktree of the repository containing `root`. Git lists
/// the primary worktree first.
pub async fn list_worktrees(root: &Path) -> Result<Vec<WorktreeEntry>, String> {
    Ok(parse_worktree_list(
        &command::git(root, &["worktree", "list", "--porcelain"]).await?,
    ))
}

/// Parses `git worktree list --porcelain` output.
pub fn parse_worktree_list(text: &str) -> Vec<WorktreeEntry> {
    let mut entries = Vec::new();
    let mut current: Option<WorktreeEntry> = None;
    for line in text.lines() {
        if line.trim().is_empty() {
            entries.extend(current.take());
            continue;
        }
        if let Some(path) = line.strip_prefix("worktree ") {
            entries.extend(current.take());
            current = Some(WorktreeEntry {
                path: PathBuf::from(path),
                head: None,
                branch: None,
            });
            continue;
        }
        let Some(entry) = current.as_mut() else {
            continue;
        };
        if let Some(head) = line.strip_prefix("HEAD ") {
            entry.head = Some(head.to_owned());
        } else if let Some(branch) = line.strip_prefix("branch ") {
            entry.branch = Some(
                branch
                    .strip_prefix("refs/heads/")
                    .unwrap_or(branch)
                    .to_owned(),
            );
        }
    }
    entries.extend(current);
    entries
}

/// Returns the branches the dashboard lists first: the remote's default branch
/// (from `origin/HEAD`, when set) and then `develop` and `main`, without duplicates.
pub async fn primary_branches(root: &Path) -> Vec<String> {
    let remote_head = command::git(
        root,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    )
    .await
    .ok();
    primary_branches_from(remote_head.as_deref())
}

/// Builds the primary branch list from a remote HEAD ref such as `origin/develop`.
pub fn primary_branches_from(remote_head: Option<&str>) -> Vec<String> {
    let detected = remote_head
        .map(str::trim)
        .and_then(|head| head.split_once('/').map(|(_, branch)| branch))
        .filter(|branch| !branch.is_empty());
    let mut branches: Vec<String> = Vec::new();
    for branch in detected.into_iter().chain(FALLBACK_PRIMARY_BRANCHES) {
        if !branches.iter().any(|existing| existing == branch) {
            branches.push(branch.to_owned());
        }
    }
    branches
}

/// Returns the directory Git shares between all worktrees (`.git` of the primary checkout).
pub async fn common_dir(root: &Path) -> Result<PathBuf, String> {
    let dir = command::git(root, &["rev-parse", "--git-common-dir"]).await?;
    Ok(root.join(dir.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that porcelain output yields paths, HEADs and short branch names,
    /// including a detached worktree.
    #[test]
    fn parses_porcelain_list() {
        let text = "worktree /repo\nHEAD abc\nbranch refs/heads/develop\n\nworktree /repo-wt/x\nHEAD def\ndetached\n";
        let entries = parse_worktree_list(text);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].branch.as_deref(), Some("develop"));
        assert_eq!(entries[1].branch, None);
        assert_eq!(entries[1].head.as_deref(), Some("def"));
    }

    /// Checks that the remote's default branch leads and duplicates collapse.
    #[test]
    fn orders_primary_branches() {
        assert_eq!(
            primary_branches_from(Some("origin/main")),
            ["main", "develop"]
        );
        assert_eq!(
            primary_branches_from(Some("origin/main\n")),
            ["main", "develop"]
        );
        assert_eq!(
            primary_branches_from(Some("upstream/trunk")),
            ["trunk", "develop", "main"]
        );
        assert_eq!(primary_branches_from(None), ["develop", "main"]);
    }
}
