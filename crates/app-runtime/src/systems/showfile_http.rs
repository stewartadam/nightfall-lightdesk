// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! HTTP routes for showfile discovery, revision restore, and draft persistence.

use axum::{
    Json,
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Query, Request},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use nightfall_showfile_storage::{
    api::{
        BOARD_IMAGE_CACHE_CONTROL, BOARD_IMAGE_CONTENT_SECURITY_POLICY, BoardImageUploadResponse,
        EXPORT_WARNINGS_HEADER, NO_STORE, NewShowNameQuery, ShowfileExportRequest,
        ShowfileResourceKind, available_showfile_draft, available_showfiles, export_showfile_zip,
        resolve_showfile_resource,
    },
    board_images::{BOARD_IMAGE_UPLOAD_LIMIT_BYTES, store_uploaded_board_image},
    paths::show_data_dir_path,
};
use nightfall_websocket::prelude::HttpRouteRegistry;
use tower_http::services::ServeFile;

/// Limits board image upload bodies to the accepted file size plus multipart framing.
fn board_image_upload_limit() -> DefaultBodyLimit {
    DefaultBodyLimit::max(BOARD_IMAGE_UPLOAD_LIMIT_BYTES + 64 * 1024)
}

/// Stores one uploaded image in the active show's board images and returns its ID.
///
/// The image is stored off the async runtime because decoding and resizing a large photo
/// takes tens of milliseconds.
async fn upload_board_image(mut multipart: Multipart) -> Response {
    let field = match multipart.next_field().await {
        Ok(Some(field)) => field,
        Ok(None) => return (StatusCode::BAD_REQUEST, "missing image upload").into_response(),
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                format!("failed to read upload: {error}"),
            )
                .into_response();
        }
    };
    let bytes = match field.bytes().await {
        Ok(bytes) if bytes.len() > BOARD_IMAGE_UPLOAD_LIMIT_BYTES => {
            return (StatusCode::PAYLOAD_TOO_LARGE, "images can be at most 5 MB").into_response();
        }
        Ok(bytes) => bytes,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                format!("failed to read upload: {error}"),
            )
                .into_response();
        }
    };

    match tokio::task::spawn_blocking(move || store_uploaded_board_image(&bytes)).await {
        Ok(Ok(image)) => Json(BoardImageUploadResponse { image }).into_response(),
        Ok(Err(error)) => (StatusCode::BAD_REQUEST, error).into_response(),
        Err(error) => {
            tracing::warn!(%error, "Board image upload task failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to store the image",
            )
                .into_response()
        }
    }
}

/// Register showfile-owned HTTP endpoints with the shared route registry.
pub(crate) fn register_showfile_http_routes(registry: &mut HttpRouteRegistry) {
    registry.register("/api/showfiles", get(list_available_showfiles));
    registry.register("/api/showfiles/validate-new-name", get(validate_new_name));
    registry.register(
        "/api/showfiles/current/export",
        post(export_current_showfile),
    );
    registry.register(
        "/api/showfiles/current/board-images",
        post(upload_board_image).layer(board_image_upload_limit()),
    );
    registry.register(
        "/api/showfiles/current/{*resource_path}",
        get(serve_current_showfile_resource),
    );
    registry.register(
        "/api/showfiles/{showfile_name}/draft",
        get(get_available_showfile_draft),
    );
}

/// Report name conflicts before the dialog submits its independently validated creation command.
async fn validate_new_name(Query(query): Query<NewShowNameQuery>) -> Response {
    match nightfall_showfile_storage::paths::validate_new_showfile_name(Some(&query.name)) {
        Ok(()) => without_showfile_resource_cache(StatusCode::NO_CONTENT.into_response()),
        Err(error) => showfile_resource_error(StatusCode::CONFLICT, error),
    }
}

/// Captures live engine state and streams a finalized ZIP with a separately loadable show directory.
async fn export_current_showfile(Json(request): Json<ShowfileExportRequest>) -> Response {
    if let Err(error) = nightfall_showfile_storage::paths::showfile_folder_name(Some(&request.name))
    {
        return showfile_resource_error(StatusCode::BAD_REQUEST, error);
    }
    let capture = match crate::diagnostic_showfile::capture_showfile().await {
        Ok(capture) => capture,
        Err(error) => return showfile_resource_error(StatusCode::SERVICE_UNAVAILABLE, error),
    };
    let live = capture.source == crate::diagnostic_showfile::LIVE_SOURCE;
    let source = if live {
        nightfall_backup::EXPORT_SOURCE_LIVE
    } else {
        nightfall_backup::EXPORT_SOURCE_STORED
    };
    let result = tokio::task::spawn_blocking(move || {
        let extra_warnings = if live {
            Vec::new()
        } else {
            vec!["The engine did not respond; the latest stored showfile was exported.".to_string()]
        };
        export_showfile_zip(
            capture.snapshot,
            &capture.asset_root,
            &request,
            extra_warnings,
        )
    })
    .await;
    match result {
        Ok(Ok((file, warnings))) => {
            let file = tokio::fs::File::from_std(file.into_file());
            let stream = tokio_util::io::ReaderStream::new(file);
            without_showfile_resource_cache(
                Response::builder()
                    .header(header::CONTENT_TYPE, "application/zip")
                    .header(
                        header::CONTENT_DISPOSITION,
                        "attachment; filename=\"showfile.zip\"",
                    )
                    .header(EXPORT_WARNINGS_HEADER, warnings.to_string())
                    .header(nightfall_backup::EXPORT_SOURCE_HEADER, source)
                    .body(Body::from_stream(stream))
                    .expect("showfile export response should be valid"),
            )
        }
        Ok(Err(error)) => showfile_resource_error(StatusCode::INTERNAL_SERVER_ERROR, error),
        Err(error) => {
            tracing::warn!(%error, "Showfile export task failed");
            showfile_resource_error(StatusCode::INTERNAL_SERVER_ERROR, "Showfile export failed")
        }
    }
}

