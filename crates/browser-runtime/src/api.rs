// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The desktop app's showfile and fixture resource HTTP routes, answered inside the demo engine.
//!
//! The demo has no web server. A service worker catches the web UI's `/api` requests and the
//! engine worker hands each one to [`BrowserEngine::handle_api_request_core`], which answers it
//! with the same showfile and fixture library code the desktop routes call, against the engine's browser-backed
//! file tree.

use std::collections::HashMap;
use std::path::Path;

use nightfall_engine::prelude::RuntimeCapabilities;
use nightfall_fixture_library::resources::{
    IMMUTABLE_CACHE_CONTROL, IndexedArchives, MESH_ROUTE_PREFIX, WHEEL_MEDIA_ROUTE_PREFIX,
    archive_route_resource,
};
use nightfall_showfile_storage::api::{
    BOARD_IMAGE_CACHE_CONTROL, BOARD_IMAGE_CONTENT_SECURITY_POLICY, BoardImageUploadResponse,
    EXPORT_WARNINGS_HEADER, NO_STORE, ShowfileExportRequest, ShowfileResourceKind,
    available_showfile_draft, available_showfiles, export_showfile_zip, resolve_showfile_resource,
};
use nightfall_showfile_storage::board_images::store_uploaded_board_image;
use nightfall_showfile_storage::paths::{show_data_dir_path, validate_new_showfile_name};
use serde::{Deserialize, Serialize};

use crate::{BrowserEngine, demo_storage};

/// One request as the service worker passes it on, without its body.
#[derive(Debug, Deserialize)]
pub struct ApiRequestHead {
    /// HTTP method, such as `GET`.
    pub method: String,
    /// Percent-decoded path starting at `/api/`.
    pub path: String,
    /// Decoded query parameters.
    #[serde(default)]
    pub query: HashMap<String, String>,
    /// `Range` header, so audio players can read part of a file.
    #[serde(default)]
    pub range: Option<String>,
}

/// Status and headers of an answer, sent back ahead of its body.
#[derive(Debug, Serialize)]
pub struct ApiResponseHead {
    /// HTTP status code.
    pub status: u16,
    /// Header names and values.
    pub headers: Vec<(String, String)>,
}

/// A complete answer to one request.
#[derive(Debug)]
pub struct ApiResponse {
    /// Status and headers.
    pub head: ApiResponseHead,
    /// Body bytes.
    pub body: Vec<u8>,
}

impl ApiResponse {
    /// Builds an answer with no headers beyond the ones given.
    fn new(status: u16, headers: &[(&str, &str)], body: Vec<u8>) -> Self {
        Self {
            head: ApiResponseHead {
                status,
                headers: headers
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                    .collect(),
            },
            body,
        }
    }

    /// Builds an uncached plain-text error answer, as the desktop routes send.
    fn error(status: u16, message: impl Into<String>) -> Self {
        Self::new(
            status,
            &[
                ("content-type", "text/plain; charset=utf-8"),
                ("cache-control", NO_STORE),
            ],
            message.into().into_bytes(),
        )
    }

    /// Builds a JSON answer from `value`, or a 500 when it cannot be encoded.
    fn json(value: &impl Serialize) -> Self {
        match serde_json::to_vec(value) {
            Ok(body) => Self::new(200, &[("content-type", "application/json")], body),
            Err(error) => Self::error(500, format!("Unable to encode the response: {error}")),
        }
    }
}

