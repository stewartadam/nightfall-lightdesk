// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! HTTP accepts validated bytes. Only domain commands grant the show a reference.

use std::io::{Read, Seek, SeekFrom};

use axum::{
    Json,
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;

use super::*;
use crate::showfiles::{
    board_images::{BOARD_IMAGE_UPLOAD_LIMIT_BYTES, normalize_board_image},
    http_routes::board_image_response,
};

/// Upload and delivery errors for media in the mounted show.
#[typeshare::typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum AssetProblemCode {
    #[serde(rename = "asset.multipart")]
    Multipart,
    #[serde(rename = "asset.unavailable")]
    Unavailable,
    #[serde(rename = "asset.storage")]
    Storage,
    #[serde(rename = "asset.invalid")]
    Invalid,
    #[serde(rename = "asset.busy")]
    Busy,
    #[serde(rename = "asset.conflict")]
    Conflict,
    #[serde(rename = "asset.limit")]
    Limit,
    #[serde(rename = "asset.range")]
    Range,
}

impl nightfall_websocket::prelude::ProblemCode for AssetProblemCode {
    /// Pair each public code with its only valid HTTP status.
    fn status(&self) -> StatusCode {
        match self {
            Self::Multipart | Self::Invalid => StatusCode::BAD_REQUEST,
            Self::Unavailable => StatusCode::NOT_FOUND,
            Self::Storage => StatusCode::INTERNAL_SERVER_ERROR,
            Self::Busy => StatusCode::TOO_MANY_REQUESTS,
            Self::Conflict => StatusCode::CONFLICT,
            Self::Limit => StatusCode::PAYLOAD_TOO_LARGE,
            Self::Range => StatusCode::RANGE_NOT_SATISFIABLE,
        }
    }
}

const MAX_AUDIO: usize = 512 * 1024 * 1024;
/// Limit concurrent temporary files and image decoders across world changes.
static UPLOAD_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
const TTL: Duration = Duration::from_secs(300);

/// The server classifies uploads without a timeline ID or any feature-specific request fields.
pub(super) fn register(registry: &mut HttpRouteRegistry, hub: MediaHub) {
    registry.register_api(
        "/showfiles/current/assets",
        post(upload)
            .layer(DefaultBodyLimit::max(MAX_AUDIO + 64 * 1024))
            .with_state(hub.clone()),
    );
    registry.register_api(
        "/showfiles/current/assets/{asset_id}",
        get(read).with_state(hub),
    );
}

#[derive(Serialize)]
struct Receipt {
    asset_id: String,
    upload_id: String,
    url: String,
}

/// Return a common refusal without revealing a private storage path.
fn unavailable() -> ApiProblem<AssetProblemCode> {
    ApiProblem::new(
        AssetProblemCode::Unavailable,
        "Media is unavailable in this show",
    )
}

/// Keep internal errors out of the public problem detail.
fn storage_failure(error: impl std::fmt::Display) -> ApiProblem<AssetProblemCode> {
    tracing::warn!(%error,"Media storage failed, request refused");
    ApiProblem::new(AssetProblemCode::Storage, "Could not access media storage")
}

/// Reject malformed files before they can be referenced by an edit.
fn invalid(message: impl Into<String>) -> ApiProblem<AssetProblemCode> {
    ApiProblem::new(AssetProblemCode::Invalid, message)
}

/// Check the container as well as the extension, including common raw MPEG frames.
fn audio_matches(mime: &str, header: &[u8]) -> bool {
    match mime {
        "audio/wav" => header.starts_with(b"RIFF") && header.get(8..12) == Some(b"WAVE"),
        "audio/mp4" => header.get(4..8) == Some(b"ftyp"),
        "audio/mpeg" => {
            header.starts_with(b"ID3")
                || (header.first() == Some(&255) && header.get(1).is_some_and(|b| b & 0xe0 == 0xe0))
        }
        _ => false,
    }
}

