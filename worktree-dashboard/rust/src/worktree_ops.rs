// SPDX-License-Identifier: MPL-2.0

//! Creates and removes worktrees through Worktrunk, re-seeds data directories,
//! and opens worktrees and logs in VS Code.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::command::{self, Output};

/// Bounds the fetch that looks for a remote branch, so an unreachable origin only delays creation.
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
/// `wt done` fetches origin and may ask GitHub for the branch's PR.
const REMOVAL_TIMEOUT: Duration = Duration::from_secs(120);
/// The most output lines a failure reports.
const MAX_REPORTED_DETAILS: usize = 10;

/// The outcome of creating a worktree.
#[derive(Debug, Clone, Serialize)]
pub struct Created {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<&'static str>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub details: Vec<String>,
}

impl Created {
    /// A failed creation with Worktrunk's last error line as the message.
    fn failed(output: &Output) -> Self {
        let lines: Vec<String> = output
            .combined()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        let message = lines
            .iter()
            .rev()
            .find_map(|line| line.strip_prefix('✗').map(|rest| rest.trim().to_owned()))
            .or_else(|| lines.last().cloned())
            .unwrap_or_else(|| format!("wt switch exited with code {}", output.code));
        Self {
            ok: false,
            reason: Some("failed"),
            action: None,
            message,
            branch: None,
            path: None,
            details: lines,
        }
    }
}

/// Creates a worktree for `branch` with `wt switch`, which runs the project
/// hooks. A branch found locally or on `origin` is checked out; any other name
/// is created from the remote's default branch.
pub async fn create(root: &Path, branch: &str) -> Created {
    let name = branch.trim();
    // Worktrunk reads a leading dash as an option.
    if name.is_empty() || name.starts_with('-') {
        return Created {
            ok: false,
            reason: Some("invalid"),
            action: None,
            message: if name.is_empty() {
                "Enter a branch name".into()
            } else {
                format!("Invalid branch name {name}")
            },
            branch: None,
            path: None,
            details: Vec::new(),
        };
    }
    let creating = !branch_exists(root, name).await;
    let base = if creating {
        command::git(
            root,
            &[
                "symbolic-ref",
                "--quiet",
                "--short",
                "refs/remotes/origin/HEAD",
            ],
        )
        .await
        .ok()
        .map(|head| head.trim().to_owned())
        .filter(|head| !head.is_empty())
    } else {
        None
    };
    let mut args = vec!["switch", "--yes", "--no-cd", "--format", "json"];
    if creating {
        args.push("--create");
        if let Some(base) = base.as_deref() {
            args.extend(["--base", base]);
        }
    }
    args.push(name);
    // No timeout: stopping `wt` mid-hook would orphan `pnpm install` and leave the worktree half set up.
    let output = match command::run(command::wt(), &args, root, None).await {
        Ok(output) => output,
        Err(error) => {
            return Created::failed(&Output {
                code: 1,
                stdout: String::new(),
                stderr: error.to_string(),
            });
        }
    };
    let summary = output
        .success()
        .then(|| parse_switch_output(&output.stdout))
        .flatten();
    let Some(path) = summary
        .as_ref()
        .and_then(|summary| summary.get("path"))
        .and_then(Value::as_str)
    else {
        return Created::failed(&output);
    };
    let summary = summary.as_ref().expect("summary has a path");
    let branch = summary
        .get("branch")
        .and_then(Value::as_str)
        .unwrap_or(name)
        .to_owned();
    let existing = summary.get("action").and_then(Value::as_str) == Some("existing");
    Created {
        ok: true,
        reason: None,
        action: Some(if existing { "existing" } else { "created" }),
        message: if existing {
            format!("{branch} already has a worktree")
        } else {
            format!("Created {branch}")
        },
        path: Some(path.to_owned()),
        branch: Some(branch),
        details: Vec::new(),
    }
}

/// Whether `branch` exists locally or, after fetching it, on `origin`.
async fn branch_exists(root: &Path, branch: &str) -> bool {
    if branch_exists_locally(root, branch).await {
        return true;
    }
    let refspec = format!("refs/heads/{branch}:refs/remotes/origin/{branch}");
    let _ = command::run(
        "git",
        &[
            "-C",
            &root.to_string_lossy(),
            "fetch",
            "--quiet",
            "--no-tags",
            "origin",
            &refspec,
        ],
        root,
        Some(FETCH_TIMEOUT),
    )
    .await;
    remote_branch_known(root, branch).await
}

