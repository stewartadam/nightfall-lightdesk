// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! HTTP routes for showfile discovery, revision restore, and draft persistence.

use std::ops::ControlFlow;

use axum::{
    Json,
    body::Body,
    extract::{Path as AxumPath, Request},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use nightfall::prelude::is_board_image_asset;
use nightfall_show_assets::prelude::*;
use nightfall_websocket::prelude::*;
use tower_http::services::ServeFile;

use super::{
    conversion::pending_conversion,
    listing::{
        AvailableShowfileDraftResponse, AvailableShowfilesResponse,
        list_available_showfiles_in_root,
    },
    paths::{show_data_dir_path, showfile_library_root_path},
    trash::{list_deleted_showfiles_in_root, now_ms},
    validation::{ValidationTarget, validate_show},
};

/// Show library, revision and live export failures.
#[typeshare::typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum ShowfileProblemCode {
    #[serde(rename = "showfile_conflict")]
    ShowfileConflict,
    #[serde(rename = "showfile_name_taken")]
    ShowfileNameTaken,
    #[serde(rename = "invalid_entry_id")]
    InvalidEntryId,
    #[serde(rename = "deleted_showfile_not_found")]
    DeletedShowfileNotFound,
    #[serde(rename = "conflicting_selectors")]
    ConflictingSelectors,
    #[serde(rename = "revision_not_found")]
    RevisionNotFound,
    #[serde(rename = "showfile_library_error")]
    ShowfileLibraryError,
    #[serde(rename = "invalid_showfile_name")]
    InvalidShowfileName,
    #[serde(rename = "showfile_not_found")]
    ShowfileNotFound,
    #[serde(rename = "capture_unavailable")]
    CaptureUnavailable,
    #[serde(rename = "data_unavailable")]
    DataUnavailable,
}

impl nightfall_websocket::prelude::ProblemCode for ShowfileProblemCode {
    /// Pair each public code with its only valid HTTP status.
    fn status(&self) -> StatusCode {
        match self {
            Self::ShowfileNameTaken | Self::ShowfileConflict => StatusCode::CONFLICT,
            Self::InvalidEntryId | Self::InvalidShowfileName => StatusCode::BAD_REQUEST,
            Self::DeletedShowfileNotFound | Self::RevisionNotFound | Self::ShowfileNotFound => {
                StatusCode::NOT_FOUND
            }
            Self::ConflictingSelectors => StatusCode::UNPROCESSABLE_ENTITY,
            Self::ShowfileLibraryError => StatusCode::INTERNAL_SERVER_ERROR,
            Self::CaptureUnavailable | Self::DataUnavailable => StatusCode::SERVICE_UNAVAILABLE,
        }
    }
}

/// Register showfile-owned HTTP endpoints with the shared route registry.
pub(crate) fn register_showfile_http_routes(registry: &mut HttpRouteRegistry) {
    registry.register_api("/showfiles/availability", post(availability));
    registry.register_api("/showfiles", get(list_available_showfiles));
    registry.register_api("/showfiles/{id}", get(showfile_metadata));
    registry.register_api("/showfiles/{id}/validate", post(validate_showfile));
    registry.register_api("/showfiles/convert", post(convert_old_showfiles));
    registry.register_api(
        "/showfiles/deleted/{entry_id}/restore",
        post(restore_deleted_showfile),
    );
    registry.register_api(
        nightfall_backup::SHOWFILE_EXPORT_PATH,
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
    registry.register_api(
        "/showfiles/{id}/revisions/draft",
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
        Ok(Err(error)) => library_error(error).into_response(),
        Err(error) => library_error(error).into_response(),
    }
}

/// Optional replacement name for the deleted entry selected by the URL.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreOptions {
    restore_as: Option<String>,
}

