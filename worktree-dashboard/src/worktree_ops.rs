// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Creates and removes worktrees through Worktrunk, re-seeds data directories,
//! and opens worktrees and logs in VS Code.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::command::{self, Output, Runner};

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
/// is created from the remote's default branch. `runner` starts Git and Worktrunk.
pub async fn create(runner: &impl Runner, root: &Path, branch: &str) -> Created {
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
    let creating = !branch_exists(runner, root, name).await;
    let base = if creating {
        git(
            runner,
            root,
            &[
                "symbolic-ref",
                "--quiet",
                "--short",
                "refs/remotes/origin/HEAD",
            ],
            None,
        )
        .await
        .filter(Output::success)
        .map(|output| output.stdout.trim().to_owned())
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
    let output = match runner.run(command::wt(), &args, root, None).await {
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
/// Worktrunk checks out either without `--create`, while `--create` would
/// refuse a local branch and fork a remote one from the base. A failed fetch
/// (no such branch, or origin unreachable) leaves the name as new.
async fn branch_exists(runner: &impl Runner, root: &Path, branch: &str) -> bool {
    if ref_exists(runner, root, &format!("refs/heads/{branch}")).await {
        return true;
    }
    let refspec = format!("refs/heads/{branch}:refs/remotes/origin/{branch}");
    let _ = git(
        runner,
        root,
        &["fetch", "--quiet", "--no-tags", "origin", &refspec],
        Some(FETCH_TIMEOUT),
    )
    .await;
    ref_exists(runner, root, &format!("refs/remotes/origin/{branch}")).await
}

/// Whether a full ref exists in the repository.
async fn ref_exists(runner: &impl Runner, root: &Path, reference: &str) -> bool {
    git(
        runner,
        root,
        &["show-ref", "--verify", "--quiet", reference],
        None,
    )
    .await
    .is_some_and(|output| output.success())
}

/// Runs `git -C <root> <args>`, returning `None` when Git can't be started.
async fn git(
    runner: &impl Runner,
    root: &Path,
    args: &[&str],
    timeout: Option<Duration>,
) -> Option<Output> {
    let root_text = root.to_string_lossy();
    let mut full = vec!["-C", root_text.as_ref()];
    full.extend_from_slice(args);
    runner.run("git", &full, root, timeout).await.ok()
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
/// `force` it runs `wt remove --force --force-delete`. `runner` starts Git,
/// Worktrunk and the `wt done` script.
pub async fn remove(
    runner: &impl Runner,
    root: &Path,
    worktree: &Path,
    branch: Option<&str>,
    force: bool,
) -> Removed {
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
        runner
            .run(&program, &args, root, Some(REMOVAL_TIMEOUT))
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
    use std::future::Future;
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;

    const ROOT: &str = "/repo";
    const WORKTREE: &str = "/repo-worktrees/feature";

    /// A runner that records each call as `[program, args...]` and answers
    /// from `respond`, which sees the program and its arguments.
    struct Fake<F> {
        respond: F,
        calls: Mutex<Vec<Vec<String>>>,
    }

    impl<F> Fake<F>
    where
        F: Fn(&str, &[&str]) -> std::io::Result<Output> + Sync,
    {
        /// Wraps a response function with an empty call log.
        fn new(respond: F) -> Self {
            Self {
                respond,
                calls: Mutex::new(Vec::new()),
            }
        }

        /// Returns every recorded call.
        fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }

        /// Returns the arguments of the first Worktrunk call.
        fn wt_args(&self) -> Vec<String> {
            self.calls()
                .into_iter()
                .find(|call| call[0] == command::wt())
                .map(|call| call[1..].to_vec())
                .expect("Worktrunk ran")
        }
    }

    impl<F> Runner for Fake<F>
    where
        F: Fn(&str, &[&str]) -> std::io::Result<Output> + Sync,
    {
        /// Records the call and returns the scripted answer at once.
        fn run(
            &self,
            program: &str,
            args: &[&str],
            _cwd: &Path,
            _timeout: Option<Duration>,
        ) -> impl Future<Output = std::io::Result<Output>> + Send {
            let mut call = vec![program.to_owned()];
            call.extend(args.iter().map(|arg| (*arg).to_owned()));
            self.calls.lock().unwrap().push(call);
            std::future::ready((self.respond)(program, args))
        }
    }

    /// Builds a command result.
    fn out(code: i32, stdout: &str, stderr: &str) -> std::io::Result<Output> {
        Ok(Output {
            code,
            stdout: stdout.into(),
            stderr: stderr.into(),
        })
    }

    /// Builds a successful command result with the given stdout.
    fn ok(stdout: &str) -> std::io::Result<Output> {
        out(0, stdout, "")
    }

    /// Converts string literals into an owned argument list for comparisons.
    fn owned(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    /// A fake repository: `refs` are the refs `git show-ref` finds, `on_origin`
    /// the branches a fetch adds as remote-tracking refs, `remote_head` the
    /// answer for `origin/HEAD`, and `wt` Worktrunk's scripted result. Git calls
    /// are answered without their `-C <root>` prefix.
    fn fake_repo(
        refs: &[&str],
        on_origin: &'static [&'static str],
        remote_head: Option<&'static str>,
        wt: impl Fn() -> std::io::Result<Output> + Sync,
    ) -> Fake<impl Fn(&str, &[&str]) -> std::io::Result<Output> + Sync> {
        let refs = Mutex::new(owned(refs));
        Fake::new(move |program: &str, args: &[&str]| {
            if program != "git" {
                return wt();
            }
            assert_eq!(&args[..2], ["-C", ROOT]);
            let git_args = &args[2..];
            match git_args[0] {
                "show-ref" => {
                    let found = refs
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|reference| reference == git_args[git_args.len() - 1]);
                    out(i32::from(!found), "", "")
                }
                "fetch" => {
                    let refspec = git_args[git_args.len() - 1];
                    let branch = refspec
                        .split(':')
                        .next()
                        .unwrap()
                        .trim_start_matches("refs/heads/");
                    if !on_origin.contains(&branch) {
                        return out(128, "", "couldn't find remote ref");
                    }
                    refs.lock()
                        .unwrap()
                        .push(format!("refs/remotes/origin/{branch}"));
                    ok("")
                }
                "symbolic-ref" => match remote_head {
                    Some(head) => ok(&format!("{head}\n")),
                    None => out(1, "", ""),
                },
                other => panic!("unexpected git {other}"),
            }
        })
    }

    /// Builds Worktrunk's JSON summary line for a switch.
    fn summary(fields: &Value) -> std::io::Result<Output> {
        ok(&format!("{fields}\n"))
    }

    /// Checks that a name with no local or remote branch becomes a new branch
    /// from origin's default branch, with the name trimmed.
    #[tokio::test]
    async fn creates_a_new_branch_from_origin_head() {
        let repo = fake_repo(&[], &[], Some("origin/develop"), || {
            summary(&json!({ "action": "created", "branch": "feature", "path": "/wt/feature" }))
        });

        let created = create(&repo, Path::new(ROOT), " feature ").await;

        assert_eq!(
            repo.wt_args(),
            owned(&[
                "switch",
                "--yes",
                "--no-cd",
                "--format",
                "json",
                "--create",
                "--base",
                "origin/develop",
                "feature"
            ])
        );
        assert_eq!(
            serde_json::to_value(created).unwrap(),
            json!({
                "ok": true,
                "action": "created",
                "message": "Created feature",
                "branch": "feature",
                "path": "/wt/feature",
                "details": [],
            })
        );
    }

    /// Checks that without origin/HEAD the base is left to Worktrunk's default.
    #[tokio::test]
    async fn leaves_the_base_to_worktrunk_without_origin_head() {
        let repo = fake_repo(&[], &[], None, || {
            summary(&json!({ "action": "created", "path": "/wt/feature" }))
        });

        create(&repo, Path::new(ROOT), "feature").await;

        assert_eq!(repo.wt_args()[5..], owned(&["--create", "feature"]));
    }

    /// Checks that a branch only on origin is checked out, tracking it, instead
    /// of being forked from the base.
    #[tokio::test]
    async fn checks_out_an_existing_remote_branch() {
        let repo = fake_repo(&["refs/remotes/origin/fix/thing"], &[], None, || {
            summary(&json!({ "action": "created", "path": "/wt/fix-thing" }))
        });

        let created = create(&repo, Path::new(ROOT), "fix/thing").await;

        assert_eq!(
            repo.wt_args(),
            owned(&[
                "switch",
                "--yes",
                "--no-cd",
                "--format",
                "json",
                "fix/thing"
            ])
        );
        assert_eq!(created.action, Some("created"));
    }

    /// Checks that a branch pushed to origin since the last fetch is fetched
    /// and checked out rather than forked.
    #[tokio::test]
    async fn fetches_a_branch_missing_locally() {
        let repo = fake_repo(&[], &["claude/cloud-fix"], None, || {
            summary(&json!({ "action": "created", "path": "/wt/cloud-fix" }))
        });

        create(&repo, Path::new(ROOT), "claude/cloud-fix").await;

        let fetch = repo
            .calls()
            .into_iter()
            .find(|call| call.get(3).is_some_and(|sub| sub == "fetch"))
            .expect("fetched");
        assert_eq!(
            fetch[3..],
            owned(&[
                "fetch",
                "--quiet",
                "--no-tags",
                "origin",
                "refs/heads/claude/cloud-fix:refs/remotes/origin/claude/cloud-fix"
            ])
        );
        assert!(!repo.wt_args().contains(&"--create".to_owned()));
    }

    /// Checks that a local branch is used as is, without asking origin.
    #[tokio::test]
    async fn skips_the_fetch_for_a_local_branch() {
        let repo = fake_repo(&["refs/heads/feature"], &[], None, || {
            summary(&json!({ "action": "created", "path": "/wt/feature" }))
        });

        create(&repo, Path::new(ROOT), "feature").await;

        assert!(
            !repo
                .calls()
                .iter()
                .any(|call| call.get(3).is_some_and(|sub| sub == "fetch"))
        );
        assert!(!repo.wt_args().contains(&"--create".to_owned()));
    }

    /// Checks that a Worktrunk that can't be started is a failed result, not a panic.
    #[tokio::test]
    async fn reports_a_worktrunk_spawn_failure() {
        let repo = fake_repo(&[], &[], None, || {
            Err(std::io::Error::other("spawn wt ENOENT"))
        });

        let created = create(&repo, Path::new(ROOT), "feature").await;

        assert!(!created.ok);
        assert_eq!(created.reason, Some("failed"));
        assert_eq!(created.message, "spawn wt ENOENT");
    }

    /// Checks that a branch that already has a worktree resolves to it.
    #[tokio::test]
    async fn reports_a_branch_that_already_has_a_worktree() {
        let repo = fake_repo(&["refs/heads/feature"], &[], None, || {
            summary(&json!({ "action": "existing", "branch": "feature", "path": "/wt/feature" }))
        });

        let created = create(&repo, Path::new(ROOT), "feature").await;

        assert!(created.ok);
        assert_eq!(created.action, Some("existing"));
        assert_eq!(created.message, "feature already has a worktree");
    }

    /// Checks that empty names and names Worktrunk would read as options never
    /// reach Git or Worktrunk.
    #[tokio::test]
    async fn refuses_empty_and_option_like_names() {
        for (branch, message) in [
            ("   ", "Enter a branch name"),
            ("--help", "Invalid branch name --help"),
        ] {
            let repo = fake_repo(&[], &[], None, || out(99, "", ""));
            let created = create(&repo, Path::new(ROOT), branch).await;
            assert_eq!(
                serde_json::to_value(created).unwrap(),
                json!({ "ok": false, "reason": "invalid", "message": message, "details": [] })
            );
            assert!(repo.calls().is_empty());
        }
    }

    /// Checks that a Worktrunk refusal surfaces its error line as the message
    /// and keeps every output line as details.
    #[tokio::test]
    async fn reports_worktrunk_error_line() {
        let repo = fake_repo(&[], &[], None, || {
            out(
                1,
                "",
                "◎ Running pre-start project:install\n✗ Invalid branch name bad..name\n",
            )
        });

        let created = create(&repo, Path::new(ROOT), "bad..name").await;

        assert!(!created.ok);
        assert_eq!(created.reason, Some("failed"));
        assert_eq!(created.message, "Invalid branch name bad..name");
        assert_eq!(
            created.details,
            [
                "◎ Running pre-start project:install",
                "✗ Invalid branch name bad..name"
            ]
        );
    }

    /// Checks that the summary is found after other output and that garbage yields none.
    #[test]
    fn parses_single_line_switch_json() {
        assert_eq!(
            parse_switch_output("hook output\n{\"path\":\"/wt/a\"}\n"),
            Some(json!({ "path": "/wt/a" }))
        );
        assert_eq!(parse_switch_output("no json here\n"), None);
        assert_eq!(parse_switch_output("{not json\n"), None);
    }

    /// Checks Worktrunk 0.82's pretty-printed summary, including nested objects.
    #[test]
    fn parses_multiline_switch_json() {
        let stdout = "hook output\n{\n  \"action\": \"created\",\n  \"path\": \"/wt/a\",\n  \"extra\": {\n    \"n\": 1\n  }\n}\n";
        assert_eq!(
            parse_switch_output(stdout),
            Some(json!({ "action": "created", "path": "/wt/a", "extra": { "n": 1 } }))
        );
    }

    /// Checks that lines printed after the summary, in either format, don't hide it.
    #[test]
    fn ignores_lines_after_the_switch_json() {
        assert_eq!(
            parse_switch_output("{\"path\":\"/wt/a\"}\ntrailing\n"),
            Some(json!({ "path": "/wt/a" }))
        );
        assert_eq!(
            parse_switch_output("{\n  \"path\": \"/wt/b\"\n}\ntrailing\n"),
            Some(json!({ "path": "/wt/b" }))
        );
    }

    /// Checks that, without force, a dirty worktree is refused before any
    /// removal command runs.
    #[tokio::test]
    async fn refuses_a_worktree_with_local_changes() {
        let runner = Fake::new(|program: &str, _: &[&str]| {
            if program == "git" {
                ok(" M webui/app.tsx\n?? notes.md\n")
            } else {
                out(99, "", "")
            }
        });

        let removed = remove(
            &runner,
            Path::new(ROOT),
            Path::new(WORKTREE),
            Some("feature"),
            false,
        )
        .await;

        assert_eq!(
            serde_json::to_value(removed).unwrap(),
            json!({
                "ok": false,
                "reason": "local-changes",
                "message": "2 uncommitted changes",
                "details": ["webui/app.tsx", "notes.md"],
                "total": 2,
            })
        );
        assert_eq!(runner.calls().len(), 1);
    }

    /// Checks that long change lists are capped with a line counting the rest.
    #[tokio::test]
    async fn caps_the_reported_changes() {
        let lines: String = (0..13).map(|i| format!("?? file-{i}.txt\n")).collect();
        let runner = Fake::new(move |_: &str, _: &[&str]| ok(&lines));

        let removed = remove(
            &runner,
            Path::new(ROOT),
            Path::new(WORKTREE),
            Some("feature"),
            false,
        )
        .await;

        assert_eq!(removed.details.len(), 11);
        assert_eq!(removed.details.last().unwrap(), "…and 3 more");
        assert_eq!(removed.total, 13);
    }

    /// Checks that `wt done`'s kept-branch report becomes an unmerged refusal.
    #[tokio::test]
    async fn reports_an_unmerged_branch_kept_by_wt_done() {
        let runner = Fake::new(|program: &str, _: &[&str]| {
            if program == "node" {
                out(
                    1,
                    "",
                    "Kept feature: no merged PR found (no pull requests found)\n  Unmerged commits:\n    abc1234 feat: one\n    def5678 feat: two\n",
                )
            } else {
                ok("")
            }
        });

        let removed = remove(
            &runner,
            Path::new(ROOT),
            Path::new(WORKTREE),
            Some("feature"),
            false,
        )
        .await;

        assert_eq!(
            serde_json::to_value(removed).unwrap(),
            json!({
                "ok": false,
                "reason": "unmerged",
                "message": "no merged PR found (no pull requests found)",
                "details": ["abc1234 feat: one", "def5678 feat: two"],
                "total": 2,
            })
        );
        let script = Path::new(ROOT).join("scripts").join("worktree-done.mjs");
        assert_eq!(
            runner.calls()[1],
            owned(&[
                "node",
                &script.to_string_lossy(),
                "--foreground",
                "--yes",
                "--",
                "feature"
            ])
        );
    }

    /// Checks that a clean branch that `wt done` removes is reported as removed.
    #[tokio::test]
    async fn succeeds_when_wt_done_removes_the_worktree() {
        let runner = Fake::new(|_: &str, _: &[&str]| ok(""));

        let removed = remove(
            &runner,
            Path::new(ROOT),
            Path::new(WORKTREE),
            Some("feature"),
            false,
        )
        .await;

        assert!(removed.ok);
        assert_eq!(removed.message, "Removed feature");
    }

    /// Checks that a detached worktree, with no branch to check, is removed by path.
    #[tokio::test]
    async fn removes_a_clean_detached_worktree_by_path() {
        let runner = Fake::new(|_: &str, _: &[&str]| ok(""));

        let removed = remove(&runner, Path::new(ROOT), Path::new(WORKTREE), None, false).await;

        assert!(removed.ok);
        assert_eq!(
            runner.calls()[1],
            owned(&[
                command::wt(),
                "remove",
                "--foreground",
                "--yes",
                "--",
                WORKTREE
            ])
        );
    }

    /// Checks that forcing skips the checks and asks Worktrunk to discard
    /// changes and unmerged branches.
    #[tokio::test]
    async fn force_removes_without_checks() {
        let runner = Fake::new(|_: &str, _: &[&str]| ok(""));

        let removed = remove(
            &runner,
            Path::new(ROOT),
            Path::new(WORKTREE),
            Some("feature"),
            true,
        )
        .await;

        assert!(removed.ok);
        assert_eq!(
            runner.calls(),
            [owned(&[
                command::wt(),
                "remove",
                "--force",
                "--force-delete",
                "--foreground",
                "--yes",
                "--",
                "feature"
            ])]
        );
    }

    /// Checks that other failures surface the command's last output line.
    #[tokio::test]
    async fn reports_other_removal_failures() {
        let runner =
            Fake::new(|_: &str, _: &[&str]| out(1, "", "✗ Cannot remove: worktree is locked\n"));

        let removed = remove(
            &runner,
            Path::new(ROOT),
            Path::new(WORKTREE),
            Some("feature"),
            true,
        )
        .await;

        assert!(!removed.ok);
        assert_eq!(removed.reason, Some("failed"));
        assert_eq!(removed.message, "✗ Cannot remove: worktree is locked");
    }

    /// Checks the unmerged-branch report of `wt done`, and that reports for
    /// other branches are ignored.
    #[test]
    fn parses_kept_branch() {
        let output =
            "Kept feat: 2 unmerged commits\nUnmerged commits:\n    abc one\n    def two\nother";
        let (reason, commits) = parse_kept_branch(output, "feat").unwrap();
        assert_eq!(reason, "2 unmerged commits");
        assert_eq!(commits, ["    abc one", "    def two"]);
        assert_eq!(
            parse_kept_branch("Kept other: no merged PR found\n", "feature"),
            None
        );
    }

    /// Runs real processes without the `GIT_*` variables a Git hook exports,
    /// such as `GIT_DIR`, so fixture commands touch only the temporary
    /// repository even when tests run from a pre-push hook.
    struct HookFreeSystem;

    impl Runner for HookFreeSystem {
        /// Starts the process with Git's hook variables removed and waits for it.
        fn run(
            &self,
            program: &str,
            args: &[&str],
            cwd: &Path,
            _timeout: Option<Duration>,
        ) -> impl Future<Output = std::io::Result<Output>> + Send {
            let mut command = tokio::process::Command::new(program);
            command.args(args).current_dir(cwd);
            for (key, _) in std::env::vars().filter(|(key, _)| key.starts_with("GIT_")) {
                command.env_remove(key);
            }
            async move {
                let output = command.output().await?;
                Ok(Output {
                    code: output.status.code().unwrap_or(1),
                    stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                    stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                })
            }
        }
    }

    /// Checks that the local-changes check sees untracked files in a real repository.
    #[tokio::test]
    async fn detects_untracked_files_with_real_git() {
        let repo = std::env::temp_dir().join(format!(
            "nightfall-worktree-remove-{}-{}",
            std::process::id(),
            jiff::Timestamp::now().as_nanosecond()
        ));
        std::fs::create_dir_all(&repo).unwrap();
        let init = HookFreeSystem
            .run("git", &["init", "--quiet"], &repo, None)
            .await
            .unwrap();
        assert!(init.success(), "{}", init.combined());
        std::fs::write(repo.join("scratch.txt"), "draft\n").unwrap();

        let removed = remove(&HookFreeSystem, &repo, &repo, Some("feature"), false).await;
        let _ = std::fs::remove_dir_all(&repo);

        assert_eq!(removed.reason, Some("local-changes"));
        assert_eq!(removed.details, ["scratch.txt"]);
    }
}
