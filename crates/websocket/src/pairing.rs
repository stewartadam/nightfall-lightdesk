// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Pairing PIN that devices on the network must enter before they may control the backend.
//!
//! The engine picks a six-digit PIN at startup and keeps it for the whole app session, so a
//! phone that drops off Wi-Fi reconnects without being asked again. A correct PIN earns the
//! browser a random session token in an `HttpOnly` cookie, which it then sends with every
//! request and websocket upgrade on its own. Tokens live only in memory: restarting the app
//! or regenerating the PIN signs every device out.
//!
//! The one exception is the key a primary and its backup share, set with
//! [`set_backup_pair_key`]. The backup crate stores it with the backup role, so the two
//! computers stay paired with each other across restarts, role swaps and new PINs, until either
//! leaves the pair.
//!
//! Browsers on the operator's own computer never need the PIN; devices relayed by a local
//! dev proxy still do (see [`crate::origin::is_local_client`]). Static web UI
//! files stay public so a new device can load the page that asks for it; `/ws` and every
//! `/api` route except the pairing endpoint require a token. Plain HTTP exposes the PIN and
//! token to anyone watching the network, so this guards a trusted LAN against casual use,
//! not a hostile one.

use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, SocketAddr},
    sync::Mutex,
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};

use crate::{origin::is_local_client, websocket::AxumAppState};

/// Whether the requesting device must pair before it may control the backend.
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[typeshare::typeshare]
pub struct RemotePairingStatus {
    /// Whether the device connects from another computer and so needs the pairing PIN.
    pub required: bool,
    /// Whether the device may control the backend now, either because it is local or
    /// because it already paired during this app session.
    pub paired: bool,
}

/// Pairing PIN entered by a device on the network.
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[typeshare::typeshare]
pub struct RemotePairingAttempt {
    /// Digits the user typed or scanned.
    pub pin: String,
}

/// Pairing PIN shown to the operator on the computer running Nightfall.
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[typeshare::typeshare]
pub struct RemotePairingPin {
    /// Six-digit PIN other devices enter to pair for this app session.
    pub pin: String,
}

/// Unpaired callers can discover whether a PIN is required.
pub(crate) const PAIRING_STATUS: &str = "/devices/pairing/status";
/// Exchange a PIN for a temporary cookie, including during backup bootstrap.
pub const PAIRING_AUTHORIZE: &str = "/devices/pairing/authorize";

/// Prefix of routes any device on the network may read without pairing. They report facts
/// other Nightfall hosts need before pairing, such as a backup's role, and never control the
/// backend.
pub const PUBLIC_API_PREFIX: &str = "/api/public/";

/// Loopback-only endpoint that shows or regenerates the PIN for the operator.
pub(crate) const PAIRING_PIN_PATH: &str = "/devices/pairing/pin";
/// Rotate the PIN and terminate paired device sessions.
pub(crate) const REGENERATE_PIN: &str = "/devices/pairing/pin/regenerate";

/// Misses allowed from one address before it has to wait between attempts.
const FREE_ATTEMPTS: u32 = 5;

/// Longest wait imposed on an address that keeps entering wrong PINs.
const MAX_LOCKOUT: Duration = Duration::from_secs(300);

/// Addresses with recorded misses kept before expired entries are pruned.
const MAX_TRACKED_PEERS: usize = 1024;

/// Cookie lifetime; tokens die with the app session long before this.
const COOKIE_MAX_AGE_SECS: u64 = 60 * 60 * 24 * 365;

/// Wrong-PIN history of one network address.
#[derive(Debug, Default)]
struct Misses {
    count: u32,
    retry_at: Option<Instant>,
}

/// Mutable pairing state guarded by one lock.
#[derive(Debug)]
struct PairingState {
    pin: String,
    tokens: HashSet<String>,
    misses: HashMap<IpAddr, Misses>,
}

/// Outcome of a PIN submission.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PairingOutcome {
    /// The PIN matched; the device keeps this token for the rest of the app session.
    Paired(String),
    /// The PIN did not match.
    Incorrect,
    /// The address missed too often and must wait this long before trying again.
    RateLimited(Duration),
}

/// Session PIN, issued tokens and per-address miss counters.
#[derive(Debug)]
pub struct RemotePairing {
    cookie_name: String,
    state: Mutex<PairingState>,
}