/// Normalize images and stage a single bounded file in the show that received the request.
fn stage(
    view: &View,
    mut file: std::fs::File,
    mut filename: String,
    audio: Option<&str>,
) -> Result<(Receipt, Uuid), ApiProblem<AssetProblemCode>> {
    file.rewind().map_err(storage_failure)?;
    let mut input: Box<dyn Read> = if let Some(mime) = audio {
        let mut header = [0; 12];
        file.read_exact(&mut header)
            .map_err(|_| invalid("Incomplete audio file"))?;
        if !audio_matches(mime, &header) {
            return Err(invalid("The audio format does not match the filename"));
        }
        file.rewind().map_err(storage_failure)?;
        Box::new(file)
    } else {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(storage_failure)?;
        let (bytes, extension) = normalize_board_image(&bytes).map_err(invalid)?;
        filename = extension.into();
        Box::new(std::io::Cursor::new(bytes))
    };
    let mut guard = view.storage.lock().expect("media files lock");
    let files = guard.as_mut().ok_or_else(unavailable)?;
    if files.uploads.len() >= 16 {
        return Err(ApiProblem::new(
            AssetProblemCode::Busy,
            "Too many pending uploads",
        ));
    }
    let pending = files.mount.stage(&mut input).map_err(storage_failure)?;
    let asset_id = pending.digest().to_owned();
    let index = files.mount.index();
    let mime = audio.unwrap_or(if filename == "svg" {
        "image/svg+xml"
    } else {
        "image/png"
    });
    if index
        .aliases(&asset_id)
        .any(|name| representation(name) != Some(mime))
    {
        return Err(ApiProblem::new(
            AssetProblemCode::Conflict,
            "Conflicting media types for identical content",
        ));
    }
    let id = Uuid::new_v4();
    files.uploads.insert(
        id,
        Upload {
            pending,
            filename,
            expires: Instant::now() + TTL,
        },
    );
    Ok((
        Receipt {
            url: url(&asset_id),
            asset_id,
            upload_id: id.to_string(),
        },
        id,
    ))
}

/// Stream fields to an anonymous temporary file so large tracks never fill the async heap.
async fn upload(
    State(hub): State<MediaHub>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiProblem<AssetProblemCode>> {
    let _slot = UPLOAD_SLOTS.try_acquire().map_err(|_| {
        ApiProblem::new(
            AssetProblemCode::Busy,
            "Two uploads are already in progress",
        )
    })?;
    let view = hub.view().ok_or_else(unavailable)?;
    let mut field = multipart
        .next_field()
        .await
        .map_err(|_| invalid("Invalid multipart upload"))?
        .ok_or_else(|| invalid("Missing media file"))?;
    let filename = field.file_name().unwrap_or_default().to_owned();
    if filename.len() > 192 {
        return Err(invalid("Filename is too long"));
    }
    let audio = representation(&format!("timeline-audio/{filename}"));
    let limit = if audio.is_some() {
        MAX_AUDIO
    } else {
        BOARD_IMAGE_UPLOAD_LIMIT_BYTES
    };
    let temporary = tokio::task::spawn_blocking(tempfile::tempfile)
        .await
        .map_err(storage_failure)?
        .map_err(storage_failure)?;
    let mut file = tokio::fs::File::from_std(temporary);
    let mut size = 0;
    while let Some(chunk) = field.chunk().await.map_err(|e| {
        ApiProblem::new(
            match e.status() {
                StatusCode::PAYLOAD_TOO_LARGE => AssetProblemCode::Limit,
                StatusCode::INTERNAL_SERVER_ERROR => AssetProblemCode::Storage,
                _ => AssetProblemCode::Multipart,
            },
            "Invalid upload body",
        )
    })? {
        size += chunk.len();
        if size > limit {
            return Err(ApiProblem::new(
                AssetProblemCode::Limit,
                if audio.is_some() {
                    "Audio can be at most 512 MB"
                } else {
                    "Images can be at most 5 MB"
                },
            ));
        }
        file.write_all(&chunk).await.map_err(storage_failure)?;
    }
    drop(field);
    if size == 0
        || multipart
            .next_field()
            .await
            .map_err(|_| invalid("Invalid upload"))?
            .is_some()
    {
        return Err(invalid("Upload one nonempty file"));
    }
    let file = file.into_std().await;
    let worker = view.clone();
    let (receipt, id) = tokio::task::spawn_blocking(move || stage(&worker, file, filename, audio))
        .await
        .map_err(storage_failure)??;
    let storage = Arc::downgrade(&view.storage);
    tokio::spawn(async move {
        tokio::time::sleep(TTL).await;
        tokio::task::spawn_blocking(move || {
            if let Some(storage) = storage.upgrade()
                && let Ok(mut guard) = storage.lock()
                && let Some(files) = guard.as_mut()
            {
                files.uploads.remove(&id);
            }
        })
        .await
        .ok();
    });
    if !hub.current(&view) {
        return Err(unavailable());
    }
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, receipt.url.clone())],
        Json(receipt),
    ))
}