impl BrowserEngine {
    /// Answers one request to the showfile or fixture resource routes the desktop app serves
    /// over HTTP.
    ///
    /// Routes that read or change the open show work only when the engine runs on browser
    /// storage; otherwise they report that no show folder is open, and fixture resources are
    /// unavailable. Any other path gets a 404, since the demo serves no other routes.
    pub fn handle_api_request_core(&mut self, head: &ApiRequestHead, body: &[u8]) -> ApiResponse {
        if let Some(route) = head.path.strip_prefix("/api/demo/") {
            return self.demo_storage_request(&head.method, route);
        }
        let Some(route) = head.path.strip_prefix("/api/showfiles") else {
            return self.fixture_resource(head).unwrap_or_else(|| {
                ApiResponse::error(404, "This request is not available in the browser demo")
            });
        };
        match (head.method.as_str(), route) {
            ("GET", "") => match available_showfiles() {
                Ok(response) => ApiResponse::json(&response),
                Err(error) => ApiResponse::error(500, error),
            },
            ("GET", "/validate-new-name") => {
                let name = head.query.get("name").map(String::as_str).unwrap_or("");
                match validate_new_showfile_name(Some(name)) {
                    Ok(()) => ApiResponse::new(204, &[("cache-control", NO_STORE)], Vec::new()),
                    Err(error) => ApiResponse::error(409, error),
                }
            }
            ("POST", "/current/export") => self.export_current_showfile(body),
            ("POST", "/current/board-images") => match store_uploaded_board_image(body) {
                Ok(image) => ApiResponse::json(&BoardImageUploadResponse { image }),
                Err(error) => ApiResponse::error(400, error),
            },
            ("GET", route) if route.starts_with("/current/") => {
                serve_current_showfile_resource(&route["/current/".len()..], head.range.as_deref())
            }
            ("GET", route) => match route
                .strip_prefix('/')
                .and_then(|rest| rest.strip_suffix("/draft"))
            {
                Some(name) if !name.is_empty() && !name.contains('/') => {
                    match available_showfile_draft(name) {
                        Ok(response) => ApiResponse::json(&response),
                        Err(error) => ApiResponse::error(400, error),
                    }
                }
                _ => ApiResponse::error(404, "showfile route not found"),
            },
            _ => ApiResponse::error(405, "method not allowed"),
        }
    }

    /// Answers the demo's own storage routes: `storage`, a summary of what is stored, and
    /// `storage.zip`, all of it as one archive. Both need browser storage.
    fn demo_storage_request(&self, method: &str, route: &str) -> ApiResponse {
        if method != "GET" {
            return ApiResponse::error(405, "method not allowed");
        }
        let stored = self
            .app
            .world()
            .get_resource::<RuntimeCapabilities>()
            .is_some_and(|capabilities| capabilities.disk_storage);
        let Some(data_dir) = nightfall::nightfall_data_dir().filter(|_| stored) else {
            return ApiResponse::error(404, "The demo has no browser storage");
        };
        match route {
            "storage" => match demo_storage::summarize(&data_dir) {
                Ok(summary) => {
                    let mut response = ApiResponse::json(&summary);
                    response
                        .head
                        .headers
                        .push(("cache-control".to_owned(), NO_STORE.to_owned()));
                    response
                }
                Err(error) => ApiResponse::error(500, error),
            },
            "storage.zip" => match demo_storage::archive(&data_dir) {
                Ok(bytes) => {
                    let disposition = format!(
                        "attachment; filename=\"{}.zip\"",
                        demo_storage::ARCHIVE_ROOT
                    );
                    ApiResponse::new(
                        200,
                        &[
                            ("content-type", "application/zip"),
                            ("content-disposition", &disposition),
                            ("cache-control", NO_STORE),
                        ],
                        bytes,
                    )
                }
                Err(error) => ApiResponse::error(500, error),
            },
            _ => ApiResponse::error(404, "demo route not found"),
        }
    }

    /// Answers the fixture library's mesh and wheel-image routes from indexed archives, or
    /// returns `None` for any other path or when the engine runs without a fixture library.
    fn fixture_resource(&self, head: &ApiRequestHead) -> Option<ApiResponse> {
        let archives = self.app.world().get_resource::<IndexedArchives>()?;
        if head.method != "GET" {
            let is_resource_route = [MESH_ROUTE_PREFIX, WHEEL_MEDIA_ROUTE_PREFIX]
                .iter()
                .any(|prefix| head.path.starts_with(prefix));
            return is_resource_route.then(|| ApiResponse::error(405, "method not allowed"));
        }
        let resource = archive_route_resource(&head.path, archives)?;
        let cache_control = if resource.immutable {
            IMMUTABLE_CACHE_CONTROL
        } else {
            NO_STORE
        };
        Some(ApiResponse::new(
            resource.status,
            &[
                ("content-type", resource.content_type),
                ("cache-control", cache_control),
            ],
            resource.body,
        ))
    }