impl RemotePairing {
    /// Creates pairing state with a fresh PIN for the backend listening on `port`.
    ///
    /// Browsers share cookies across ports of one host, so the cookie name carries the port
    /// to keep two Nightfall instances on one computer from overwriting each other's tokens.
    pub(crate) fn new(port: u16) -> Self {
        Self {
            cookie_name: format!("nightfall_pairing_{port}"),
            state: Mutex::new(PairingState {
                pin: random_pin(),
                tokens: HashSet::new(),
                misses: HashMap::new(),
            }),
        }
    }

    /// Returns the PIN devices must enter during this app session.
    pub(crate) fn pin(&self) -> String {
        self.state.lock().unwrap().pin.clone()
    }

    /// Replaces the PIN and forgets every issued token.
    ///
    /// Miss counters survive, so an address already throttled for guessing does not earn
    /// fresh attempts each time the operator replaces the PIN. Callers must close remote
    /// sessions afterwards; a websocket that registers after this returns re-checks its
    /// token and is refused.
    pub(crate) fn regenerate(&self) -> String {
        let pin = {
            let mut state = self.state.lock().unwrap();
            state.pin = random_pin();
            state.tokens.clear();
            state.pin.clone()
        };
        pin
    }

    /// Checks a PIN from `peer`, issuing a token on success and throttling repeated misses.
    pub(crate) fn attempt(&self, peer: IpAddr, pin: &str, now: Instant) -> PairingOutcome {
        let mut state = self.state.lock().unwrap();
        if let Some(retry_at) = state.misses.get(&peer).and_then(|misses| misses.retry_at)
            && retry_at > now
        {
            return PairingOutcome::RateLimited(retry_at - now);
        }
        if pin.trim() == state.pin {
            state.misses.remove(&peer);
            let token = uuid::Uuid::new_v4().simple().to_string();
            state.tokens.insert(token.clone());
            return PairingOutcome::Paired(token);
        }
        if state.misses.len() >= MAX_TRACKED_PEERS {
            state
                .misses
                .retain(|_, misses| misses.retry_at.is_some_and(|retry_at| retry_at > now));
        }
        let misses = state.misses.entry(peer).or_default();
        misses.count += 1;
        misses.retry_at = lockout(misses.count).map(|wait| now + wait);
        PairingOutcome::Incorrect
    }

    /// Returns whether `token` was issued during this app session and is still valid, or is the
    /// key this host shares with its backup or primary.
    pub(crate) fn token_valid(&self, token: Option<&str>) -> bool {
        token.is_some_and(|token| {
            is_backup_pair_key(token) || self.state.lock().unwrap().tokens.contains(token)
        })
    }

    /// Extracts this backend's pairing token from the request's `Cookie` headers.
    pub(crate) fn token_from(&self, headers: &HeaderMap) -> Option<String> {
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .find(|(name, _)| *name == self.cookie_name)
            .map(|(_, token)| token.to_string())
    }

    /// Builds the `Set-Cookie` value that stores `token` in the browser.
    ///
    /// `HttpOnly` keeps page scripts from reading it and `SameSite=Strict` keeps other sites
    /// from sending it. `Secure` is omitted because the LAN UI is served over plain HTTP.
    fn cookie(&self, token: &str) -> HeaderValue {
        HeaderValue::from_str(&format!(
            "{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={COOKIE_MAX_AGE_SECS}",
            self.cookie_name
        ))
        .expect("pairing cookie is plain ASCII")
    }
}

/// Picks a uniformly distributed six-digit PIN from the operating system's random source.
fn random_pin() -> String {
    format!("{:06}", uuid::Uuid::new_v4().as_u128() % 1_000_000)
}

/// The key a primary and its backup share, accepted like a pairing token. Kept outside
/// [`RemotePairing`] since the backup role, not the app session, owns it.
static BACKUP_PAIR_KEY: Mutex<Option<String>> = Mutex::new(None);

/// Replaces the key a primary and its backup share, or forgets it with `None`. Requests that
/// carry it in this backend's pairing cookie pass as paired, even after a restart or a new PIN.
pub fn set_backup_pair_key(key: Option<String>) {
    *BACKUP_PAIR_KEY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = key;
}