/// Restores a deleted show from its trash entry, under another name when one is given.
///
/// Restoring a show that was deleted by an earlier version converts it, which copies and
/// hashes its files, so this runs on a blocking thread and the engine keeps running. A name
/// that another show uses answers with a conflict.
async fn restore_deleted_showfile(
    AxumPath(entry_id): AxumPath<String>,
    Json(restore): Json<RestoreOptions>,
) -> Response {
    use super::trash::RestoreError;
    if let Some(name) = restore.restore_as.as_deref()
        && let Err(problem) = check_name(name)
    {
        return problem.into_response();
    }
    let result = tokio::task::spawn_blocking(move || {
        let root = showfile_library_root_path()?;
        super::trash::restore_trashed_showfile_in_root(
            &root,
            &entry_id,
            restore.restore_as.as_deref(),
        )
    })
    .await;
    match result {
        Ok(Ok(_)) => without_showfile_resource_cache(StatusCode::NO_CONTENT.into_response()),
        Ok(Err(error @ RestoreError::NameTaken { .. })) => {
            ApiProblem::new(ShowfileProblemCode::ShowfileNameTaken, error.to_string())
                .into_response()
        }
        Ok(Err(RestoreError::InvalidEntry)) => ApiProblem::new(
            ShowfileProblemCode::InvalidEntryId,
            "Invalid deleted show identifier",
        )
        .into_response(),
        Ok(Err(RestoreError::MissingEntry)) => ApiProblem::new(
            ShowfileProblemCode::DeletedShowfileNotFound,
            "Deleted show not found",
        )
        .into_response(),
        Ok(Err(error)) => library_error(error).into_response(),
        Err(error) => library_error(error).into_response(),
    }
}

