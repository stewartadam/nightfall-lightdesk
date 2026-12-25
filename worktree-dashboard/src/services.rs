// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The services the dashboard can run in a worktree, how each one is launched,
//! and the group selectors (`both`, `docs`, `all`, ...) clients may name.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::ports::PortHolder;

/// A service the dashboard can start in any worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Service {
    Backend,
    Ui,
    Wasm,
    ArtnetSender,
    SacnSender,
    DocsUser,
    DocsDev,
}

impl Service {
    /// Every service, in the order the API and snapshots list them.
    pub const ALL: [Service; 7] = [
        Service::Backend,
        Service::Ui,
        Service::Wasm,
        Service::ArtnetSender,
        Service::SacnSender,
        Service::DocsUser,
        Service::DocsDev,
    ];

    /// The name clients use for this service in queries and snapshots.
    pub fn name(self) -> &'static str {
        match self {
            Service::Backend => "backend",
            Service::Ui => "ui",
            Service::Wasm => "wasm",
            Service::ArtnetSender => "artnet-sender",
            Service::SacnSender => "sacn-sender",
            Service::DocsUser => "docs-user",
            Service::DocsDev => "docs-dev",
        }
    }

    /// The offset from `NIGHTFALL_PORT` this service listens on, for services
    /// that listen at all.
    pub fn port_offset(self) -> Option<u16> {
        match self {
            Service::Backend => Some(0),
            Service::Ui => Some(1),
            Service::DocsUser => Some(2),
            Service::DocsDev => Some(3),
            Service::Wasm | Service::ArtnetSender | Service::SacnSender => None,
        }
    }

    /// Whether the service is a one-off build judged by its exit code rather
    /// than by a port answering.
    pub fn is_one_shot(self) -> bool {
        self == Service::Wasm
    }

    /// Whether the service can't start without a port (the books pass theirs to mdBook).
    pub fn requires_port(self) -> bool {
        matches!(self, Service::DocsUser | Service::DocsDev)
    }

    /// Returns why a start must fail when `holders` already listen on this
    /// service's port, or `None` when the service itself is among them and
    /// counts as already running.
    ///
    /// Only the backend is checked. Its executables all have names that start
    /// with `nightfall`, while the web UI and the books run under general
    /// tools whose names say nothing about what they serve.
    pub fn port_conflict(self, port: u16, holders: &[PortHolder]) -> Option<String> {
        if self != Service::Backend {
            return None;
        }
        if holders.is_empty() {
            return Some(format!(
                "{self} not started: port {port} is in use by a program the system doesn't name"
            ));
        }
        let is_backend = |holder: &PortHolder| holder.name.to_lowercase().starts_with("nightfall");
        if holders.iter().any(is_backend) {
            return None;
        }
        let names: Vec<_> = holders
            .iter()
            .map(|holder| format!("{} (PID {})", holder.name, holder.pid))
            .collect();
        Some(format!(
            "{self} not started: port {port} is in use by {}",
            names.join(", ")
        ))
    }

    /// Whether the dashboard can open this service's log; one-shot builds keep none worth opening.
    pub fn has_log(self) -> bool {
        !self.is_one_shot()
    }

    /// Returns the port this service listens on for a worktree whose `.env`
    /// holds `env`, or `None` when it has no port or `NIGHTFALL_PORT` is
    /// missing or not a number.
    pub fn port_from_env(self, env: &HashMap<String, String>) -> Option<u16> {
        let offset = self.port_offset()?;
        let base: u16 = env.get("NIGHTFALL_PORT")?.trim().parse().ok()?;
        base.checked_add(offset)
    }

    /// Builds the command line for this service from the environment the
    /// child will receive, failing when a port-bound service has no port.
    pub fn command(self, env: &HashMap<String, String>) -> Result<ServiceCommand, String> {
        let cargo = || executable("cargo");
        let pnpm = || executable("pnpm");
        let (program, args, install_hint): (String, Vec<String>, Option<&str>) = match self {
            Service::Backend => (cargo(), strings(&["run"]), None),
            Service::Ui => (pnpm(), strings(&["run", "dev"]), None),
            Service::Wasm => (pnpm(), strings(&["run", "wasm:bridge", "--dev"]), None),
            Service::ArtnetSender => (
                cargo(),
                strings(&[
                    "run",
                    "-p",
                    "nightfall-input-artnet",
                    "--bin",
                    "send-artnet",
                ]),
                None,
            ),
            Service::SacnSender => (
                cargo(),
                strings(&["run", "-p", "nightfall-input-sacn", "--bin", "send-sacn"]),
                None,
            ),
            Service::DocsUser | Service::DocsDev => {
                let book = if self == Service::DocsUser {
                    "docs"
                } else {
                    "docs/internal"
                };
                let port = self
                    .port_from_env(env)
                    .ok_or_else(|| format!("{self} needs a valid NIGHTFALL_PORT in .env"))?;
                (
                    executable("mdbook"),
                    vec![
                        "serve".into(),
                        book.into(),
                        "--port".into(),
                        port.to_string(),
                    ],
                    Some(
                        r#"install mdBook as described under "Building the documentation" in CONTRIBUTING.md"#,
                    ),
                )
            }
        };
        Ok(ServiceCommand {
            label: format!("{program} {}", args.join(" ")),
            program,
            args,
            install_hint,
        })
    }
}