/// Returns the key this host shares with its backup or primary, if any.
pub fn backup_pair_key() -> Option<String> {
    BACKUP_PAIR_KEY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Returns whether `token` is the key this host shares with its backup or primary.
fn is_backup_pair_key(token: &str) -> bool {
    BACKUP_PAIR_KEY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_deref()
        == Some(token)
}

/// Returns how long an address must wait after its `count`th consecutive miss.
///
/// The first few misses are free so a typo costs nothing; after that the wait doubles with
/// every miss, from one second up to [`MAX_LOCKOUT`].
fn lockout(count: u32) -> Option<Duration> {
    let excess = count.checked_sub(FREE_ATTEMPTS)?;
    Some(Duration::from_secs(1_u64 << excess.min(16)).min(MAX_LOCKOUT))
}

/// Peer operations authenticate the remembered host and key in the feature handler.
#[derive(Debug, PartialEq, Eq)]
enum Access {
    Public,
    Peer,
    Local,
    Paired,
}

/// Match the entire method and path before granting an exception to device pairing.
fn access(method: &Method, path: &str) -> Access {
    if let Some(route) = path.strip_prefix(crate::routes::API_BASE) {
        return match (method, route) {
            (&Method::GET, PAIRING_STATUS | "/failover/status")
            | (&Method::POST, PAIRING_AUTHORIZE) => Access::Public,
            (&Method::POST, "/failover/step-down" | "/failover/unpair") => Access::Peer,
            (&Method::GET | &Method::HEAD, PAIRING_PIN_PATH) | (&Method::POST, REGENERATE_PIN) => {
                Access::Local
            }
            _ => Access::Paired,
        };
    }
    if path.starts_with(PUBLIC_API_PREFIX) {
        return Access::Public;
    }
    if path == "/ws" || path.starts_with("/ws/") || path == "/api" || path.starts_with("/api/") {
        Access::Paired
    } else {
        Access::Public
    }
}

/// Device authentication and PIN management failures.
#[typeshare::typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum PairingProblemCode {
    #[serde(rename = "pairing_required")]
    Required,
    #[serde(rename = "pairing.incorrect_pin")]
    IncorrectPin,
    #[serde(rename = "pairing.rate_limited")]
    RateLimited,
    #[serde(rename = "pairing.local_only")]
    LocalOnly,
}

impl crate::problem::ProblemCode for PairingProblemCode {
    /// Pair each public code with its only valid HTTP status.
    fn status(&self) -> StatusCode {
        match self {
            Self::Required | Self::IncorrectPin => StatusCode::UNAUTHORIZED,
            Self::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            Self::LocalOnly => StatusCode::FORBIDDEN,
        }
    }
}

/// Refuses remote requests to backend routes until the device has paired.
pub(crate) async fn require_pairing(
    State(state): State<AxumAppState>,
    request: Request,
    next: Next,
) -> Response {
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(peer)| *peer);
    let policy = access(request.method(), request.uri().path());
    if is_local_client(peer, request.headers(), request.uri())
        || matches!(policy, Access::Public | Access::Peer)
    {
        return next.run(request).await;
    }
    if policy == Access::Local {
        return operator_only();
    }
    if state
        .pairing
        .token_valid(state.pairing.token_from(request.headers()).as_deref())
    {
        return next.run(request).await;
    }
    let detail = "Enter the pairing PIN shown in Nightfall to control it from this device.";
    if crate::problem::version(request.uri().path()).is_some() {
        return crate::problem::ApiProblem::new(PairingProblemCode::Required, detail)
            .into_response();
    }
    (StatusCode::UNAUTHORIZED, detail).into_response()
}

/// Reports whether the requesting device must enter the PIN before connecting.
pub(crate) async fn pairing_status(
    State(state): State<AxumAppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let required = !is_local_client(Some(peer), &headers, &uri);
    let paired = !required
        || state
            .pairing
            .token_valid(state.pairing.token_from(&headers).as_deref());
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(RemotePairingStatus { required, paired }),
    )
        .into_response()
}