/// Prevent clients from caching resources from the currently mounted showfile.
fn without_showfile_resource_cache(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(NO_STORE));
    response
}

/// Marks a served board image as cacheable forever and inert.
fn board_image_response(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(BOARD_IMAGE_CACHE_CONTROL),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(BOARD_IMAGE_CONTENT_SECURITY_POLICY),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// Build a showfile-resource error response without exposing filesystem paths.
fn showfile_resource_error(status: StatusCode, message: impl Into<String>) -> Response {
    without_showfile_resource_cache(
        Response::builder()
            .status(status)
            .body(Body::from(message.into()))
            .expect("showfile resource error response should be valid"),
    )
}

/// Resolve and serve a file from the currently mounted showfile directory.
async fn serve_current_showfile_resource(
    AxumPath(resource_path): AxumPath<String>,
    request: Request,
) -> Response {
    let show_data_dir = match show_data_dir_path() {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(%error, "Failed to resolve the active showfile directory");
            return showfile_resource_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "no showfile is currently mounted",
            );
        }
    };
    let (resource_path, kind) = match resolve_showfile_resource(&show_data_dir, &resource_path) {
        Ok(resolved) => resolved,
        Err(error) => return showfile_resource_error(StatusCode::BAD_REQUEST, error),
    };

    let canonical_show_data_dir = match tokio::fs::canonicalize(&show_data_dir).await {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(
                path = %show_data_dir.display(),
                %error,
                "Failed to canonicalize the active showfile directory"
            );
            return showfile_resource_error(StatusCode::NOT_FOUND, "showfile resource not found");
        }
    };
    let canonical_resource_path = match tokio::fs::canonicalize(&resource_path).await {
        Ok(path) if path.starts_with(&canonical_show_data_dir) => path,
        Ok(path) => {
            tracing::warn!(
                path = %path.display(),
                "Rejected a showfile resource outside the active directory"
            );
            return showfile_resource_error(
                StatusCode::BAD_REQUEST,
                "invalid showfile resource path",
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return showfile_resource_error(StatusCode::NOT_FOUND, "showfile resource not found");
        }
        Err(error) => {
            tracing::warn!(
                path = %resource_path.display(),
                %error,
                "Failed to resolve a showfile resource"
            );
            return showfile_resource_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to resolve showfile resource",
            );
        }
    };

    if kind == ShowfileResourceKind::Snapshot {
        return match tokio::task::spawn_blocking(move || {
            nightfall_showfile_storage::read_showfile_json_from_path(&canonical_resource_path)
        })
        .await
        {
            Ok(Ok(json)) => without_showfile_resource_cache(
                ([(header::CONTENT_TYPE, "application/json")], json).into_response(),
            ),
            error => {
                tracing::warn!(?error, "Failed to decode the current showfile snapshot");
                showfile_resource_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to read showfile snapshot",
                )
            }
        };
    }
    let mut service = ServeFile::new(canonical_resource_path);
    match service.try_call(request).await {
        Ok(response) if kind == ShowfileResourceKind::BoardImage => {
            board_image_response(response.map(Body::new))
        }
        Ok(response) => without_showfile_resource_cache(response.map(Body::new)),
        Err(error) => {
            tracing::warn!(%error, "Failed to serve a showfile resource");
            showfile_resource_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to serve showfile resource",
            )
        }
    }
}

/// Return the showfiles available from the app data showfile root, plus recoverable deleted shows.
async fn list_available_showfiles() -> Response {
    match tokio::task::spawn_blocking(available_showfiles).await {
        Ok(Ok(response)) => Json(response).into_response(),
        Ok(Err(error)) => {
            tracing::warn!("Failed to list available showfiles: {}", error);
            (StatusCode::INTERNAL_SERVER_ERROR, error).into_response()
        }
        Err(error) => {
            tracing::warn!("Showfile listing task failed: {}", error);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "showfile listing task failed",
            )
                .into_response()
        }
    }
}

/// Return lightweight available-draft metadata for one requested showfile.
async fn get_available_showfile_draft(AxumPath(showfile_name): AxumPath<String>) -> Response {
    match tokio::task::spawn_blocking(move || available_showfile_draft(&showfile_name)).await {
        Ok(Ok(response)) => Json(response).into_response(),
        Ok(Err(error)) => {
            tracing::warn!("Failed to discover available showfile draft: {}", error);
            (StatusCode::BAD_REQUEST, error).into_response()
        }
        Err(error) => {
            tracing::warn!("Available showfile draft task failed: {}", error);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "available showfile draft task failed",
            )
                .into_response()
        }
    }
}