impl fmt::Display for Service {
    /// Writes the client-facing service name.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Service {
    type Err = ();

    /// Parses a client-facing service name; group selectors are not services.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Service::ALL
            .into_iter()
            .find(|service| service.name() == value)
            .ok_or(())
    }
}

/// A resolved command line for a service.
#[derive(Debug, Clone)]
pub struct ServiceCommand {
    pub program: String,
    pub args: Vec<String>,
    /// `program` and `args` joined, for logs and errors.
    pub label: String,
    /// How to install the program, shown when it can't be found.
    pub install_hint: Option<&'static str>,
}

/// Selectors that name a group of services, mapped to their members.
const SELECTORS: [(&str, &[Service]); 4] = [
    ("all", &Service::ALL),
    ("both", &[Service::Backend, Service::Ui]),
    ("docs", &[Service::DocsUser, Service::DocsDev]),
    ("senders", &[Service::ArtnetSender, Service::SacnSender]),
];

/// Expands one service name or group selector into its services, or `None`
/// when the name is neither.
pub fn resolve_target(target: &str) -> Option<Vec<Service>> {
    if let Some((_, members)) = SELECTORS.iter().find(|(name, _)| *name == target) {
        return Some(members.to_vec());
    }
    target.parse::<Service>().ok().map(|service| vec![service])
}

/// Expands several service names and selectors into services without
/// duplicates, in the order first named; unknown names are returned as errors.
pub fn resolve_targets<S: AsRef<str>>(targets: &[S]) -> Result<Vec<Service>, String> {
    let mut resolved = Vec::new();
    for target in targets {
        let target = target.as_ref().trim();
        let services = resolve_target(target)
            .ok_or_else(|| format!("services must contain only: {}", target_names().join(", ")))?;
        for service in services {
            if !resolved.contains(&service) {
                resolved.push(service);
            }
        }
    }
    Ok(resolved)
}

/// Every name a caller may pass as a service target: services, then selectors.
pub fn target_names() -> Vec<&'static str> {
    Service::ALL
        .iter()
        .map(|service| service.name())
        .chain(SELECTORS.iter().map(|(name, _)| *name))
        .collect()
}

/// Returns the platform's executable name for a tool found on `PATH`.
fn executable(name: &str) -> String {
    if !cfg!(windows) {
        return name.to_owned();
    }
    match name {
        "pnpm" => "pnpm.cmd".to_owned(),
        _ => format!("{name}.exe"),
    }
}

/// Copies string literals into owned arguments.
fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

