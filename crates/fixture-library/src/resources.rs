// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Fixture library resources (meshes and wheel images) read from indexed archives.
//!
//! The desktop serves these over HTTP and the browser demo answers the same
//! routes from its engine, so the lookups here return a transport-neutral
//! [`ArchiveResource`]. Every lookup checks its archive path against
//! [`IndexedArchives`] before reading the archive.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use bevy_ecs::prelude::Resource;

use crate::mesh::{MeshExtractionError, decode_gdtf_path, extract_mesh_from_gdtf};
use crate::wheel_media::{WheelMediaError, extract_wheel_media};

/// Route prefix for meshes, followed by `{gdtf_path}/{model_name}`.
pub const MESH_ROUTE_PREFIX: &str = "/api/mesh/";

/// Route prefix for wheel images, followed by `{gdtf_path}/{media_name}`.
pub const WHEEL_MEDIA_ROUTE_PREFIX: &str = "/api/gdtf-wheel/";

/// Cache policy for archive resources, which are addressed by archive path and never change in place.
pub const IMMUTABLE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

/// Archive files the fixture library currently indexes.
///
/// Resource routes decode a filesystem path from the URL; only paths in this
/// set are opened, so a request cannot make the server parse arbitrary files.
/// Shared with route handlers and refreshed whenever the library changes.
#[derive(Resource, Clone, Default)]
pub struct IndexedArchives(Arc<RwLock<HashSet<PathBuf>>>);

impl IndexedArchives {
    /// Replaces the indexed set with `paths`, resolving each to its canonical form.
    pub fn replace(&self, paths: impl IntoIterator<Item = PathBuf>) {
        let canonical = paths
            .into_iter()
            .filter_map(|path| canonical_archive_path(&path))
            .collect();
        if let Ok(mut set) = self.0.write() {
            *set = canonical;
        }
    }

    /// Returns whether `path` resolves to an indexed archive.
    pub fn contains(&self, path: &str) -> bool {
        let Some(canonical) = canonical_archive_path(Path::new(path)) else {
            return false;
        };
        self.0.read().is_ok_and(|set| set.contains(&canonical))
    }
}

/// Resolves an existing archive path to the form [`IndexedArchives`] compares.
///
/// Native builds canonicalize through the filesystem. WASI has no
/// `canonicalize` and no symbolic links, so there an absolute path without
/// `..` components that names an existing file is used as written, minus `.`
/// components.
fn canonical_archive_path(path: &Path) -> Option<PathBuf> {
    #[cfg(not(target_os = "wasi"))]
    {
        path.canonicalize().ok()
    }
    #[cfg(target_os = "wasi")]
    {
        use std::path::Component;

        if !path.is_absolute()
            || path
                .components()
                .any(|component| component == Component::ParentDir)
            || !path.is_file()
        {
            return None;
        }
        Some(path.components().collect())
    }
}

/// A resource lookup outcome: an HTTP status, its content type and the body bytes.
#[derive(Debug)]
pub struct ArchiveResource {
    /// HTTP status code for the response.
    pub status: u16,
    /// Content type of `body`.
    pub content_type: &'static str,
    /// Whether the response may be cached forever (only successful reads).
    pub immutable: bool,
    /// Response body: the resource bytes, or a short diagnostic message.
    pub body: Vec<u8>,
}

impl ArchiveResource {
    /// Builds a successful, immutable resource response.
    fn found(content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status: 200,
            content_type,
            immutable: true,
            body,
        }
    }

    /// Builds an error response with a short plain-text diagnostic.
    fn failed(status: u16, message: &'static str) -> Self {
        Self {
            status,
            content_type: "text/plain; charset=utf-8",
            immutable: false,
            body: message.as_bytes().to_vec(),
        }
    }
}

/// Decodes a URL-encoded archive path and checks it is indexed, or returns the error response.
///
/// Checking resolves the path, which touches the filesystem, so native callers
/// run this on the blocking pool alongside the archive read.
fn indexed_archive_path(
    encoded: &str,
    archives: &IndexedArchives,
) -> Result<String, ArchiveResource> {
    let path = decode_gdtf_path(encoded)
        .map_err(|_| ArchiveResource::failed(400, "Invalid archive path"))?;
    if !archives.contains(&path) {
        tracing::warn!(
            path,
            "Refusing to serve a resource from an unindexed archive"
        );
        return Err(ArchiveResource::failed(404, "GDTF file not found"));
    }
    Ok(path)
}