    /// Exports the engine's live state as a ZIP holding a loadable show folder, like the
    /// desktop export route, without saving or changing the open show.
    fn export_current_showfile(&mut self, body: &[u8]) -> ApiResponse {
        let request: ShowfileExportRequest = match serde_json::from_slice(body) {
            Ok(request) => request,
            Err(error) => {
                return ApiResponse::error(400, format!("Invalid export request: {error}"));
            }
        };
        let Some(asset_root) = nightfall::active_show_data_dir() else {
            return ApiResponse::error(503, "No active showfile");
        };
        let snapshot = match nightfall_showfile::snapshot_from_world(self.app.world_mut()) {
            Ok(snapshot) => snapshot,
            Err(error) => return ApiResponse::error(503, error),
        };
        let exported = export_showfile_zip(snapshot, &asset_root, &request, Vec::new()).and_then(
            |(file, warnings)| {
                std::fs::read(file.path())
                    .map(|bytes| (bytes, warnings))
                    .map_err(|error| format!("Unable to read the export: {error}"))
            },
        );
        match exported {
            Ok((bytes, warnings)) => ApiResponse::new(
                200,
                &[
                    ("content-type", "application/zip"),
                    (
                        "content-disposition",
                        "attachment; filename=\"showfile.zip\"",
                    ),
                    (EXPORT_WARNINGS_HEADER, &warnings.to_string()),
                    ("cache-control", NO_STORE),
                ],
                bytes,
            ),
            Err(error) => ApiResponse::error(500, error),
        }
    }
}

/// Reads one file from the open show's folder, decoding the snapshot to plain JSON and
/// marking board images cacheable and inert, as the desktop route does. Other files honor a
/// single-range `range` header the way the desktop file server does.
///
/// Without a show folder, as when the demo runs from memory, this answers 404 like a missing
/// file, so the service worker can fall back to the bundled show's copy.
fn serve_current_showfile_resource(resource_path: &str, range: Option<&str>) -> ApiResponse {
    let Ok(show_data_dir) = show_data_dir_path() else {
        return ApiResponse::error(404, "no showfile is currently mounted");
    };
    let (path, kind) = match resolve_showfile_resource(&show_data_dir, resource_path) {
        Ok(resolved) => resolved,
        Err(error) => return ApiResponse::error(400, error),
    };
    if kind == ShowfileResourceKind::Snapshot {
        return match nightfall_showfile_storage::read_showfile_json_from_path(&path) {
            Ok(json) => ApiResponse::new(
                200,
                &[
                    ("content-type", "application/json"),
                    ("cache-control", NO_STORE),
                ],
                json.into_bytes(),
            ),
            Err(error) => {
                tracing::warn!(%error, "Failed to decode the current showfile snapshot");
                ApiResponse::error(500, "failed to read showfile snapshot")
            }
        };
    }
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return ApiResponse::error(404, "showfile resource not found");
        }
        Err(error) => {
            tracing::warn!(%error, "Failed to read a showfile resource");
            return ApiResponse::error(500, "failed to read showfile resource");
        }
    };
    let content_type = content_type_of(&path);
    if kind == ShowfileResourceKind::BoardImage {
        ApiResponse::new(
            200,
            &[
                ("content-type", &content_type),
                ("cache-control", BOARD_IMAGE_CACHE_CONTROL),
                (
                    "content-security-policy",
                    BOARD_IMAGE_CONTENT_SECURITY_POLICY,
                ),
                ("x-content-type-options", "nosniff"),
            ],
            bytes,
        )
    } else {
        file_response(bytes, &content_type, range)
    }
}