/// Builds the environment for a service's child: the dashboard's environment
/// with the worktree's `.env` on top, plus backend defaults. The dashboard's
/// own checkout keeps its default data directory and runs no startup commands;
/// other backends idle at 5 fps unless their `.env` says otherwise.
pub fn child_env(
    service: Service,
    worktree_env: &HashMap<String, String>,
    is_dashboard_root: bool,
    sample_data: bool,
) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars().collect();
    env.extend(
        worktree_env
            .iter()
            .map(|(key, value)| (key.clone(), value.clone())),
    );
    if service != Service::Backend {
        return env;
    }
    let blank = |value: Option<&String>| value.is_none_or(|value| value.trim().is_empty());
    if is_dashboard_root {
        if blank(worktree_env.get("NIGHTFALL_DATA_DIR")) {
            env.insert("NIGHTFALL_DATA_DIR".into(), String::new());
        }
        env.insert("NIGHTFALL_STARTUP_CMDS".into(), String::new());
    } else if blank(env.get("NIGHTFALL_STARTUP_CMDS")) {
        env.insert("NIGHTFALL_STARTUP_CMDS".into(), "fps 5".into());
    }
    if sample_data {
        env.insert("NIGHTFALL_SAMPLE_DATA".into(), "1".into());
    }
    env
}