/// Checks a submitted PIN and, when it matches, stores a session token in the browser.
pub(crate) async fn submit_pairing_pin(
    State(state): State<AxumAppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(attempt): Json<RemotePairingAttempt>,
) -> Response {
    match state
        .pairing
        .attempt(peer.ip(), &attempt.pin, Instant::now())
    {
        PairingOutcome::Paired(token) => {
            tracing::info!(%peer, "Remote device paired");
            (
                StatusCode::NO_CONTENT,
                [
                    (header::SET_COOKIE, state.pairing.cookie(&token)),
                    (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
                ],
            )
                .into_response()
        }
        PairingOutcome::Incorrect => {
            tracing::debug!(%peer, "Remote pairing PIN rejected");
            crate::problem::ApiProblem::new(PairingProblemCode::IncorrectPin, "Incorrect PIN.")
                .into_response()
        }
        PairingOutcome::RateLimited(wait) => {
            let seconds = wait.as_secs_f64().ceil() as u64;
            (
                [(header::RETRY_AFTER, HeaderValue::from(seconds))],
                crate::problem::ApiProblem::new(
                    PairingProblemCode::RateLimited,
                    format!("Too many incorrect PINs. Try again in {seconds} s."),
                ),
            )
                .into_response()
        }
    }
}

/// Shows the PIN to the operator; other devices are refused.
pub(crate) async fn show_pairing_pin(
    State(state): State<AxumAppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if !is_local_client(Some(peer), &headers, &uri) {
        return operator_only();
    }
    pin_response(state.pairing.pin()).into_response()
}

/// Replaces the PIN and disconnects every paired device; other devices are refused.
pub(crate) async fn regenerate_pairing_pin(
    State(state): State<AxumAppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if !is_local_client(Some(peer), &headers, &uri) {
        return operator_only();
    }
    let pin = state.pairing.regenerate();
    crate::websocket::disconnect_remote_clients(&state.clients);
    tracing::info!("Remote pairing PIN regenerated; paired devices signed out");
    pin_response(pin)
}

/// Keep the operator's PIN out of HTTP caches on both display and rotation.
fn pin_response(pin: String) -> Response {
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(RemotePairingPin { pin }),
    )
        .into_response()
}