/// Whether `refs/heads/<branch>` exists.
async fn branch_exists_locally(root: &Path, branch: &str) -> bool {
    ref_exists(root, &format!("refs/heads/{branch}")).await
}

/// Whether `refs/remotes/origin/<branch>` exists.
async fn remote_branch_known(root: &Path, branch: &str) -> bool {
    ref_exists(root, &format!("refs/remotes/origin/{branch}")).await
}

/// Whether a full ref exists in the repository.
async fn ref_exists(root: &Path, reference: &str) -> bool {
    command::run(
        "git",
        &["show-ref", "--verify", "--quiet", reference],
        root,
        None,
    )
    .await
    .is_ok_and(|output| output.success())
}

/// Finds the last complete JSON object in `wt switch --format json` output,
/// which may be pretty-printed over several lines and followed by other lines.
pub fn parse_switch_output(stdout: &str) -> Option<Value> {
    let lines: Vec<&str> = stdout.lines().collect();
    for start in (0..lines.len()).rev() {
        if !lines[start].starts_with('{') {
            continue;
        }
        for end in start..lines.len() {
            if end > start && !lines[end].starts_with('}') {
                continue;
            }
            if let Ok(value) = serde_json::from_str::<Value>(&lines[start..=end].join("\n")) {
                return Some(value);
            }
        }
    }
    None
}

/// The outcome of removing a worktree.
#[derive(Debug, Clone, Serialize)]
pub struct Removed {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    pub message: String,
    pub details: Vec<String>,
    pub total: usize,
}

impl Removed {
    /// A failure carrying the reason and up to 10 detail lines.
    fn failed(reason: &'static str, message: String, lines: &[String]) -> Self {
        let (details, total) = limit_details(lines);
        Self {
            ok: false,
            reason: Some(reason),
            message,
            details,
            total,
        }
    }

    /// A failure whose message is the command's last output line.
    fn from_output(output: &Output, fallback: String) -> Self {
        let combined = output.combined();
        let lines: Vec<String> = combined.lines().map(str::to_owned).collect();
        let message = lines
            .last()
            .filter(|line| !line.is_empty())
            .cloned()
            .unwrap_or(fallback);
        Self::failed("failed", message, &lines)
    }
}

/// Trims lines, drops blanks, and keeps the first 10 with a count of the rest.
fn limit_details(lines: &[String]) -> (Vec<String>, usize) {
    let trimmed: Vec<String> = lines
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    let total = trimmed.len();
    if total <= MAX_REPORTED_DETAILS {
        return (trimmed, total);
    }
    let mut details = trimmed[..MAX_REPORTED_DETAILS].to_vec();
    details.push(format!("…and {} more", total - MAX_REPORTED_DETAILS));
    (details, total)
}

/// Removes a worktree. Without `force` it refuses local changes, and a branch
/// goes through `wt done`, which keeps it when it has unmerged commits. With
/// `force` it runs `wt remove --force --force-delete`.
pub async fn remove(root: &Path, worktree: &Path, branch: Option<&str>, force: bool) -> Removed {
    let path = worktree.to_string_lossy();
    let target = branch.map_or_else(|| path.to_string(), str::to_owned);
    let removed = || Removed {
        ok: true,
        reason: None,
        message: format!("Removed {target}"),
        details: Vec::new(),
        total: 0,
    };
    let run = |program: String, args: Vec<String>| async move {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        command::run(&program, &args, root, Some(REMOVAL_TIMEOUT))
            .await
            .unwrap_or_else(|error| Output {
                code: 1,
                stdout: String::new(),
                stderr: error.to_string(),
            })
    };

    if force {
        let args = [
            "remove",
            "--force",
            "--force-delete",
            "--foreground",
            "--yes",
            "--",
            &target,
        ];
        let output = run(command::wt().into(), args.map(str::to_owned).to_vec()).await;
        return if output.success() {
            removed()
        } else {
            Removed::from_output(
                &output,
                format!("wt remove exited with code {}", output.code),
            )
        };
    }

    let status = run(
        "git".into(),
        [
            "-C",
            &path,
            "status",
            "--porcelain",
            "--untracked-files=all",
        ]
        .map(str::to_owned)
        .to_vec(),
    )
    .await;
    if !status.success() {
        return Removed::from_output(
            &status,
            format!("git status exited with code {}", status.code),
        );
    }
    let changes: Vec<String> = status
        .stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.get(3..).unwrap_or(line).to_owned())
        .collect();
    if !changes.is_empty() {
        let noun = if changes.len() == 1 {
            "change"
        } else {
            "changes"
        };
        return Removed::failed(
            "local-changes",
            format!("{} uncommitted {noun}", changes.len()),
            &changes,
        );
    }

    let output = match branch {
        Some(branch) => {
            let script = root
                .join("scripts")
                .join("worktree-done.mjs")
                .to_string_lossy()
                .into_owned();
            run(
                "node".into(),
                [script.as_str(), "--foreground", "--yes", "--", branch]
                    .map(str::to_owned)
                    .to_vec(),
            )
            .await
        }
        None => {
            run(
                command::wt().into(),
                ["remove", "--foreground", "--yes", "--", &path]
                    .map(str::to_owned)
                    .to_vec(),
            )
            .await
        }
    };
    if output.success() {
        return removed();
    }
    if let Some(branch) = branch
        && let Some((reason, commits)) = parse_kept_branch(&output.combined(), branch)
    {
        return Removed::failed("unmerged", reason, &commits);
    }
    Removed::from_output(&output, format!("Removal exited with code {}", output.code))
}

