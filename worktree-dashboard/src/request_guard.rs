// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Refuses requests a web page in the same browser could forge. The API creates
//! and deletes worktrees and kills processes, so the `Host` header must name
//! this machine (stopping DNS rebinding) and any `Origin` must be a loopback
//! origin or one the user listed.

use std::collections::HashSet;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// Hostnames that always name this machine.
const LOOPBACK_HOSTNAMES: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];

/// The hosts and origins the dashboard accepts.
#[derive(Debug, Clone)]
pub struct RequestGuard {
    hosts: HashSet<String>,
    origins: HashSet<String>,
}

impl RequestGuard {
    /// Accepts loopback names, the listen address, and the hosts of the origins
    /// in `NIGHTFALL_WORKTREE_DASHBOARD_ALLOWED_ORIGINS` (comma-separated).
    pub fn new(listen_host: &str, allowed_origins: &str) -> Self {
        let origins: HashSet<String> = allowed_origins
            .split(',')
            .map(|origin| origin.trim().trim_end_matches('/').to_owned())
            .filter(|origin| !origin.is_empty())
            .collect();
        let mut hosts: HashSet<String> = LOOPBACK_HOSTNAMES
            .iter()
            .map(|host| (*host).to_owned())
            .collect();
        hosts.extend(hostname_from_authority(&bracket_ipv6(listen_host)));
        hosts.extend(
            origins
                .iter()
                .filter_map(|origin| hostname_from_origin(origin)),
        );
        Self { hosts, origins }
    }

    /// Returns why a request is refused, or `None` when it may proceed.
    pub fn check(&self, host: Option<&str>, origin: Option<&str>) -> Option<String> {
        let hostname = host.and_then(hostname_from_authority);
        if !hostname.is_some_and(|hostname| self.hosts.contains(&hostname)) {
            return Some(format!("Host not allowed: {}", host.unwrap_or("(none)")));
        }
        let origin = origin?;
        if self.origins.contains(origin)
            || hostname_from_origin(origin)
                .is_some_and(|hostname| LOOPBACK_HOSTNAMES.contains(&hostname.as_str()))
        {
            return None;
        }
        Some(format!(
            "Origin not allowed: {origin}. Add it to NIGHTFALL_WORKTREE_DASHBOARD_ALLOWED_ORIGINS to permit it."
        ))
    }
}

/// Axum middleware applying the guard to every request before routing.
pub async fn enforce(State(guard): State<RequestGuard>, request: Request, next: Next) -> Response {
    let headers: &HeaderMap = request.headers();
    let text = |name| {
        headers
            .get(name)
            .and_then(|value: &header::HeaderValue| value.to_str().ok())
    };
    if let Some(reason) = guard.check(text(header::HOST), text(header::ORIGIN)) {
        return (StatusCode::FORBIDDEN, reason).into_response();
    }
    next.run(request).await
}

/// Wraps a bare IPv6 listen address in brackets so it parses as an authority.
fn bracket_ipv6(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

/// Extracts the lowercased hostname from a `host[:port]` authority, keeping
/// IPv6 brackets as browsers send them.
fn hostname_from_authority(authority: &str) -> Option<String> {
    let authority = authority.trim().to_ascii_lowercase();
    if authority.is_empty() || authority.contains(['/', '@', ' ']) {
        return None;
    }
    if authority.starts_with('[') {
        let end = authority.find(']')?;
        return Some(authority[..=end].to_owned());
    }
    let hostname = authority.split(':').next()?;
    (!hostname.is_empty()).then(|| hostname.to_owned())
}

/// Extracts the lowercased hostname from an origin such as `http://host:port`.
fn hostname_from_origin(origin: &str) -> Option<String> {
    let (_, rest) = origin.split_once("://")?;
    hostname_from_authority(rest.split('/').next()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A guard listening on the IPv4 loopback that also allows one listed origin.
    fn guard() -> RequestGuard {
        RequestGuard::new("127.0.0.1", "https://dash.example.test")
    }

    /// Checks that clients without an Origin, such as `wt service`, pass when
    /// they address this machine.
    #[test]
    fn local_clients_without_origin_pass() {
        let guard = guard();
        for host in [
            "127.0.0.1:4780",
            "localhost:4780",
            "[::1]:4780",
            "LOCALHOST",
        ] {
            assert_eq!(guard.check(Some(host), None), None, "{host}");
        }
    }

    /// Checks that a Host naming another machine, as after DNS rebinding, or
    /// no Host at all is refused.
    #[test]
    fn rebound_or_missing_host_is_refused() {
        let guard = guard();
        assert_eq!(
            guard.check(Some("evil.example.com:4780"), None).as_deref(),
            Some("Host not allowed: evil.example.com:4780")
        );
        assert!(guard.check(None, None).is_some());
        assert!(guard.check(Some(""), None).is_some());
    }

    /// Checks that remote, opaque and look-alike origins are refused even on a local Host.
    #[test]
    fn remote_or_opaque_origin_is_refused() {
        let guard = guard();
        let host = Some("127.0.0.1:4780");
        let remote = guard.check(host, Some("https://evil.example.com")).unwrap();
        assert!(remote.contains("NIGHTFALL_WORKTREE_DASHBOARD_ALLOWED_ORIGINS"));
        for origin in [
            "null",
            "http://localhost.evil.com",
            "https://dash.example.test.evil.com",
        ] {
            assert!(guard.check(host, Some(origin)).is_some(), "{origin}");
        }
    }

    /// Checks that loopback origins always pass, and that a listed origin
    /// passes along with its hostname as Host.
    #[test]
    fn loopback_and_listed_origins_pass() {
        let guard = guard();
        let host = Some("127.0.0.1:4780");
        for origin in [
            "http://localhost:3031",
            "http://[::1]:3031",
            "https://dash.example.test",
        ] {
            assert_eq!(guard.check(host, Some(origin)), None, "{origin}");
        }
        assert_eq!(guard.check(Some("dash.example.test:4780"), None), None);
    }

    /// Checks that the address the dashboard listens on is accepted as Host,
    /// including a bare IPv6 address.
    #[test]
    fn listen_address_is_accepted_as_host() {
        let lan = RequestGuard::new("192.168.1.20", "");
        assert_eq!(lan.check(Some("192.168.1.20:4780"), None), None);
        assert!(lan.check(Some("192.168.1.21:4780"), None).is_some());
        let ipv6 = RequestGuard::new("fd00::20", "");
        assert_eq!(ipv6.check(Some("[fd00::20]:4780"), None), None);
    }

    /// Checks that the origin list is split and trimmed, dropping trailing
    /// slashes and blank entries.
    #[test]
    fn trims_allowed_origins() {
        let guard = RequestGuard::new("127.0.0.1", " http://a.test/, ,http://b.test ");
        let mut origins: Vec<_> = guard.origins.iter().cloned().collect();
        origins.sort();
        assert_eq!(origins, ["http://a.test", "http://b.test"]);
        assert!(RequestGuard::new("127.0.0.1", "").origins.is_empty());
    }
}
