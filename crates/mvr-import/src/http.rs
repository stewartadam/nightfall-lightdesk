// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The HTTP route that receives an MVR file and reads it for import.
//!
//! MVR files that include venue models can be hundreds of megabytes, too large for a
//! websocket command, so the client uploads the file here and gets back a session ID to
//! preview and import with.

use axum::{
    Json,
    extract::{DefaultBodyLimit, Multipart, multipart::MultipartError},
    http::StatusCode,
    routing::post,
};
use nightfall_websocket::prelude::{ApiProblem, HttpRouteRegistry};
use tokio::io::AsyncWriteExt;

use crate::preview::RigUploadResponse;
use crate::rig::read_rig_file;
use crate::sessions::RigImportSessions;

/// Failures while receiving and reading an MVR file.
#[typeshare::typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum MvrImportProblemCode {
    #[serde(rename = "mvr.multipart")]
    Multipart,
    #[serde(rename = "mvr.invalid")]
    Invalid,
    #[serde(rename = "mvr.storage")]
    Storage,
    #[serde(rename = "mvr.upload")]
    Upload,
    #[serde(rename = "mvr.too_large")]
    TooLarge,
}

impl nightfall_websocket::prelude::ProblemCode for MvrImportProblemCode {
    /// Pair each public code with its only valid HTTP status.
    fn status(&self) -> StatusCode {
        match self {
            Self::Multipart | Self::Upload => StatusCode::BAD_REQUEST,
            Self::Invalid => StatusCode::UNPROCESSABLE_ENTITY,
            Self::Storage => StatusCode::INTERNAL_SERVER_ERROR,
            Self::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        }
    }
}

/// Path of the upload route.
pub const UPLOAD_PATH: &str = "/mvr/import";

/// Largest MVR file accepted, in bytes.
pub const UPLOAD_LIMIT_BYTES: usize = 1024 * 1024 * 1024;

/// Allow bounded multipart framing in addition to the per-file limit.
pub fn register_rig_import_routes(registry: &mut HttpRouteRegistry, sessions: RigImportSessions) {
    registry.register_api(
        UPLOAD_PATH,
        post(move |body: Multipart| upload_rig(body, sessions.clone()))
            .layer(DefaultBodyLimit::max(UPLOAD_LIMIT_BYTES + (64 << 10))),
    );
}

/// Publish a session only after receiving exactly one complete file and parsing it off-thread.
async fn upload_rig(
    body: Multipart,
    sessions: RigImportSessions,
) -> Result<Json<RigUploadResponse>, ApiProblem<MvrImportProblemCode>> {
    let (temp, file_name) = receive_body(body, UPLOAD_LIMIT_BYTES).await?;
    let rig = tokio::task::spawn_blocking(move || read_rig_file(temp.path(), &file_name))
        .await
        .map_err(storage_error)?
        .map_err(|error| ApiProblem::new(MvrImportProblemCode::Invalid, error.to_string()))?;
    Ok(Json(RigUploadResponse {
        session: sessions.insert(rig),
    }))
}

/// Keep local paths out of upload failures.
fn storage_error(error: impl std::fmt::Display) -> ApiProblem<MvrImportProblemCode> {
    tracing::warn!(%error,"Cannot stage the MVR file, cancelling import");
    ApiProblem::new(
        MvrImportProblemCode::Storage,
        "Could not read the uploaded file.",
    )
}

/// Retain the request size rejection even when the limit is reached inside a part.
fn multipart_error(error: MultipartError) -> ApiProblem<MvrImportProblemCode> {
    ApiProblem::new(
        match error.status() {
            StatusCode::PAYLOAD_TOO_LARGE => MvrImportProblemCode::TooLarge,
            StatusCode::INTERNAL_SERVER_ERROR => MvrImportProblemCode::Storage,
            _ => MvrImportProblemCode::Multipart,
        },
        "Could not read the multipart upload.",
    )
}

/// Treat the name as a display label only, never as a filesystem path.
fn invalid_upload() -> ApiProblem<MvrImportProblemCode> {
    ApiProblem::new(
        MvrImportProblemCode::Upload,
        "Upload one nonempty MVR file with a file name.",
    )
}

/// Bound the actual file independently of the declared request length or multipart framing.
async fn receive_body(
    mut body: Multipart,
    limit: usize,
) -> Result<(tempfile::NamedTempFile, String), ApiProblem<MvrImportProblemCode>> {
    let mut field = body
        .next_field()
        .await
        .map_err(multipart_error)?
        .ok_or_else(invalid_upload)?;
    if field.name() != Some("file") {
        return Err(invalid_upload());
    }
    let name = field
        .file_name()
        .and_then(|name| name.rsplit(['/', '\\']).next())
        .filter(|name| !name.trim().is_empty() && !name.chars().any(char::is_control))
        .ok_or_else(invalid_upload)?
        .to_owned();
    let temp = tempfile::Builder::new()
        .prefix("nightfall-rig-upload-")
        .suffix(".mvr")
        .tempfile()
        .map_err(storage_error)?;
    let mut output = tokio::fs::File::from_std(temp.reopen().map_err(storage_error)?);
    let mut received = 0;
    while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
        if chunk.len() > limit - received {
            return Err(ApiProblem::new(
                MvrImportProblemCode::TooLarge,
                "The file is larger than 1 GiB.",
            ));
        }
        received += chunk.len();
        output.write_all(&chunk).await.map_err(storage_error)?;
    }
    drop(field);
    if received == 0 || body.next_field().await.map_err(multipart_error)?.is_some() {
        return Err(invalid_upload());
    }
    output.flush().await.map_err(storage_error)?;
    Ok((temp, name))
}

#[cfg(test)]
mod tests {
    use axum::{body::Body, extract::FromRequest, http::Request, response::IntoResponse};

    use super::*;

    /// Feed a file without a Content-Length header, including an ignored query name.
    async fn multipart(parts: &[&str]) -> Multipart {
        let mut data = String::new();
        for payload in parts {
            data.push_str(&format!("--rig\r\nContent-Disposition: form-data; name=\"file\"; filename=\"stage.mvr\"\r\n\r\n{payload}\r\n"));
        }
        data.push_str("--rig--\r\n");
        let request = Request::builder()
            .uri("/?name=other.mvr")
            .header("content-type", "multipart/form-data; boundary=rig")
            .body(Body::from(data))
            .unwrap();
        Multipart::from_request(request, &()).await.unwrap()
    }

    /// Accept exactly the limit and discard the temporary file on any invalid upload.
    #[tokio::test]
    async fn file_limit_and_filename_come_from_the_part() {
        let (file, name) = receive_body(multipart(&["1234"]).await, 4).await.unwrap();
        assert_eq!(name, "stage.mvr");
        assert_eq!(std::fs::read(file.path()).unwrap(), b"1234");
        for (parts, status) in [
            (vec!["12345"], StatusCode::PAYLOAD_TOO_LARGE),
            (vec![""], StatusCode::BAD_REQUEST),
            (vec!["a", "b"], StatusCode::BAD_REQUEST),
        ] {
            let error = receive_body(multipart(&parts).await, 4).await.unwrap_err();
            assert_eq!(error.into_response().status(), status);
        }
    }
}