/// Resolve an approved ID to a verified open file, preserving the handle for streaming.
async fn read(
    State(hub): State<MediaHub>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiProblem<AssetProblemCode>> {
    let view = hub.view().ok_or_else(unavailable)?;
    let worker = view.clone();
    let (file, mime) = tokio::task::spawn_blocking(move || {
        let guard = worker.storage.lock().ok()?;
        let mount = &guard.as_ref()?.mount;
        let index = mount.index();
        let mime = content_type(&index, &id)?;
        let urls = worker.urls.get()?;
        if !index
            .aliases(&id)
            .any(|name| urls.0.get(name) == Some(&url(&id)))
        {
            return None;
        }
        Some((mount.open(&id).ok()?, mime))
    })
    .await
    .map_err(storage_failure)?
    .ok_or_else(unavailable)?;
    if !hub.view().is_some_and(|v| Arc::ptr_eq(&view, &v)) {
        return Err(unavailable());
    }
    stream(file, mime, &headers)
}

/// Serve single byte ranges directly from the checked file. Reject unsatisfiable requests.
fn stream(
    mut file: std::fs::File,
    mime: &str,
    headers: &HeaderMap,
) -> Result<Response, ApiProblem<AssetProblemCode>> {
    let len = file.metadata().map_err(storage_failure)?.len();
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    let mut count = len;
    if let Some(range) = headers.get(header::RANGE) {
        let ranges = range
            .to_str()
            .ok()
            .and_then(|s| http_range_header::parse_range_header(s).ok())
            .and_then(|r| r.validate(len).ok());
        let Some([range]) = ranges.as_deref() else {
            let mut failure =
                ApiProblem::new(AssetProblemCode::Range, "Invalid byte range").into_response();
            failure.headers_mut().insert(
                header::CONTENT_RANGE,
                format!("bytes */{len}").parse().unwrap(),
            );
            return Ok(failure);
        };
        file.seek(SeekFrom::Start(*range.start()))
            .map_err(storage_failure)?;
        count = range.end() - range.start() + 1;
        response = response.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{len}", range.start(), range.end()),
        );
    }
    let stream = ReaderStream::new(tokio::fs::File::from_std(file).take(count));
    let response = response
        .header(header::CONTENT_LENGTH, count)
        .body(Body::from_stream(stream))
        .map_err(storage_failure)?;
    Ok(if mime.starts_with("image/") {
        board_image_response(response)
    } else {
        response
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::super::commands::{MediaCommand, MediaTicket};
    use super::*;

    /// Open a new mount even when a test reuses the same draft directory.
    fn mount(folder: &std::path::Path, names: BTreeSet<String>) -> Arc<View> {
        let view = Arc::new(View {
            folder: folder.into(),
            names,
            storage: Storage::default(),
            urls: OnceLock::new(),
        });
        let urls = view.resolve(&mut view.storage.lock().unwrap()).unwrap();
        view.urls.set(urls).ok().unwrap();
        view
    }

    /// Prepare an inert image through the same normalization and staging as the multipart route.
    fn image(view: &View) -> Receipt {
        let mut input = tempfile::tempfile().unwrap();
        input
            .write_all(br#"<svg xmlns="http://www.w3.org/2000/svg"></svg>"#)
            .unwrap();
        stage(view, input, "image.svg".into(), None).unwrap().0
    }

    /// Only a live reference grants a read. Replaying the ticket in the same or a new mount fails.
    #[tokio::test]
    async fn media_requires_a_current_reference() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join(DRAFT_DIR);
        let view = mount(&folder, BTreeSet::new());
        let hub = MediaHub::default();
        *hub.0.write().unwrap() = Some(view.clone());
        let receipt = image(&view);
        let id = receipt.asset_id;
        let command = MediaCommand::AttachBoardImage {
            board_uid: Uuid::nil(),
            element_uid: Uuid::nil(),
            ticket: MediaTicket {
                asset_id: id.clone(),
                upload_id: receipt.upload_id,
            },
        };
        assert!(command.attach(&mount(&folder, BTreeSet::new())).is_err());
        let name = command.attach(&view).unwrap();
        assert!(command.attach(&view).is_err());
        assert_eq!(image(&view).asset_id, id);
        assert!(
            read(State(hub.clone()), Path(id.clone()), HeaderMap::new())
                .await
                .is_err()
        );
        *hub.0.write().unwrap() = Some(mount(&folder, [name].into()));
        let response = read(State(hub), Path(id), HeaderMap::new()).await.unwrap();
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/svg+xml");
        assert_eq!(
            response.headers()[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff"
        );
        assert!(
            response.headers()[header::CONTENT_SECURITY_POLICY]
                .to_str()
                .unwrap()
                .contains("sandbox")
        );
    }

    /// A conflicting extension cannot reinterpret a single ID, even for an imported show.
    #[test]
    fn conflicting_aliases_have_no_public_url() {
        let dir = tempfile::tempdir().unwrap();
        let assets = ShowAssets::at(dir.path());
        let names = ["timeline-audio/a.wav", "timeline-audio/b.mp3"];
        for name in names {
            assets.add(name, &b"same"[..]).unwrap();
        }
        let view = mount(dir.path(), names.map(str::to_owned).into());
        assert!(view.urls.get().unwrap().0.is_empty());
    }
}