/// Response for PIN management attempted from another device.
fn operator_only() -> Response {
    crate::problem::ApiProblem::new(
        PairingProblemCode::LocalOnly,
        "The pairing PIN can only be managed on the computer running Nightfall.",
    )
    .into_response()
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    /// Address of a phone on the LAN used across tests.
    const PHONE: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50));

    /// A correct PIN issues a token that the cookie round-trips and validates.
    #[test]
    fn correct_pin_issues_a_cookie_token() {
        let pairing = RemotePairing::new(3030);
        let pin = pairing.pin();
        assert_eq!(pin.len(), 6);
        assert!(pin.chars().all(|digit| digit.is_ascii_digit()));
        let PairingOutcome::Paired(token) = pairing.attempt(PHONE, &pin, Instant::now()) else {
            panic!("correct PIN refused");
        };
        let cookie = pairing.cookie(&token);
        let cookie = cookie.to_str().unwrap();
        assert!(cookie.starts_with(&format!("nightfall_pairing_3030={token};")));
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));

        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            format!("theme=dark; nightfall_pairing_3030={token}")
                .parse()
                .unwrap(),
        );
        assert_eq!(
            pairing.token_from(&headers).as_deref(),
            Some(token.as_str())
        );
        assert!(pairing.token_valid(Some(&token)));
        assert!(!pairing.token_valid(Some("forged")));
        assert!(!pairing.token_valid(None));
    }

    /// A cookie issued by another Nightfall instance on the same host is ignored.
    #[test]
    fn cookie_name_is_scoped_to_the_port() {
        let pairing = RemotePairing::new(3030);
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            "nightfall_pairing_3040=abc".parse().unwrap(),
        );
        assert_eq!(pairing.token_from(&headers), None);
    }

    /// Typos are free at first, then each miss doubles the wait, and a correct PIN after
    /// the wait clears the history.
    #[test]
    fn repeated_misses_are_throttled() {
        let pairing = RemotePairing::new(3030);
        let pin = pairing.pin();
        let wrong = if pin == "000000" { "000001" } else { "000000" };
        let start = Instant::now();
        for _ in 1..FREE_ATTEMPTS {
            assert_eq!(
                pairing.attempt(PHONE, wrong, start),
                PairingOutcome::Incorrect
            );
        }
        assert_eq!(
            pairing.attempt(PHONE, wrong, start),
            PairingOutcome::Incorrect
        );
        assert_eq!(
            pairing.attempt(PHONE, &pin, start),
            PairingOutcome::RateLimited(Duration::from_secs(1))
        );
        let other = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 51));
        assert!(matches!(
            pairing.attempt(other, &pin, start),
            PairingOutcome::Paired(_)
        ));
        let later = start + Duration::from_secs(1);
        assert_eq!(
            pairing.attempt(PHONE, wrong, later),
            PairingOutcome::Incorrect
        );
        assert_eq!(
            pairing.attempt(PHONE, &pin, later),
            PairingOutcome::RateLimited(Duration::from_secs(2))
        );
        let after_wait = later + Duration::from_secs(2);
        assert!(matches!(
            pairing.attempt(PHONE, &pin, after_wait),
            PairingOutcome::Paired(_)
        ));
        assert_eq!(
            pairing.attempt(PHONE, wrong, after_wait),
            PairingOutcome::Incorrect
        );
    }

    /// The wait grows exponentially and stops at the cap.
    #[test]
    fn lockout_is_capped() {
        assert_eq!(lockout(FREE_ATTEMPTS - 1), None);
        assert_eq!(lockout(FREE_ATTEMPTS), Some(Duration::from_secs(1)));
        assert_eq!(lockout(FREE_ATTEMPTS + 3), Some(Duration::from_secs(8)));
        assert_eq!(lockout(FREE_ATTEMPTS + 40), Some(MAX_LOCKOUT));
    }

    /// The key shared with a backup passes as paired until it is forgotten, and a new PIN, which
    /// signs every device out, keeps it.
    #[test]
    fn backup_pair_key_passes_until_forgotten() {
        let pairing = RemotePairing::new(3030);
        assert!(!pairing.token_valid(Some("pair-key")));
        set_backup_pair_key(Some("pair-key".into()));
        assert!(pairing.token_valid(Some("pair-key")));
        set_backup_pair_key(None);
        assert!(!pairing.token_valid(Some("pair-key")));
        set_backup_pair_key(Some("pair-key".into()));
        pairing.regenerate();
        assert!(pairing.token_valid(Some("pair-key")));
        set_backup_pair_key(None);
    }

    /// Regenerating the PIN signs out every paired device.
    #[test]
    fn regenerating_revokes_tokens() {
        let pairing = RemotePairing::new(3030);
        let PairingOutcome::Paired(token) = pairing.attempt(PHONE, &pairing.pin(), Instant::now())
        else {
            panic!("correct PIN refused");
        };
        let old_pin = pairing.pin();
        let new_pin = pairing.regenerate();
        assert_eq!(pairing.pin(), new_pin);
        assert!(!pairing.token_valid(Some(&token)));
        if new_pin != old_pin {
            assert_eq!(
                pairing.attempt(PHONE, &old_pin, Instant::now()),
                PairingOutcome::Incorrect
            );
        }
    }

    /// Only backend routes other than the pairing endpoint and public routes are gated.
    #[test]
    fn gate_covers_backend_routes_only() {
        for path in ["/ws", "/api/showfiles", "/api", "/api/pairing"] {
            assert_eq!(access(&Method::GET, path), Access::Paired, "{path}");
        }
        for path in [
            "/",
            "/index.html",
            "/assets/index-abc.js",
            "/cues",
            "/api/public/backup/status",
        ] {
            assert_eq!(access(&Method::GET, path), Access::Public, "{path}");
        }
    }

    /// Similar names and other methods must never inherit bootstrap or peer access.
    #[test]
    fn versioned_exceptions_are_exact() {
        use crate::routes::api_path;
        for (method, path, expected) in [
            (Method::GET, "/devices/pairing/status", Access::Public),
            (Method::POST, "/devices/pairing/authorize", Access::Public),
            (Method::GET, "/devices/pairing/pin", Access::Local),
            (
                Method::POST,
                "/devices/pairing/pin/regenerate",
                Access::Local,
            ),
            (Method::POST, "/failover/unpair", Access::Peer),
            (Method::POST, "/failover/step-down", Access::Peer),
            (Method::GET, "/failover/status", Access::Public),
            (Method::POST, "/failover/status", Access::Paired),
            (Method::GET, "/failover/status/extra", Access::Paired),
            (Method::GET, "/public/foo", Access::Paired),
            (Method::POST, "/failover/pair", Access::Paired),
        ] {
            assert_eq!(access(&method, &api_path(path)), expected, "{path}");
        }
    }
}