/// Answers with the whole file, or with the one byte range `range` asks for. A range that
/// cannot be satisfied gets a 416, and one this parser does not understand gets the whole file.
fn file_response(bytes: Vec<u8>, content_type: &str, range: Option<&str>) -> ApiResponse {
    let len = bytes.len();
    let headers = [
        ("content-type", content_type),
        ("cache-control", NO_STORE),
        ("accept-ranges", "bytes"),
    ];
    let Some(spec) = range.and_then(|range| range.trim().strip_prefix("bytes=")) else {
        return ApiResponse::new(200, &headers, bytes);
    };
    let Some((start, end)) = spec.split_once('-') else {
        return ApiResponse::new(200, &headers, bytes);
    };
    let bounds = match (start.trim(), end.trim()) {
        ("", suffix) => suffix
            .parse::<usize>()
            .ok()
            .filter(|&suffix| suffix > 0)
            .map(|suffix| (len.saturating_sub(suffix), len.saturating_sub(1))),
        (start, "") => start
            .parse::<usize>()
            .ok()
            .map(|start| (start, len.saturating_sub(1))),
        (start, end) => match (start.parse::<usize>(), end.parse::<usize>()) {
            (Ok(start), Ok(end)) if start <= end => Some((start, end.min(len.saturating_sub(1)))),
            _ => None,
        },
    };
    match bounds {
        Some((start, end)) if start < len && start <= end => {
            let content_range = format!("bytes {start}-{end}/{len}");
            ApiResponse::new(
                206,
                &[
                    ("content-type", content_type),
                    ("cache-control", NO_STORE),
                    ("accept-ranges", "bytes"),
                    ("content-range", &content_range),
                ],
                bytes[start..=end].to_vec(),
            )
        }
        Some(_) => {
            let content_range = format!("bytes */{len}");
            ApiResponse::new(416, &[("content-range", &content_range)], Vec::new())
        }
        None => ApiResponse::new(200, &headers, bytes),
    }
}