/// Reads a mesh from an indexed archive and maps the outcome to a response.
///
/// The GDTF path is base64url-encoded in the URL to handle special characters.
pub fn mesh_resource(
    encoded: &str,
    model_name: &str,
    archives: &IndexedArchives,
) -> ArchiveResource {
    let gdtf_path = match indexed_archive_path(encoded, archives) {
        Ok(path) => path,
        Err(response) => return response,
    };

    tracing::debug!("Serving mesh '{}' from GDTF: {}", model_name, gdtf_path);

    match extract_mesh_from_gdtf(Path::new(&gdtf_path), model_name) {
        Ok(mesh) => ArchiveResource::found(mesh.format.content_type(), mesh.data),
        Err(MeshExtractionError::FileNotFound(_)) => {
            tracing::warn!("GDTF file not found: {}", gdtf_path);
            ArchiveResource::failed(404, "GDTF file not found")
        }
        Err(MeshExtractionError::ParseError(msg)) => {
            tracing::warn!("Failed to parse GDTF file {}: {}", gdtf_path, msg);
            ArchiveResource::failed(500, "Failed to parse GDTF file")
        }
        Err(MeshExtractionError::MeshNotFound(_)) => {
            let gdtf_filename = Path::new(&gdtf_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&gdtf_path);

            tracing::warn!(
                model = model_name,
                gdtf_file = gdtf_filename,
                "Mesh not found in GDTF file",
            );
            ArchiveResource::failed(404, "Mesh not found in GDTF archive")
        }
        Err(MeshExtractionError::IoError(e)) => {
            tracing::warn!("IO error extracting mesh: {}", e);
            ArchiveResource::failed(500, "IO error extracting mesh")
        }
    }
}

/// Reads a wheel slot image (gobo, animation wheel) from an indexed archive as PNG.
///
/// The GDTF path is base64url-encoded in the URL to handle special characters.
/// Status codes separate a missing archive or image (404), a corrupt archive or
/// invalid image (422), and disk failures (500).
pub fn wheel_media_resource(
    encoded: &str,
    media_name: &str,
    archives: &IndexedArchives,
) -> ArchiveResource {
    let gdtf_path = match indexed_archive_path(encoded, archives) {
        Ok(path) => path,
        Err(response) => return response,
    };

    match extract_wheel_media(Path::new(&gdtf_path), media_name) {
        Ok(data) => ArchiveResource::found("image/png", data),
        Err(error @ (WheelMediaError::ArchiveNotFound | WheelMediaError::NotFound)) => {
            tracing::warn!(media = media_name, %error, "Wheel media not served");
            ArchiveResource::failed(404, "Wheel image not found")
        }
        Err(error @ (WheelMediaError::CorruptArchive(_) | WheelMediaError::InvalidImage)) => {
            tracing::warn!(media = media_name, %error, "Rejected wheel image");
            ArchiveResource::failed(422, "Invalid wheel image")
        }
        Err(error @ WheelMediaError::Io(_)) => {
            tracing::warn!(media = media_name, %error, "Failed to read wheel image");
            ArchiveResource::failed(500, "Failed to read wheel image")
        }
    }
}

/// A lookup that reads one named resource from an encoded archive path.
type ResourceLookup = fn(&str, &str, &IndexedArchives) -> ArchiveResource;

/// Answers a mesh or wheel-image route path, or returns `None` for any other path.
///
/// `path` is the percent-decoded request path without a query, such as
/// `/api/mesh/{gdtf_path}/{model_name}`. Both segments must be present and
/// non-empty; a malformed route answers 404.
pub fn archive_route_resource(path: &str, archives: &IndexedArchives) -> Option<ArchiveResource> {
    let (rest, lookup): (&str, ResourceLookup) = match path.strip_prefix(MESH_ROUTE_PREFIX) {
        Some(rest) => (rest, mesh_resource),
        None => (
            path.strip_prefix(WHEEL_MEDIA_ROUTE_PREFIX)?,
            wheel_media_resource,
        ),
    };
    let resource = match rest.split_once('/') {
        Some((archive, name)) if !archive.is_empty() && !name.is_empty() && !name.contains('/') => {
            lookup(archive, name, archives)
        }
        _ => ArchiveResource::failed(404, "Not found"),
    };
    Some(resource)
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    use super::*;
    use crate::testing::{GdtfBuilder, GeometrySpec};
    use crate::wheel_media::tests::PNG;

    /// Writes an archive with one wheel image and returns its path and URL-encoded path.
    fn archive(dir: &Path, name: &str) -> (PathBuf, String) {
        let path = dir.join(name);
        GdtfBuilder::new("Test", name)
            .geometry(GeometrySpec::generic("Base"))
            .file("wheels/stars.png", PNG)
            .write_to(&path);
        let encoded = URL_SAFE_NO_PAD.encode(path.to_string_lossy().as_bytes());
        (path, encoded)
    }

    /// Verifies route paths dispatch to the matching lookup and malformed routes answer 404.
    #[test]
    fn archive_routes_dispatch_by_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let (path, encoded) = archive(dir.path(), "indexed.gdtf");
        let archives = IndexedArchives::default();
        archives.replace([path]);

        let wheel = archive_route_resource(&format!("/api/gdtf-wheel/{encoded}/stars"), &archives)
            .expect("wheel route");
        assert_eq!(wheel.status, 200);
        assert_eq!(wheel.content_type, "image/png");
        assert!(wheel.immutable);

        let mesh = archive_route_resource(&format!("/api/mesh/{encoded}/Missing"), &archives)
            .expect("mesh route");
        assert_eq!(mesh.status, 404);
        assert!(!mesh.immutable);

        let malformed =
            archive_route_resource(&format!("/api/mesh/{encoded}"), &archives).expect("mesh route");
        assert_eq!(malformed.status, 404);
        assert!(archive_route_resource("/api/showfiles", &archives).is_none());
    }
}
