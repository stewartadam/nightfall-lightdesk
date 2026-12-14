// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Runs short-lived helper commands (`git`, `wt`, `node`) and captures their output.

use std::future::Future;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

/// A finished command's exit code and output.
#[derive(Debug, Clone)]
pub struct Output {
    /// The exit code, or 1 when the process was killed or never ran.
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    /// Whether the command exited with code 0.
    pub fn success(&self) -> bool {
        self.code == 0
    }

    /// Non-empty stdout and stderr, trimmed and joined by a newline.
    pub fn combined(&self) -> String {
        [self.stdout.trim(), self.stderr.trim()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Starts helper commands. Worktree creation and removal take one, so tests can
/// script Git's and Worktrunk's answers without running either.
pub trait Runner: Sync {
    /// Runs `program` in `cwd` and waits for it, as [`run`] does.
    fn run(
        &self,
        program: &str,
        args: &[&str],
        cwd: &Path,
        timeout: Option<Duration>,
    ) -> impl Future<Output = std::io::Result<Output>> + Send;
}

/// Runs real processes through [`run`].
#[derive(Debug, Clone, Copy, Default)]
pub struct System;

impl Runner for System {
    /// Starts the process and waits for it.
    fn run(
        &self,
        program: &str,
        args: &[&str],
        cwd: &Path,
        timeout: Option<Duration>,
    ) -> impl Future<Output = std::io::Result<Output>> + Send {
        run(program, args, cwd, timeout)
    }
}

/// Runs `program` in `cwd` and waits for it, killing it after `timeout` when one
/// is given; a timeout is reported as exit code 1 with a note on stderr.
pub async fn run(
    program: &str,
    args: &[&str],
    cwd: &Path,
    timeout: Option<Duration>,
) -> std::io::Result<Output> {
    let child = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let waited = child.wait_with_output();
    let output = match timeout {
        Some(limit) => match tokio::time::timeout(limit, waited).await {
            Ok(result) => result?,
            Err(_) => {
                return Ok(Output {
                    code: 1,
                    stdout: String::new(),
                    stderr: format!("{program} did not finish within {}s", limit.as_secs()),
                });
            }
        },
        None => waited.await?,
    };
    Ok(Output {
        code: output.status.code().unwrap_or(1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// Runs `git` in `cwd` and returns its stdout, failing with stderr on a non-zero exit.
pub async fn git(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = run("git", args, cwd, None)
        .await
        .map_err(|error| format!("git: {error}"))?;
    if output.success() {
        Ok(output.stdout)
    } else {
        Err(format!(
            "git {} failed: {}",
            args.join(" "),
            output.stderr.trim()
        ))
    }
}

/// Returns the platform's Worktrunk executable name.
pub fn wt() -> &'static str {
    if cfg!(windows) { "wt.exe" } else { "wt" }
}