/// Guesses a file's media type from its extension, as the desktop file server does.
fn content_type_of(path: &Path) -> String {
    mime_guess::from_path(path)
        .first_raw()
        .unwrap_or("application/octet-stream")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DemoShowSource;
    use crate::{TEST_SAMPLE_ID, TEST_SHOWFILE_GZ};

    /// Builds a request head for `method` and `path` with the given query parameters.
    fn head(method: &str, path: &str, query: &[(&str, &str)]) -> ApiRequestHead {
        ApiRequestHead {
            method: method.to_owned(),
            path: path.to_owned(),
            query: query
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
            range: None,
        }
    }

    /// Starts an engine on a stored copy of the demo show inside a temporary data directory.
    fn stored_engine() -> (tempfile::TempDir, BrowserEngine) {
        let data_dir = tempfile::tempdir().expect("temp data dir");
        let show_dir = data_dir.path().join("nightfall-demo.nightfall-show");
        std::fs::create_dir_all(&show_dir).expect("show dir");
        std::fs::write(show_dir.join("showfile.json.gz"), TEST_SHOWFILE_GZ).expect("seed show");
        let engine = BrowserEngine::create_core(
            TEST_SAMPLE_ID.to_owned(),
            DemoShowSource::Stored {
                data_dir: data_dir.path().to_path_buf(),
                show_name: "nightfall-demo",
            },
        )
        .expect("stored engine");
        (data_dir, engine)
    }

    /// The showfile routes answer from the stored show folder the way the desktop routes do:
    /// listing, name checks, the current snapshot, export and board images.
    #[test]
    fn showfile_routes_answer_from_browser_storage() {
        let (_data_dir, mut engine) = stored_engine();

        let listing = engine.handle_api_request_core(&head("GET", "/api/showfiles", &[]), &[]);
        assert_eq!(listing.head.status, 200);
        let listing: serde_json::Value = serde_json::from_slice(&listing.body).expect("json");
        assert_eq!(listing["showfiles"][0]["name"], "nightfall-demo");

        let taken = engine.handle_api_request_core(
            &head(
                "GET",
                "/api/showfiles/validate-new-name",
                &[("name", "nightfall-demo")],
            ),
            &[],
        );
        assert_eq!(taken.head.status, 409);
        let free = engine.handle_api_request_core(
            &head(
                "GET",
                "/api/showfiles/validate-new-name",
                &[("name", "tour")],
            ),
            &[],
        );
        assert_eq!(free.head.status, 204);

        let snapshot = engine.handle_api_request_core(
            &head("GET", "/api/showfiles/current/showfile.json", &[]),
            &[],
        );
        assert_eq!(snapshot.head.status, 200);
        serde_json::from_slice::<serde_json::Value>(&snapshot.body).expect("snapshot json");

        let export = engine.handle_api_request_core(
            &head("POST", "/api/showfiles/current/export", &[]),
            br#"{"name":"tour","policy":"showfileReferences"}"#,
        );
        assert_eq!(
            export.head.status,
            200,
            "{}",
            String::from_utf8_lossy(&export.body)
        );
        assert!(export.body.starts_with(b"PK"), "export should be a ZIP");

        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"/>"#;
        let upload = engine.handle_api_request_core(
            &head("POST", "/api/showfiles/current/board-images", &[]),
            svg,
        );
        assert_eq!(
            upload.head.status,
            200,
            "{}",
            String::from_utf8_lossy(&upload.body)
        );
        let image: serde_json::Value = serde_json::from_slice(&upload.body).expect("json");
        let image = image["image"].as_str().expect("image id");
        let served = engine.handle_api_request_core(
            &head(
                "GET",
                &format!("/api/showfiles/current/board-images/{image}"),
                &[],
            ),
            &[],
        );
        assert_eq!(served.head.status, 200);
        assert_eq!(served.body, svg);
        assert!(
            served
                .head
                .headers
                .contains(&("content-type".to_owned(), "image/svg+xml".to_owned()))
        );
    }

    /// Byte ranges return the asked part with a 206, and ranges past the end a 416.
    #[test]
    fn file_ranges_follow_http_rules() {
        let bytes = b"0123456789".to_vec();
        let part = file_response(bytes.clone(), "audio/mpeg", Some("bytes=2-4"));
        assert_eq!(part.head.status, 206);
        assert_eq!(part.body, b"234");
        let tail = file_response(bytes.clone(), "audio/mpeg", Some("bytes=-3"));
        assert_eq!(tail.body, b"789");
        let open = file_response(bytes.clone(), "audio/mpeg", Some("bytes=8-"));
        assert_eq!(open.body, b"89");
        let past = file_response(bytes.clone(), "audio/mpeg", Some("bytes=20-"));
        assert_eq!(past.head.status, 416);
        let whole = file_response(bytes, "audio/mpeg", None);
        assert_eq!(whole.head.status, 200);
    }

    /// Paths outside the show folder and routes the demo does not serve are refused.
    #[test]
    fn unknown_and_escaping_requests_are_refused() {
        let (_data_dir, mut engine) = stored_engine();

        let escape = engine
            .handle_api_request_core(&head("GET", "/api/showfiles/current/../secret", &[]), &[]);
        assert_eq!(escape.head.status, 400);
        let other = engine.handle_api_request_core(&head("GET", "/api/pairing", &[]), &[]);
        assert_eq!(other.head.status, 404);
    }

    /// Verifies the demo storage routes summarize and archive the stored files, and refuse
    /// other methods and unknown names.
    #[test]
    fn demo_storage_routes_summarize_and_archive() {
        let (data_dir, mut engine) = stored_engine();
        std::fs::create_dir_all(data_dir.path().join("fixtures")).unwrap();
        std::fs::write(data_dir.path().join("fixtures/spot.gdtf"), b"gdtf").unwrap();

        let summary = engine.handle_api_request_core(&head("GET", "/api/demo/storage", &[]), &[]);
        assert_eq!(summary.head.status, 200);
        let summary: serde_json::Value = serde_json::from_slice(&summary.body).expect("json");
        assert_eq!(summary["shows"], 1);
        assert_eq!(summary["fixture_files"], 1);
        assert!(summary["bytes"].as_u64().unwrap() > 4);

        let archive =
            engine.handle_api_request_core(&head("GET", "/api/demo/storage.zip", &[]), &[]);
        assert_eq!(archive.head.status, 200);
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive.body)).expect("zip");
        assert!(
            zip.by_name("nightfall-demo-files/fixtures/spot.gdtf")
                .is_ok()
        );

        let post = engine.handle_api_request_core(&head("POST", "/api/demo/storage", &[]), &[]);
        assert_eq!(post.head.status, 405);
        let other = engine.handle_api_request_core(&head("GET", "/api/demo/other", &[]), &[]);
        assert_eq!(other.head.status, 404);
    }
}