/// Reads `wt done`'s "Kept <branch>: <reason>" line and the indented commits after it.
pub fn parse_kept_branch(output: &str, branch: &str) -> Option<(String, Vec<String>)> {
    let prefix = format!("Kept {branch}: ");
    let mut lines = output.lines().skip_while(|line| !line.starts_with(&prefix));
    let reason = lines.next()?.strip_prefix(&prefix)?.to_owned();
    let commits = lines
        .filter(|line| line.trim() != "Unmerged commits:")
        .take_while(|line| line.starts_with("    "))
        .map(str::to_owned)
        .collect();
    Some((reason, commits))
}

/// Runs the `copy-data-dir` hook to replace a worktree's data directory with a
/// fresh copy from the main worktree, failing unless the hook confirms it.
pub async fn reseed_data_dir(root: &Path, worktree: &Path) -> Result<String, String> {
    let project_root = format!("--project-root={}", worktree.display());
    let root_text = root.to_string_lossy();
    let args = [
        "-C",
        &root_text,
        "hook",
        "post-start",
        "--foreground",
        "--yes",
        "copy-data-dir",
        "--",
        "--force",
        &project_root,
    ];
    let output = command::run(command::wt(), &args, root, None)
        .await
        .map_err(|error| error.to_string())?;
    let combined = output.combined();
    let suffix = if combined.is_empty() {
        String::new()
    } else {
        format!(": {combined}")
    };
    if !output.success() {
        return Err(format!(
            "wt hook post-start copy-data-dir failed with exit code {}{suffix}",
            output.code
        ));
    }
    if !combined.contains("OK: Re-seeded Nightfall data dir") {
        return Err(format!(
            "wt hook post-start copy-data-dir did not confirm completion{suffix}"
        ));
    }
    Ok(combined)
}

/// Opens a file or folder in VS Code without waiting for the editor; a
/// background task reaps the launcher once it exits.
pub fn open_in_editor(root: &Path, target: &Path) -> Result<(), String> {
    let program = if cfg!(windows) { "code.cmd" } else { "code" };
    let mut child = tokio::process::Command::new(program)
        .arg(target)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("{program}: {error}"))?;
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks parsing of Worktrunk 0.82's pretty-printed JSON followed by other lines.
    #[test]
    fn parses_multiline_switch_json() {
        let stdout =
            "◎ Running hooks\n{\n  \"action\": \"created\",\n  \"path\": \"/wt/x\"\n}\nDone\n";
        let value = parse_switch_output(stdout).unwrap();
        assert_eq!(value["path"], "/wt/x");
        assert!(parse_switch_output("no json").is_none());
    }

    /// Checks the unmerged-branch report of `wt done`.
    #[test]
    fn parses_kept_branch() {
        let output =
            "Kept feat: 2 unmerged commits\nUnmerged commits:\n    abc one\n    def two\nother";
        let (reason, commits) = parse_kept_branch(output, "feat").unwrap();
        assert_eq!(reason, "2 unmerged commits");
        assert_eq!(commits, ["    abc one", "    def two"]);
    }
}
