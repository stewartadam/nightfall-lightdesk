// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! HTTP routes for fixture library endpoints.
//!
//! This module serves [`crate::resources`] lookups through the websocket
//! crate's route registry, running each archive check and read on the
//! blocking pool.

use axum::{
    body::Body,
    extract::Path,
    http::{StatusCode, header},
    response::Response,
};

pub use crate::resources::IndexedArchives;
use crate::resources::{
    ArchiveResource, IMMUTABLE_CACHE_CONTROL, mesh_resource, wheel_media_resource,
};

/// Converts a resource lookup into an HTTP response.
fn into_response(resource: ArchiveResource) -> Response {
    let mut builder = Response::builder()
        .status(resource.status)
        .header(header::CONTENT_TYPE, resource.content_type);
    if resource.immutable {
        builder = builder.header(header::CACHE_CONTROL, IMMUTABLE_CACHE_CONTROL);
    }
    builder.body(Body::from(resource.body)).unwrap()
}

/// Runs a blocking archive request on the blocking pool, answering 500 if the task fails.
async fn run_blocking(
    what: &'static str,
    request: impl FnOnce() -> ArchiveResource + Send + 'static,
) -> Response {
    match tokio::task::spawn_blocking(request).await {
        Ok(resource) => into_response(resource),
        Err(error) => {
            tracing::error!(%error, what, "Archive request task failed");
            Response::builder()
                .status(StatusCode::INTERNAL_SERVER_ERROR)
                .body(Body::from("Archive request failed"))
                .unwrap()
        }
    }
}

/// Serve a mesh file from an indexed GDTF archive.
///
/// The GDTF path is base64url-encoded in the URL to handle special characters.
pub async fn serve_mesh(
    Path((gdtf_path_encoded, model_name)): Path<(String, String)>,
    archives: IndexedArchives,
) -> Response {
    run_blocking("mesh", move || {
        mesh_resource(&gdtf_path_encoded, &model_name, &archives)
    })
    .await
}

/// Serve a wheel slot image (gobo, animation wheel) from an indexed GDTF archive as PNG.
///
/// The GDTF path is base64url-encoded in the URL to handle special characters.
pub async fn serve_wheel_media(
    Path((gdtf_path_encoded, media_name)): Path<(String, String)>,
    archives: IndexedArchives,
) -> Response {
    run_blocking("wheel media", move || {
        wheel_media_resource(&gdtf_path_encoded, &media_name, &archives)
    })
    .await
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    use super::*;
    use crate::testing::{GdtfBuilder, GeometrySpec};
    use crate::wheel_media::tests::PNG;

    /// Encodes a filesystem path the way the web UI does for route parameters.
    fn encode(path: &std::path::Path) -> String {
        URL_SAFE_NO_PAD.encode(path.to_string_lossy().as_bytes())
    }

    /// Writes an archive with a valid and an invalid wheel image and returns its path and URL-encoded path.
    fn archive(dir: &std::path::Path, name: &str) -> (std::path::PathBuf, String) {
        let path = dir.join(name);
        GdtfBuilder::new("Test", name)
            .geometry(GeometrySpec::generic("Base"))
            .file("wheels/stars.png", PNG)
            .file("wheels/broken.png", b"not a png")
            .write_to(&path);
        let encoded = encode(&path);
        (path, encoded)
    }

    /// Requests a wheel image and returns the response status.
    async fn wheel_status(encoded: &str, media: &str, archives: &IndexedArchives) -> StatusCode {
        serve_wheel_media(
            Path((encoded.to_string(), media.to_string())),
            archives.clone(),
        )
        .await
        .status()
    }

    /// Verifies wheel images are served only from indexed archives.
    #[tokio::test]
    async fn wheel_media_requires_an_indexed_archive() {
        let dir = tempfile::tempdir().unwrap();
        let (indexed, indexed_encoded) = archive(dir.path(), "indexed.gdtf");
        let (_, other_encoded) = archive(dir.path(), "other.gdtf");
        let archives = IndexedArchives::default();
        archives.replace([indexed]);

        assert_eq!(
            wheel_status(&indexed_encoded, "stars", &archives).await,
            StatusCode::OK
        );
        assert_eq!(
            wheel_status(&indexed_encoded, "stars.png", &archives).await,
            StatusCode::OK
        );
        assert_eq!(
            wheel_status(&other_encoded, "stars", &archives).await,
            StatusCode::NOT_FOUND
        );
        let host_file = encode(std::path::Path::new("/etc/hosts"));
        assert_eq!(
            wheel_status(&host_file, "stars", &archives).await,
            StatusCode::NOT_FOUND
        );
    }

    /// Verifies wheel image failures map to 404 for missing media and 422 for invalid images
    /// or archives.
    #[tokio::test]
    async fn wheel_media_maps_failures_to_statuses() {
        let dir = tempfile::tempdir().unwrap();
        let (indexed, encoded) = archive(dir.path(), "indexed.gdtf");
        let corrupt = dir.path().join("corrupt.gdtf");
        std::fs::write(&corrupt, b"definitely not a zip archive").unwrap();
        let archives = IndexedArchives::default();
        archives.replace([indexed, corrupt.clone()]);

        assert_eq!(
            wheel_status(&encoded, "missing", &archives).await,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            wheel_status(&encoded, "broken", &archives).await,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            wheel_status(&encode(&corrupt), "stars", &archives).await,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }

    /// Verifies meshes are refused for unindexed paths and malformed encodings.
    #[tokio::test]
    async fn mesh_requests_reject_unindexed_paths() {
        let dir = tempfile::tempdir().unwrap();
        let (_, encoded) = archive(dir.path(), "loose.gdtf");
        let archives = IndexedArchives::default();
        let refused = serve_mesh(Path((encoded, "Body".to_string())), archives.clone()).await;
        assert_eq!(refused.status(), StatusCode::NOT_FOUND);
        let malformed = serve_mesh(Path(("%%%".to_string(), "Body".to_string())), archives).await;
        assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);
    }
}