/// What the client is about to open.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ValidationOptions {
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
async fn validate_showfile(
    AxumPath(id): AxumPath<nightfall::prelude::ShowfileId>,
    Json(options): Json<ValidationOptions>,
) -> Response {
    if options.draft && options.revision.is_some() {
        return ApiProblem::new(
            ShowfileProblemCode::ConflictingSelectors,
            "Choose a draft or a saved revision.",
        )
        .into_response();
    }
    let selection = tokio::task::spawn_blocking(move || {
        let (show_dir, _) = lookup_show(id)?;
        let target = match (options.draft, options.revision) {
            (true, _) => ValidationTarget::Draft,
            (false, Some(revision)) => {
                let id = super::revisions::selected_revision(&show_dir, &revision)
                    .ok()
                    .and_then(|path| Some(path.file_name()?.to_str()?.to_owned()));
                match id {
                    Some(id) => ValidationTarget::Revision(id),
                    None => {
                        return Err(ApiProblem::new(
                            ShowfileProblemCode::RevisionNotFound,
                            "This save is no longer available",
                        ));
                    }
                }
            }
            (false, None) => ValidationTarget::Latest,
        };
        Ok((show_dir, target))
    })
    .await;
    let (show_dir, target) = match selection {
        Ok(Ok(result)) => result,
        Ok(Err(problem)) => return problem.into_response(),
        Err(error) => return library_error(error).into_response(),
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

/// Report library errors without exposing local paths to remote clients.
fn library_error(error: impl std::fmt::Display) -> ApiProblem<ShowfileProblemCode> {
    tracing::warn!(%error, "Showfile library operation failed, request refused");
    ApiProblem::new(
        ShowfileProblemCode::ShowfileLibraryError,
        "Cannot access the show library.",
    )
}

/// HTTP callers must select a name explicitly, including for the default show.
fn check_name(name: &str) -> Result<(), ApiProblem<ShowfileProblemCode>> {
    if name.trim().is_empty() || super::paths::showfile_name_stem(Some(name)).is_err() {
        return Err(ApiProblem::new(
            ShowfileProblemCode::InvalidShowfileName,
            "Choose a valid show name.",
        ));
    }
    Ok(())
}

/// Resolve an ID once, preserving the distinction between a deleted show and an ambiguous copy.
fn lookup_show(
    id: nightfall::prelude::ShowfileId,
) -> Result<(std::path::PathBuf, String), ApiProblem<ShowfileProblemCode>> {
    let root = showfile_library_root_path().map_err(library_error)?;
    let library = super::library::Library::open(&root).map_err(library_error)?;
    if !library.entries.iter().any(|entry| entry.show.id == id) {
        return Err(ApiProblem::new(
            ShowfileProblemCode::ShowfileNotFound,
            "Show not found.",
        ));
    }
    let entry = library
        .by_id(id)
        .map_err(|detail| ApiProblem::new(ShowfileProblemCode::ShowfileConflict, detail))?;
    Ok((entry.path.clone(), entry.show.name.clone()))
}

/// Read the current display name without reading saved snapshots.
async fn showfile_metadata(
    AxumPath(id): AxumPath<nightfall::prelude::ShowfileId>,
) -> Result<Response, ApiProblem<ShowfileProblemCode>> {
    let (_, name) = tokio::task::spawn_blocking(move || lookup_show(id))
        .await
        .map_err(library_error)??;
    Ok(without_showfile_resource_cache(
        Json(serde_json::json!({"id":id,"name":name})).into_response(),
    ))
}

/// A name proposed for a new show or an independent copy.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposedName {
    name: String,
}

/// Report a name collision without reserving the name. Publication checks it again.
async fn availability(
    Json(proposal): Json<ProposedName>,
) -> Result<Response, ApiProblem<ShowfileProblemCode>> {
    check_name(&proposal.name)?;
    let reason = tokio::task::spawn_blocking(move || {
        let root = showfile_library_root_path().map_err(library_error)?;
        let library = super::library::Library::open(&root).map_err(library_error)?;
        let name = super::paths::showfile_name_stem(Some(&proposal.name)).map_err(library_error)?;
        Ok::<_, ApiProblem<ShowfileProblemCode>>(library.check_name(&name).err())
    })
    .await
    .map_err(library_error)??;
    Ok(without_showfile_resource_cache(
        Json(serde_json::json!({"available":reason.is_none(),"reason":reason})).into_response(),
    ))
}

/// Requests a named live showfile copy without saving or changing the current show.
#[derive(serde::Deserialize)]
struct ShowfileExportRequest {
    expected_id: Option<nightfall::prelude::ShowfileId>,
    name: String,
    policy: super::export::ShowfileExportPolicy,
}

/// Captures live engine state and streams a finalized ZIP with a separately loadable show directory.
async fn export_current_showfile(Json(options): Json<ShowfileExportRequest>) -> Response {
    if let Err(problem) = check_name(&options.name) {
        return problem.into_response();
    }
    let capture = match crate::diagnostic_showfile::capture_showfile().await {
        Ok(capture) => capture,
        Err(error) => {
            tracing::warn!(%error, "Cannot capture show, export unavailable");
            return ApiProblem::new(
                ShowfileProblemCode::CaptureUnavailable,
                "No showfile is available to export.",
            )
            .into_response();
        }
    };
    let captured_id = capture.showfile_id;
    if options.expected_id.is_some() && options.expected_id != captured_id {
        return ApiProblem::new(
            ShowfileProblemCode::ShowfileConflict,
            "The live show changed before export.",
        )
        .into_response();
    }
    let Some(app_data) = nightfall::nightfall_data_dir() else {
        return ApiProblem::new(
            ShowfileProblemCode::DataUnavailable,
            "Application data directory unavailable",
        )
        .into_response();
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
            let mut response = Response::builder();
            if let Some(id) = captured_id {
                response = response.header(nightfall_backup::EXPORT_SHOW_ID_HEADER, id.to_string());
            }
            without_showfile_resource_cache(
                response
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
        Ok(Err(error)) => library_error(error).into_response(),
        Err(error) => library_error(error).into_response(),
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
    let is_board_image = is_board_image_asset(&resource_path);
    let media_type = mime_guess::from_path(&resource_path).first_or_octet_stream();
    let path = if is_snapshot {
        Ok(super::paths::showfile_snapshot_path_in_dir(&show_data_dir))
    } else {
        ShowAssets::at(&show_data_dir).path(&resource_path)
    };
    let path = match path {
        Ok(path) if path.is_file() => path,
        Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
            tracing::warn!(resource_path, %error, "Rejected a showfile resource");
            return showfile_resource_error(
                StatusCode::BAD_REQUEST,
                "invalid showfile resource path",
            );
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(resource_path, %error, "Cannot serve a showfile resource");
            return showfile_resource_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to resolve showfile resource",
            );
        }
        _ => {
            return showfile_resource_error(StatusCode::NOT_FOUND, "showfile resource not found");
        }
    };

    if is_snapshot {
        return match tokio::task::spawn_blocking(move || {
            super::snapshot::read_showfile_json_from_path(&path)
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
    let mut service = ServeFile::new_with_mime(path, &media_type);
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
        Ok(Ok(response)) => without_showfile_resource_cache(Json(response).into_response()),
        Ok(Err(error)) => library_error(error).into_response(),
        Err(error) => library_error(error).into_response(),
    }
}

/// Return lightweight available-draft metadata for one requested showfile.
async fn get_available_showfile_draft(
    AxumPath(id): AxumPath<nightfall::prelude::ShowfileId>,
) -> Result<Response, ApiProblem<ShowfileProblemCode>> {
    let draft = tokio::task::spawn_blocking(move || {
        let (path, name) = lookup_show(id)?;
        super::listing::available_showfile_draft(&name, &path).map_err(library_error)
    })
    .await
    .map_err(library_error)??;
    Ok(without_showfile_resource_cache(
        Json(AvailableShowfileDraftResponse { draft }).into_response(),
    ))
}