/// Turns a worktree path into a name safe to use in a log file name.
pub fn log_file_stem(worktree: &Path) -> String {
    let name = worktree
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut stem = String::with_capacity(name.len());
    let mut in_run = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') {
            stem.push(ch);
            in_run = false;
        } else if !in_run {
            stem.push('_');
            in_run = true;
        }
    }
    stem
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that a group selector expands to its members and that repeated
    /// names collapse to the first mention.
    #[test]
    fn resolves_selectors_without_duplicates() {
        let services = resolve_targets(&["ui", "both", "docs"]).unwrap();
        assert_eq!(
            services,
            vec![
                Service::Ui,
                Service::Backend,
                Service::DocsUser,
                Service::DocsDev
            ]
        );
        assert!(resolve_targets(&["nope"]).is_err());
    }

    /// Checks that ports follow NIGHTFALL_PORT plus each service's offset and
    /// that port-less services report none.
    #[test]
    fn derives_ports_from_env() {
        let env = HashMap::from([("NIGHTFALL_PORT".to_owned(), "3040".to_owned())]);
        assert_eq!(Service::Ui.port_from_env(&env), Some(3041));
        assert_eq!(Service::DocsDev.port_from_env(&env), Some(3043));
        assert_eq!(Service::Wasm.port_from_env(&env), None);
        assert_eq!(Service::Backend.port_from_env(&HashMap::new()), None);
    }

    /// Checks the backend defaults: other worktrees idle at 5 fps, the
    /// dashboard's own checkout runs no startup commands.
    #[test]
    fn applies_backend_defaults() {
        let env = child_env(Service::Backend, &HashMap::new(), false, true);
        assert_eq!(env["NIGHTFALL_STARTUP_CMDS"], "fps 5");
        assert_eq!(env["NIGHTFALL_SAMPLE_DATA"], "1");
        let root = child_env(Service::Backend, &HashMap::new(), true, false);
        assert_eq!(root["NIGHTFALL_STARTUP_CMDS"], "");
        assert_eq!(root["NIGHTFALL_DATA_DIR"], "");
    }

    /// Checks that unsafe file name characters collapse to one underscore.
    #[test]
    fn sanitizes_log_names() {
        assert_eq!(log_file_stem(Path::new("/a/feat x@y")), "feat_x_y");
    }

    /// Builds the parsed `.env` of a worktree whose backend listens on 3079.
    fn worktree_env() -> HashMap<String, String> {
        [
            ("NIGHTFALL_PORT", "3079"),
            ("NIGHTFALL_DATA_DIR", "/home/dev/worktree/data #1"),
            ("NIGHTFALL_STARTUP_CMDS", "fps 10"),
            ("PATH", "/extra:/usr/bin"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
    }

    /// Checks that every service's child gets the worktree's `.env` on top of
    /// the dashboard's environment, and the command each service runs.
    #[test]
    fn services_run_with_the_worktree_env() {
        let target = worktree_env();
        for service in Service::ALL {
            let env = child_env(service, &target, false, false);
            for (key, value) in &target {
                assert_eq!(env.get(key), Some(value), "{service} {key}");
            }
            let command = service.command(&env).unwrap();
            assert_eq!(
                command.label,
                format!("{} {}", command.program, command.args.join(" "))
            );
            let expected_program = match service {
                Service::Backend | Service::ArtnetSender | Service::SacnSender => "cargo",
                Service::DocsUser | Service::DocsDev => "mdbook",
                Service::Ui | Service::Wasm => "pnpm",
            };
            assert_eq!(command.program, executable(expected_program), "{service}");
        }
        for (service, book, port) in [
            (Service::DocsUser, "docs", "3081"),
            (Service::DocsDev, "docs/internal", "3082"),
        ] {
            let command = service.command(&target).unwrap();
            assert_eq!(command.args, ["serve", book, "--port", port]);
            assert!(
                command
                    .install_hint
                    .is_some_and(|hint| hint.contains("Building the documentation"))
            );
            let missing = service.command(&HashMap::new()).unwrap_err();
            assert_eq!(
                missing,
                format!("{service} needs a valid NIGHTFALL_PORT in .env")
            );
        }
    }

    /// Checks that a backend start fails when another program holds its port,
    /// names that program, and treats a Nightfall executable as the backend
    /// already running. Other services accept any program on their port.
    #[test]
    fn backend_start_fails_when_another_program_holds_its_port() {
        let holder = |name: &str| PortHolder {
            pid: 42,
            name: name.to_owned(),
        };
        let conflict = |holders: &[PortHolder]| Service::Backend.port_conflict(3030, holders);

        assert_eq!(
            conflict(&[holder("python3")]).as_deref(),
            Some("backend not started: port 3030 is in use by python3 (PID 42)")
        );
        assert_eq!(
            conflict(&[]).as_deref(),
            Some("backend not started: port 3030 is in use by a program the system doesn't name")
        );
        // Linux cuts executable names to 15 characters.
        assert_eq!(conflict(&[holder("nightfall-headl")]), None);
        assert_eq!(conflict(&[holder("Nightfall")]), None);
        assert_eq!(Service::Ui.port_conflict(3031, &[holder("python3")]), None);
    }

    /// Checks each service's port, including services without one and an
    /// unparseable `NIGHTFALL_PORT`.
    #[test]
    fn maps_every_service_to_its_port() {
        let target = worktree_env();
        let ports: Vec<_> = Service::ALL
            .iter()
            .map(|service| (service.name(), service.port_from_env(&target)))
            .collect();
        assert_eq!(
            ports,
            [
                ("backend", Some(3079)),
                ("ui", Some(3080)),
                ("wasm", None),
                ("artnet-sender", None),
                ("sacn-sender", None),
                ("docs-user", Some(3081)),
                ("docs-dev", Some(3082)),
            ]
        );
        let invalid = HashMap::from([("NIGHTFALL_PORT".to_owned(), "invalid".to_owned())]);
        assert_eq!(Service::DocsUser.port_from_env(&invalid), None);
    }

    /// Checks the dashboard's own checkout: it keeps a data directory its
    /// `.env` names, and otherwise blanks it so the backend uses its default.
    #[test]
    fn root_backend_keeps_only_its_own_data_dir() {
        let target = worktree_env();
        let root = child_env(Service::Backend, &target, true, false);
        assert_eq!(root["NIGHTFALL_DATA_DIR"], target["NIGHTFALL_DATA_DIR"]);
        assert_eq!(root["NIGHTFALL_STARTUP_CMDS"], "");
        let worktree = child_env(Service::Backend, &target, false, false);
        assert_eq!(worktree["NIGHTFALL_STARTUP_CMDS"], "fps 10");
    }
}
