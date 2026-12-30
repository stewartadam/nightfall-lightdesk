// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! HTTP routes for showfile discovery, revision restore, and draft persistence.

use std::{
    ops::ControlFlow,
    path::{Component, Path, PathBuf},
};

use axum::{
    Json,
    body::Body,
    extract::{Path as AxumPath, Query, Request},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use nightfall::prelude::{BOARD_IMAGE_DIR, is_board_image_id};
use nightfall_websocket::prelude::HttpRouteRegistry;
use tower_http::services::ServeFile;

use super::{
    conversion::pending_conversion,
    listing::{
        AvailableShowfileDraftResponse, AvailableShowfilesResponse,
        available_showfile_draft_for_name_in_root, list_available_showfiles_in_root,
    },
    paths::{show_data_dir_path, showfile_library_root_path},
    trash::{list_deleted_showfiles_in_root, now_ms},
    validation::{ValidationTarget, validate_show},
};

/// Register showfile-owned HTTP endpoints with the shared route registry.
pub(crate) fn register_showfile_http_routes(registry: &mut HttpRouteRegistry) {
    registry.register("/api/showfiles", get(list_available_showfiles));
    registry.register("/api/showfiles/validate-new-name", get(validate_new_name));
    registry.register("/api/showfiles/validate", get(validate_showfile));
    registry.register("/api/showfiles/convert", post(convert_old_showfiles));
    registry.register(
        "/api/showfiles/trash/restore",
        post(restore_deleted_showfile),
    );
    registry.register(
        "/api/showfiles/current/export",
        post(export_current_showfile),
    );
    registry.register(
        "/api/showfiles/current/board-images",
        post(super::board_images::upload_board_image)
            .layer(super::board_images::board_image_upload_limit()),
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

/// Converts the shows an earlier version stored and answers with how many were converted and
/// what failed.
///
/// A conversion copies and hashes every file of every show, so it runs on a blocking thread
/// and the engine keeps running.
async fn convert_old_showfiles() -> Response {
    match tokio::task::spawn_blocking(super::conversion::convert_library).await {
        Ok(Ok(report)) => {
            if let Some(problems) = report.problems() {
                tracing::warn!("{problems}");
            }
            without_showfile_resource_cache(Json(report.outcome()).into_response())
        }
        Ok(Err(error)) => showfile_resource_error(StatusCode::INTERNAL_SERVER_ERROR, error),
        Err(error) => {
            tracing::warn!(%error, "Showfile conversion task failed");
            showfile_resource_error(StatusCode::INTERNAL_SERVER_ERROR, "Conversion failed")
        }
    }
}

/// Restores a deleted show from its trash entry, under another name when one is given.
///
/// Restoring a show that was deleted by an earlier version converts it, which copies and
/// hashes its files, so this runs on a blocking thread and the engine keeps running. A name
/// that another show uses answers with a conflict.
async fn restore_deleted_showfile(
    Json(restore): Json<nightfall_showfile::DeletedShowfileRestore>,
) -> Response {
    let result = tokio::task::spawn_blocking(move || {
        let root = showfile_library_root_path()?;
        super::trash::restore_trashed_showfile_in_root(
            &root,
            &restore.entry_id,
            restore.restore_as.as_deref(),
        )
    })
    .await;
    match result {
        Ok(Ok(_)) => without_showfile_resource_cache(StatusCode::NO_CONTENT.into_response()),
        Ok(Err(error @ super::trash::RestoreError::NameTaken { .. })) => {
            showfile_resource_error(StatusCode::CONFLICT, error.to_string())
        }
        Ok(Err(error)) => {
            showfile_resource_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
        }
        Err(error) => {
            tracing::warn!(%error, "Showfile restore task failed");
            showfile_resource_error(StatusCode::INTERNAL_SERVER_ERROR, "Restore failed")
        }
    }
}

/// What the client is about to open.
#[derive(serde::Deserialize)]
struct ShowfileValidationQuery {
    /// Name of the show.
    name: String,
    /// Name of one earlier save, as the list of shows gives it. The newest save is validated when
    /// this is left out.
    revision: Option<String>,
    /// Whether the working draft is about to open instead of a save.
    #[serde(default)]
    draft: bool,
}

/// One line of the validation's answer.
#[derive(serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ShowfileValidationLine {
    /// How many bytes of assets have been read so far.
    Progress { bytes_done: u64, bytes_total: u64 },
    /// What the validation found. This is the last line.
    Result {
        validation: super::validation::ShowValidation,
    },
    /// Why the validation could not run. This is the last line.
    Failed { message: String },
}

/// Bytes of assets read between two progress lines.
const VALIDATION_PROGRESS_STEP_BYTES: u64 = 4 * 1024 * 1024;

/// Validates the stored files of a show that is about to open and streams the answer as one JSON
/// value per line: progress while assets are read, then the result.
///
/// The validation runs on a blocking thread, so the show that is open keeps running. It stops
/// reading when the client ends the request.
async fn validate_showfile(Query(query): Query<ShowfileValidationQuery>) -> Response {
    let show_dir = match super::paths::library_showfile_dir_path(Some(&query.name)) {
        Ok(show_dir) => show_dir,
        Err(error) => return showfile_resource_error(StatusCode::BAD_REQUEST, error),
    };
    let target = match (query.draft, query.revision) {
        (true, _) => ValidationTarget::Draft,
        (false, Some(revision)) => {
            let selection = nightfall_showfile::ShowfileRevisionSelection {
                showfile_name: query.name.clone(),
                revision_name: revision,
            };
            let id = super::revisions::resolve_showfile_revision_directory(&selection)
                .ok()
                .and_then(|path| Some(path.file_name()?.to_str()?.to_owned()));
            match id {
                Some(id) => ValidationTarget::Revision(id),
                None => {
                    return showfile_resource_error(
                        StatusCode::NOT_FOUND,
                        "This save is no longer available",
                    );
                }
            }
        }
        (false, None) => ValidationTarget::Latest,
    };
    let (lines, receiver) = tokio::sync::mpsc::unbounded_channel::<ShowfileValidationLine>();
    tokio::task::spawn_blocking(move || {
        let mut reported = 0;
        let result = validate_show(&show_dir, &target, |bytes_done, bytes_total| {
            // The client stopped waiting, so reading the rest would only keep the disk busy.
            if lines.is_closed() {
                return ControlFlow::Break(());
            }
            let step_reached = bytes_done >= reported + VALIDATION_PROGRESS_STEP_BYTES;
            if bytes_done == 0 || bytes_done == bytes_total || step_reached {
                reported = bytes_done;
                let _ = lines.send(ShowfileValidationLine::Progress {
                    bytes_done,
                    bytes_total,
                });
            }
            ControlFlow::Continue(())
        });
        let _ = lines.send(match result {
            Ok(validation) => ShowfileValidationLine::Result { validation },
            Err(message) => ShowfileValidationLine::Failed { message },
        });
    });
    let stream = futures_util::stream::unfold(receiver, |mut receiver| async {
        let line = receiver.recv().await?;
        let mut json = serde_json::to_vec(&line).unwrap_or_default();
        json.push(b'\n');
        Some((Ok::<_, std::convert::Infallible>(json), receiver))
    });
    without_showfile_resource_cache(
        Response::builder()
            .header(header::CONTENT_TYPE, "application/x-ndjson")
            .body(Body::from_stream(stream))
            .expect("showfile validation response should be valid"),
    )
}

/// Name proposed by the new-show dialog.
#[derive(serde::Deserialize)]
struct NewShowNameQuery {
    name: String,
}

/// Report name conflicts before the dialog submits its independently validated creation command.
async fn validate_new_name(Query(query): Query<NewShowNameQuery>) -> Response {
    match super::paths::validate_new_showfile_name(Some(&query.name)) {
        Ok(()) => without_showfile_resource_cache(StatusCode::NO_CONTENT.into_response()),
        Err(error) => showfile_resource_error(StatusCode::CONFLICT, error),
    }
}

/// Requests a named live showfile copy without saving or changing the current show.
#[derive(serde::Deserialize)]
struct ShowfileExportRequest {
    name: String,
    policy: super::export::ShowfileExportPolicy,
}

/// Captures live engine state and streams a finalized ZIP with a separately loadable show directory.
async fn export_current_showfile(Json(options): Json<ShowfileExportRequest>) -> Response {
    if let Err(error) = super::paths::showfile_folder_name(Some(&options.name)) {
        return showfile_resource_error(StatusCode::BAD_REQUEST, error);
    }
    let capture = match crate::diagnostic_showfile::capture_showfile().await {
        Ok(capture) => capture,
        Err(error) => return showfile_resource_error(StatusCode::SERVICE_UNAVAILABLE, error),
    };
    let Some(app_data) = nightfall::nightfall_data_dir() else {
        return showfile_resource_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Application data directory unavailable",
        );
    };
    let source = if capture.source == crate::diagnostic_showfile::LIVE_SOURCE {
        nightfall_backup::EXPORT_SOURCE_LIVE
    } else {
        nightfall_backup::EXPORT_SOURCE_STORED
    };
    let result = tokio::task::spawn_blocking(move || {
        let mut prepared = super::export::prepare_showfile_export(
            capture.snapshot,
            &capture.asset_root,
            &app_data,
            options.policy,
        )?;
        if capture.source != crate::diagnostic_showfile::LIVE_SOURCE {
            prepared.warnings.push(
                "The engine did not respond; the latest stored showfile was exported.".to_string(),
            );
        }
        let file = prepared.write_zip(&options.name)?;
        Ok::<_, String>((file, prepared.warnings.len()))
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
                    .header("x-showfile-export-warnings", warnings.to_string())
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
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Marks a served board image as cacheable forever and inert.
///
/// A board image's name is the hash of its contents, so a name never points at different bytes
/// and clients can keep it across shows. The sandboxing policy stops an uploaded SVG from
/// running script or loading anything if it is opened directly instead of through `<img>`.
fn board_image_response(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"),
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

/// Resolve a URL resource path beneath an explicit showfile directory.
fn resolve_showfile_resource_path_from(
    show_data_dir: &Path,
    resource_path: &str,
) -> Result<PathBuf, String> {
    if resource_path.trim().is_empty() || resource_path.contains('\\') {
        return Err("invalid showfile resource path".to_string());
    }

    let relative_path = Path::new(resource_path);
    if relative_path.is_absolute()
        || !relative_path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err("invalid showfile resource path".to_string());
    }

    Ok(show_data_dir.join(relative_path))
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
    let is_snapshot = resource_path == super::paths::SHOWFILE_SNAPSHOT_FILENAME;
    let is_board_image = resource_path
        .strip_prefix(BOARD_IMAGE_DIR)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(is_board_image_id);
    let media_type = mime_guess::from_path(&resource_path).first_or_octet_stream();
    let (show_data_dir, resource_path) =
        match resolve_showfile_resource_path_from(&show_data_dir, &resource_path) {
            Ok(_) if is_snapshot => (
                show_data_dir.clone(),
                super::paths::showfile_snapshot_path_in_dir(&show_data_dir),
            ),
            Ok(_) if resource_path == nightfall_showfile_storage::draft::LIBRARY_COPIES_FILE => {
                return StatusCode::NOT_FOUND.into_response();
            }
            Ok(_) => {
                match nightfall_showfile_storage::draft::resolve(&show_data_dir, &resource_path) {
                    Ok(result) => result,
                    Err(_) => return StatusCode::NOT_FOUND.into_response(),
                }
            }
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

    if is_snapshot {
        return match tokio::task::spawn_blocking(move || {
            super::snapshot::read_showfile_json_from_path(&canonical_resource_path)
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
    let mut service = ServeFile::new_with_mime(canonical_resource_path, &media_type);
    match service.try_call(request).await {
        Ok(response) if is_board_image => board_image_response(response.map(Body::new)),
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
///
/// Listing the trash also purges entries past their retention period.
async fn list_available_showfiles() -> Response {
    match tokio::task::spawn_blocking(|| {
        let root = showfile_library_root_path()?;
        let data_dir = nightfall::nightfall_data_dir()
            .ok_or("could not determine Nightfall app data directory")?;
        super::conversion::settle_old_trash(&data_dir, &root);
        Ok::<_, String>(AvailableShowfilesResponse {
            showfiles: list_available_showfiles_in_root(&root)?,
            trash: list_deleted_showfiles_in_root(&root, now_ms())?,
            conversion: pending_conversion(&data_dir, &root),
        })
    })
    .await
    {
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
    match tokio::task::spawn_blocking(move || {
        showfile_library_root_path()
            .and_then(|root| available_showfile_draft_for_name_in_root(&root, &showfile_name))
    })
    .await
    {
        Ok(Ok(draft)) => Json(AvailableShowfileDraftResponse { draft }).into_response(),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Resource paths remain relative to the mounted showfile directory.
    #[test]
    fn showfile_resource_paths_resolve_beneath_mount() {
        let resolved = resolve_showfile_resource_path_from(
            Path::new("/show-data"),
            "timeline-audio/abc123/track.wav",
        )
        .expect("resource path should resolve");

        assert_eq!(
            resolved,
            Path::new("/show-data/timeline-audio/abc123/track.wav")
        );
    }

    /// Parent components cannot escape the mounted showfile directory.
    #[test]
    fn showfile_resource_paths_reject_parent_components() {
        let error = resolve_showfile_resource_path_from(
            Path::new("/show-data"),
            "timeline-audio/../outside.wav",
        )
        .expect_err("parent path should be rejected");

        assert_eq!(error, "invalid showfile resource path");
    }

    /// Backslash separators cannot bypass URL-path validation on any host platform.
    #[test]
    fn showfile_resource_paths_reject_backslashes() {
        let error = resolve_showfile_resource_path_from(
            Path::new("/show-data"),
            "timeline-audio\\..\\outside.wav",
        )
        .expect_err("backslash path should be rejected");

        assert_eq!(error, "invalid showfile resource path");
    }
}
