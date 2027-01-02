// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! HTTP routes for the GDTF Share account, fixture search and installs.
//!
//! `GET /gdtf-share/account` reads the status, `POST /gdtf-share/account/sign-in` signs in with a JSON
//! `{ user, password }` body, and `POST /gdtf-share/account/sign-out` signs out. Both
//! changes use `POST` so they pass the backend's CORS method list from the desktop shell.
//! Account changes are limited to the computer running Nightfall: the password never
//! crosses the network to the engine, and another device cannot remove an account it
//! cannot restore.
//!
//! `GET /gdtf-share/fixtures?query=` searches the saved fixture list,
//! `POST /gdtf-share/fixtures/refresh` fetches it again,
//! `POST /gdtf-share/fixtures/match` looks fixture types up by name, and
//! `POST /gdtf-share/fixtures/{rid}/install` downloads a revision into the fixture
//! library, streaming its progress. `GET /gdtf-share/fixtures/updates` lists newer revisions
//! from the engine inventory. Any paired device may search, install and check
//! for updates, as it may upload fixtures.

use std::{
    convert::Infallible,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use axum::{
    Json,
    body::Body,
    extract::{ConnectInfo, Path, Query, State},
    http::{HeaderMap, StatusCode, Uri, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use nightfall_websocket::prelude::{ApiProblem, HttpRouteRegistry, is_local_client};
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::account::{AccountError, GdtfShareAccount, GdtfShareAccountStatus};
use crate::catalog::{
    GdtfShareCatalog, GdtfShareMatch, GdtfShareMatchRequest, GdtfShareMatches,
    GdtfShareSearchResults,
};
use crate::client::ShareError;
use crate::credentials::Credentials;
use crate::install::{
    GdtfShareDownloadProgress, GdtfShareInstallEvent, GdtfShareInstallFailure, install,
};
use crate::updates::{
    GdtfShareUpdates, INSTALLS_FILE_NAME, InstalledRevisions, Inventory, find_updates,
};

/// Account and catalog errors from the host's GDTF Share integration.
#[typeshare::typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum GdtfShareProblemCode {
    #[serde(rename = "gdtf_share.signed_out")]
    SignedOut,
    #[serde(rename = "gdtf_share.managed")]
    Managed,
    #[serde(rename = "gdtf_share.upstream")]
    Upstream,
    #[serde(rename = "gdtf_share.storage")]
    Storage,
    #[serde(rename = "gdtf_share.local_only")]
    LocalOnly,
    #[serde(rename = "gdtf_share.credentials")]
    Credentials,
    #[serde(rename = "gdtf_share.worker")]
    Worker,
    #[serde(rename = "gdtf_share.fixture_missing")]
    FixtureMissing,
}

impl nightfall_websocket::prelude::ProblemCode for GdtfShareProblemCode {
    /// Pair each public code with its only valid HTTP status.
    fn status(&self) -> StatusCode {
        match self {
            Self::SignedOut => StatusCode::PRECONDITION_REQUIRED,
            Self::Managed => StatusCode::CONFLICT,
            Self::Upstream => StatusCode::BAD_GATEWAY,
            Self::Storage | Self::Worker => StatusCode::INTERNAL_SERVER_ERROR,
            Self::LocalOnly => StatusCode::FORBIDDEN,
            Self::Credentials => StatusCode::UNPROCESSABLE_ENTITY,
            Self::FixtureMissing => StatusCode::NOT_FOUND,
        }
    }
}

/// Account status without credentials.
const ACCOUNT_PATH: &str = "/gdtf-share/account";
/// Path that signs the account out.
const SIGN_OUT_PATH: &str = "/gdtf-share/account/sign-out";
/// Path that searches the fixture list.
const FIXTURES_PATH: &str = "/gdtf-share/fixtures";
/// Path that fetches the fixture list again.
const REFRESH_PATH: &str = "/gdtf-share/fixtures/refresh";
/// Path that looks fixture types up by manufacturer and fixture name.
const MATCH_PATH: &str = "/gdtf-share/fixtures/match";
/// Path that installs one revision into the fixture library.
const INSTALL_PATH: &str = "/gdtf-share/fixtures/{rid}/install";
/// Path that lists newer revisions of library files.
const UPDATES_PATH: &str = "/gdtf-share/fixtures/updates";

/// A failed request: its status code and a message the UI shows as is.
type RouteError = ApiProblem<GdtfShareProblemCode>;

/// Local sign-in action.
const SIGN_IN_PATH: &str = "/gdtf-share/account/sign-in";

/// Where GDTF Share data lives on the computer running Nightfall.
pub struct GdtfShareFolders {
    /// The saved fixture list.
    pub catalog_file: PathBuf,
    /// The fixture library folder installs are saved in.
    pub library_dir: PathBuf,
}

/// Everything the routes share.
#[derive(Clone)]
pub(crate) struct GdtfShare {
    inventory: Inventory,
    pub(crate) account: Arc<GdtfShareAccount>,
    pub(crate) catalog: Arc<GdtfShareCatalog>,
    pub(crate) library_dir: Arc<PathBuf>,
    pub(crate) installs: Arc<InstalledRevisions>,
}

impl GdtfShare {
    /// Assembles the route state around `account` and the folders in `folders`.
    ///
    /// The install record is saved next to the fixture list.
    pub(crate) fn new(account: GdtfShareAccount, folders: GdtfShareFolders) -> Self {
        let installs_file = folders.catalog_file.with_file_name(INSTALLS_FILE_NAME);
        Self {
            inventory: Inventory::default(),
            account: Arc::new(account),
            installs: Arc::new(InstalledRevisions::new(
                installs_file,
                folders.library_dir.clone(),
            )),
            catalog: Arc::new(GdtfShareCatalog::new(folders.catalog_file)),
            library_dir: Arc::new(folders.library_dir),
        }
    }
}

/// Registers the GDTF Share routes against the real GDTF Share API, remembering the sign-in in
/// the system keychain when `system_keychain` is set and in memory otherwise.
pub fn register_routes(
    registry: &mut HttpRouteRegistry,
    folders: GdtfShareFolders,
    system_keychain: bool,
    inventory: Inventory,
) {
    match GdtfShareAccount::new(system_keychain) {
        Ok(account) => {
            let mut share = GdtfShare::new(account, folders);
            share.inventory = inventory;
            for (path, routes) in routes(share) {
                registry.register_api(path, routes);
            }
        }
        Err(error) => tracing::error!(%error, "GDTF Share is unavailable"),
    }
}

/// Builds every route around `share`, keyed by path.
fn routes(share: GdtfShare) -> [(&'static str, axum::routing::MethodRouter); 8] {
    [
        (ACCOUNT_PATH, get(status).with_state(share.clone())),
        (SIGN_IN_PATH, post(sign_in).with_state(share.clone())),
        (SIGN_OUT_PATH, post(sign_out).with_state(share.clone())),
        (FIXTURES_PATH, get(search).with_state(share.clone())),
        (REFRESH_PATH, post(refresh).with_state(share.clone())),
        (MATCH_PATH, post(match_names).with_state(share.clone())),
        (
            INSTALL_PATH,
            post(install_fixture).with_state(share.clone()),
        ),
        (UPDATES_PATH, get(check_updates).with_state(share)),
    ]
}

/// Maps an account failure to the problem code and message clients receive.
fn account_failure(error: AccountError) -> (GdtfShareProblemCode, String) {
    let code = match &error {
        AccountError::Share(ShareError::Rejected(_)) => GdtfShareProblemCode::Credentials,
        AccountError::Share(_) => GdtfShareProblemCode::Upstream,
        AccountError::ManagedByEnvironment => GdtfShareProblemCode::Managed,
        AccountError::SignedOut => GdtfShareProblemCode::SignedOut,
        AccountError::Keychain(_) | AccountError::Storage(_) => GdtfShareProblemCode::Storage,
    };
    let message = match error {
        AccountError::Keychain(_) => "Could not update the system keychain.".to_owned(),
        AccountError::Storage(_) => {
            "Could not save the GDTF Share data on this computer.".to_owned()
        }
        AccountError::Share(ShareError::Network(_)) => "Could not reach GDTF Share.".to_owned(),
        AccountError::Share(ShareError::Protocol(_)) => {
            "GDTF Share sent an unexpected response.".to_owned()
        }
        _ => error.to_string(),
    };
    (code, message)
}

/// Keep account actions and streamed install failures consistent.
fn route_error(error: AccountError) -> RouteError {
    let (code, message) = account_failure(error);
    ApiProblem::new(code, message)
}

/// Refuses account changes from other devices, including ones relayed by a local proxy.
fn require_local(peer: SocketAddr, headers: &HeaderMap, uri: &Uri) -> Result<(), RouteError> {
    if is_local_client(Some(peer), headers, uri) {
        return Ok(());
    }
    Err(ApiProblem::new(
        GdtfShareProblemCode::LocalOnly,
        "Change the GDTF Share account on the computer running Nightfall.".to_string(),
    ))
}

/// Returns the account status without contacting GDTF Share.
async fn status(State(share): State<GdtfShare>) -> Json<GdtfShareAccountStatus> {
    Json(share.account.status().await)
}

/// Signs in with the posted credentials, for requests from the computer running Nightfall.
async fn sign_in(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: Uri,
    State(share): State<GdtfShare>,
    Json(credentials): Json<Credentials>,
) -> Result<Json<GdtfShareAccountStatus>, RouteError> {
    require_local(peer, &headers, &uri)?;
    let credentials = Credentials {
        user: credentials.user.trim().to_string(),
        password: credentials.password,
    };
    if credentials.user.is_empty() || credentials.password.is_empty() {
        return Err(ApiProblem::new(
            GdtfShareProblemCode::Credentials,
            "Enter your GDTF Share username and password.".to_string(),
        ));
    }
    share
        .account
        .sign_in(credentials)
        .await
        .map(Json)
        .map_err(route_error)
}

/// Signs out and forgets the saved account, for requests from the computer running Nightfall.
async fn sign_out(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: Uri,
    State(share): State<GdtfShare>,
) -> Result<Json<GdtfShareAccountStatus>, RouteError> {
    require_local(peer, &headers, &uri)?;
    share
        .account
        .sign_out()
        .await
        .map(Json)
        .map_err(route_error)
}

/// Query parameters of a search.
#[derive(Deserialize)]
struct SearchParams {
    #[serde(default)]
    query: String,
}

/// Searches the saved fixture list, fetching it first when there is none.
///
/// A list older than a day is searched as is while a newer one is fetched in the
/// background. Searching needs a signed-in account even when a list is saved.
async fn search(
    State(share): State<GdtfShare>,
    Query(params): Query<SearchParams>,
) -> Result<Json<GdtfShareSearchResults>, RouteError> {
    if !share.account.is_signed_in().await {
        return Err(route_error(AccountError::SignedOut));
    }
    let (catalog, stale) = share
        .catalog
        .for_search(&share.account)
        .await
        .map_err(route_error)?;
    if stale {
        share
            .catalog
            .refresh_in_background(share.account.clone(), catalog.fetched_at());
    }
    let results = tokio::task::spawn_blocking(move || catalog.search(&params.query))
        .await
        .map_err(|_| {
            ApiProblem::new(
                GdtfShareProblemCode::Worker,
                "Could not check GDTF Share fixtures.",
            )
        })?;
    Ok(Json(results))
}

/// Looks each posted name up in the fixture list, answering the newest revision listed under
/// it or none, in request order.
///
/// Signed in, this uses the list as a search does, fetching it when none is saved. Signed
/// out, it uses the saved list alone, so a rig import can still say which missing fixture
/// types GDTF Share has before the user signs in to install them; with no saved list every
/// answer is none.
async fn match_names(
    State(share): State<GdtfShare>,
    Json(request): Json<GdtfShareMatchRequest>,
) -> Result<Json<GdtfShareMatches>, RouteError> {
    let catalog = if share.account.is_signed_in().await {
        let (catalog, stale) = share
            .catalog
            .for_search(&share.account)
            .await
            .map_err(route_error)?;
        if stale {
            share
                .catalog
                .refresh_in_background(share.account.clone(), catalog.fetched_at());
        }
        Some(catalog)
    } else {
        share.catalog.current().await
    };
    let matches = request
        .fixtures
        .iter()
        .map(|name| GdtfShareMatch {
            fixture: catalog
                .as_ref()
                .and_then(|catalog| catalog.find(&name.manufacturer, &name.fixture))
                .cloned(),
        })
        .collect();
    Ok(Json(GdtfShareMatches { matches }))
}

/// Fetches the fixture list again now, and returns its size and fetch time.
async fn refresh(
    State(share): State<GdtfShare>,
) -> Result<Json<GdtfShareSearchResults>, RouteError> {
    let older_than = share
        .catalog
        .current()
        .await
        .map_or(0, |catalog| catalog.fetched_at());
    let catalog = share
        .catalog
        .fetch(&share.account, Some(older_than))
        .await
        .map_err(route_error)?;
    Ok(Json(catalog.summary()))
}

/// Downloads revision `rid` into the fixture library, streaming its progress.
///
/// The reply is newline-delimited JSON: [`GdtfShareInstallEvent::Progress`] lines as the
/// download arrives, then one `Installed` or `Failed` line. A revision missing from the
/// list or a signed-out account is refused with an error status before streaming starts.
/// The install finishes even if the device that asked goes away.
async fn install_fixture(
    State(share): State<GdtfShare>,
    Path(rid): Path<u32>,
) -> Result<Response, RouteError> {
    if !share.account.is_signed_in().await {
        return Err(route_error(AccountError::SignedOut));
    }
    let fixture = share
        .catalog
        .current()
        .await
        .and_then(|catalog| catalog.revision(rid).cloned())
        .ok_or_else(|| {
            ApiProblem::new(
                GdtfShareProblemCode::FixtureMissing,
                "This fixture is not in the GDTF Share list; search again to refresh it."
                    .to_string(),
            )
        })?;
    let (events, receiver) = mpsc::unbounded_channel::<GdtfShareInstallEvent>();
    tokio::spawn(async move {
        let last_step = AtomicU32::new(u32::MAX);
        // Streams one progress line per step, so a large archive sends a hundred lines at
        // most rather than one per chunk.
        let report = |progress: GdtfShareDownloadProgress| {
            let step = progress.step();
            if last_step.swap(step, Ordering::Relaxed) != step {
                let _ = events.send(GdtfShareInstallEvent::Progress(progress));
            }
        };
        let outcome = match install(&share.account, &share.library_dir, &fixture, &report).await {
            Ok(installed) => {
                share
                    .installs
                    .record(installed.asset_etag.clone(), rid)
                    .await;
                GdtfShareInstallEvent::Installed(installed)
            }
            Err(error) => {
                let (code, message) = account_failure(error);
                tracing::warn!(
                    rid,
                    message,
                    "GDTF Share install failed, sending a failure event"
                );
                GdtfShareInstallEvent::Failed(GdtfShareInstallFailure {
                    message,
                    signed_out: code == GdtfShareProblemCode::SignedOut,
                })
            }
        };
        let _ = events.send(outcome);
    });
    // Writes each event as one JSON line until the install task drops its sender.
    let lines = futures_util::stream::unfold(receiver, |mut receiver| async move {
        let event = receiver.recv().await?;
        let mut line = serde_json::to_vec(&event).unwrap_or_default();
        line.push(b'\n');
        Some((Ok::<_, Infallible>(line), receiver))
    });
    Ok((
        [(CONTENT_TYPE, "application/x-ndjson")],
        Body::from_stream(lines),
    )
        .into_response())
}

/// Lists newer GDTF Share revisions of the active library files.
///
/// Checks against the saved list, fetching it first when there is none, and fetches a
/// stale one again in the background, as searches do. Without a signed-in account there is
/// nothing to install updates with, so none are listed.
async fn check_updates(
    State(share): State<GdtfShare>,
) -> Result<Json<GdtfShareUpdates>, RouteError> {
    let fixtures = share.inventory.snapshot();
    if !share.account.is_signed_in().await {
        return Ok(Json(GdtfShareUpdates {
            updates: Vec::new(),
            listed: Vec::new(),
        }));
    }
    let (catalog, stale) = share
        .catalog
        .for_search(&share.account)
        .await
        .map_err(route_error)?;
    if stale {
        share
            .catalog
            .refresh_in_background(share.account.clone(), catalog.fetched_at());
    }
    let installs = share.installs.rids().await;
    let updates = tokio::task::spawn_blocking(move || find_updates(&catalog, &installs, &fixtures))
        .await
        .map_err(|_| {
            ApiProblem::new(
                GdtfShareProblemCode::Worker,
                "Could not check GDTF Share fixtures.",
            )
        })?;
    Ok(Json(updates))
}

/// Wraps every route in a router, for tests that call them directly.
#[cfg(test)]
pub(crate) fn test_router(share: GdtfShare) -> axum::Router {
    routes(share)
        .into_iter()
        .fold(axum::Router::new(), |router, (path, routes)| {
            router.route(&nightfall_websocket::prelude::api_path(path), routes)
        })
}

#[cfg(test)]
mod tests;
