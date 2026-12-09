// SPDX-License-Identifier: MPL-2.0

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

    /// Checks loopback acceptance, DNS-rebinding refusal and listed origins.
    #[test]
    fn checks_host_and_origin() {
        let guard = RequestGuard::new("127.0.0.1", "http://192.168.1.20:3031/");
        assert_eq!(guard.check(Some("127.0.0.1:4780"), None), None);
        assert_eq!(
            guard.check(Some("[::1]:4780"), Some("http://localhost:3031")),
            None
        );
        assert!(guard.check(Some("evil.example:4780"), None).is_some());
        assert!(
            guard
                .check(Some("localhost:4780"), Some("https://evil.example"))
                .is_some()
        );
        assert_eq!(
            guard.check(Some("192.168.1.20:4780"), Some("http://192.168.1.20:3031")),
            None
        );
        assert!(guard.check(None, None).is_some());
    }
}
