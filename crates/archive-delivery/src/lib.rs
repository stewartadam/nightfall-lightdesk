// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Lazy delivery of approved ZIP entries. Callers decide which entries are part of their
//! format. An HTTP parameter never selects a local file or an unlisted member.

use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

use axum::{
    body::Body,
    extract::{Path as RoutePath, State},
    http::{StatusCode, header},
    response::Response,
    routing::get,
};
use nightfall_websocket::prelude::*;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use zip::ZipArchive;

/// Errors for approved files in a model or fixture archive.
#[typeshare::typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum ArchiveProblemCode {
    #[serde(rename = "archive.missing")]
    Missing,
}

impl nightfall_websocket::prelude::ProblemCode for ArchiveProblemCode {
    /// Pair each public code with its only valid HTTP status.
    fn status(&self) -> StatusCode {
        match self {
            Self::Missing => StatusCode::NOT_FOUND,
        }
    }
}

/// Size limits apply both to declared sizes and actual decompressed data.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Kind {
    Glb,
    ThreeDs,
    Png,
}

impl Kind {
    /// Return the type, signature and maximum bytes for one permitted representation.
    fn policy(self) -> (&'static str, &'static [u8], u64) {
        match self {
            Self::Glb => ("model/gltf-binary", b"glTF", 128 << 20),
            Self::ThreeDs => ("model/x.3ds", b"MM", 128 << 20),
            Self::Png => ("image/png", b"\x89PNG\r\n\x1a\n", 16 << 20),
        }
    }
}

/// Reject names whose components have alternate interpretations after URL decoding.
pub fn safe_name(name: &str) -> bool {
    !name.contains(['\\', ':', '%'])
        && !name.chars().any(char::is_control)
        && name.split('/').all(|s| !matches!(s, "" | "." | ".."))
}

/// Read at most one byte past the limit, even if a corrupt header understates the size.
pub fn bounded(reader: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    reader.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive entry too large",
        ));
    }
    Ok(data)
}

/// Keep the exact compressed bytes for one operation, including when a writer edits in place.
pub fn snapshot(path: &Path) -> io::Result<Vec<u8>> {
    bounded(File::open(path)?, 256 << 20)
}

/// One archive's allowlist, constructed on the scanning worker without inflating media.
#[derive(Debug, Clone, Default)]
pub struct Archive {
    revision: String,
    entries: HashMap<String, Kind>,
}

impl Archive {
    /// Intersect metadata references with actual regular files from the ZIP directory.
    pub fn index(
        path: &Path,
        approved: impl IntoIterator<Item = (String, Kind)>,
    ) -> io::Result<Self> {
        Self::from_bytes(&snapshot(path)?, approved)
    }

    /// Derive delivery identity and entry permissions from one immutable snapshot.
    pub fn from_bytes(
        bytes: &[u8],
        approved: impl IntoIterator<Item = (String, Kind)>,
    ) -> io::Result<Self> {
        let revision = nightfall_showfile_storage::reader_digest(bytes)?;
        let mut archive = ZipArchive::new(Cursor::new(bytes))?;
        if archive.has_duplicate_names() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "duplicate archive entries",
            ));
        }
        let mut seen = HashSet::new();
        let mut ambiguous = HashSet::new();
        for name in archive.file_names() {
            let key = name?.replace('\\', "/").to_lowercase();
            if !seen.insert(key.clone()) {
                ambiguous.insert(key);
            }
        }
        let mut entries = HashMap::new();
        for (name, kind) in approved {
            if !safe_name(&name) || ambiguous.contains(&name.to_lowercase()) {
                continue;
            }
            let Some(index) = archive.index_for_name(&name) else {
                continue;
            };
            let entry = archive.by_index_raw(index)?;
            if entry.is_file()
                && !entry.is_symlink()
                && entry.size() > 0
                && entry.size() <= kind.policy().2
            {
                entries.insert(name, kind);
            }
        }
        Ok(Self { revision, entries })
    }

    /// Return a complete backend-relative URL only for an approved member.
    pub fn url(&self, root: &str, name: &str) -> Option<String> {
        self.entries.get(name)?;
        const ESCAPE: &percent_encoding::AsciiSet =
            &NON_ALPHANUMERIC.remove(b'.').remove(b'-').remove(b'_');
        let path = name
            .split('/')
            .map(|part| utf8_percent_encode(part, ESCAPE).to_string())
            .collect::<Vec<_>>()
            .join("/");
        Some(api_path(&format!("/{root}/{}/{path}", self.revision)))
    }
}

/// A source resolves its own current path, including a show asset moved into storage.
#[derive(Clone)]
pub struct Source {
    archive: Arc<Archive>,
    resolve: Arc<dyn Fn() -> io::Result<PathBuf> + Send + Sync>,
}

impl Source {
    /// Bind a scan to an authorized library or show source.
    pub fn new(
        archive: Arc<Archive>,
        resolve: impl Fn() -> io::Result<PathBuf> + Send + Sync + 'static,
    ) -> Self {
        Self {
            archive,
            resolve: Arc::new(resolve),
        }
    }

    /// Check the same snapshot we extract from, so replacement cannot change an immutable URL.
    pub fn extract(&self, name: &str) -> Option<(&'static str, Vec<u8>)> {
        let (mime, prefix, limit) = self.archive.entries.get(name)?.policy();
        let bytes = snapshot(&(self.resolve)().ok()?).ok()?;
        if nightfall_showfile_storage::reader_digest(bytes.as_slice()).ok()?
            != self.archive.revision
        {
            return None;
        }
        let mut zip = ZipArchive::new(Cursor::new(bytes)).ok()?;
        let member = zip.by_name(name).ok()?;
        if member.size() > limit {
            return None;
        }
        let data = bounded(member, limit).ok()?;
        data.starts_with(prefix).then_some((mime, data))
    }
}

/// A separate index for each format and world. Scans atomically revoke previous sources.
#[derive(Clone, Default)]
pub struct Delivery(Arc<RwLock<HashMap<String, Vec<Source>>>>);

impl Delivery {
    /// Mount the one read handler under the format owner's versioned route.
    pub fn register(&self, routes: &mut HttpRouteRegistry, root: &str) {
        routes.register_api(
            &format!("/{root}/{{revision}}/{{*path}}"),
            get(serve).with_state(self.clone()),
        );
    }

    /// Keep identical copies from every authorized scope for fallback.
    pub fn replace(&self, sources: impl IntoIterator<Item = Source>) {
        let mut index = HashMap::<String, Vec<Source>>::new();
        for source in sources {
            index
                .entry(source.archive.revision.clone())
                .or_default()
                .push(source);
        }
        *self.0.write().expect("archive index lock") = index;
    }
}

/// Bound concurrent extraction, releasing the publication lock before waiting for disk.
async fn serve(
    State(index): State<Delivery>,
    RoutePath((revision, path)): RoutePath<(String, String)>,
) -> Result<Response, ApiProblem<ArchiveProblemCode>> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let missing = || ApiProblem::new(ArchiveProblemCode::Missing, "Archive resource unavailable");
    if !safe_name(&path) {
        return Err(missing());
    }
    let permit = SLOTS.acquire().await.map_err(|_| missing())?;
    let sources = index
        .0
        .read()
        .ok()
        .and_then(|i| i.get(&revision).cloned())
        .ok_or_else(missing)?;
    let (mime, bytes) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        sources.iter().find_map(|s| s.extract(&path))
    })
    .await
    .map_err(|_| missing())?
    .ok_or_else(missing)?;
    if !index.0.read().is_ok_and(|i| i.contains_key(&revision)) {
        return Err(missing());
    }
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(
            header::CACHE_CONTROL,
            "private, max-age=31536000, immutable",
        )
        .body(Body::from(bytes))
        .expect("static archive headers"))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    /// Include a private entry and an undeclared model beside the approved resource.
    fn write_archive(path: &Path, data: &[u8]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, bytes) in [
            ("model.glb", data),
            ("private.json", b"{}".as_slice()),
            ("other.glb", b"glTF".as_slice()),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    /// A changed file stops serving its old revision, but another scope can still supply it.
    #[tokio::test]
    async fn only_verified_members_survive_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("library.zip");
        let b = dir.path().join("show.zip");
        write_archive(&a, b"glTFone");
        std::fs::copy(&a, &b).unwrap();
        let archive = Arc::new(Archive::index(&a, [("model.glb".into(), Kind::Glb)]).unwrap());
        assert_eq!(archive.revision.len(), 64);
        assert!(archive.url("object-models", "private.json").is_none());
        let index = Delivery::default();
        index.replace(
            [a.clone(), b.clone()]
                .map(|path| Source::new(archive.clone(), move || Ok(path.clone()))),
        );
        let fetch = |path: &str| {
            serve(
                State(index.clone()),
                RoutePath((archive.revision.clone(), path.to_owned())),
            )
        };
        for path in [
            "private.json",
            "other.glb",
            "../model.glb",
            "%2e%2e/model.glb",
            "/model.glb",
            "a\\model.glb",
        ] {
            assert!(fetch(path).await.is_err());
        }
        write_archive(&a, b"glTFtwo");
        let response = fetch("model.glb").await.unwrap();
        assert_eq!(
            response.headers()[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff"
        );
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 32)
                .await
                .unwrap(),
            b"glTFone".as_slice()
        );
        std::fs::remove_file(&b).unwrap();
        assert!(fetch("model.glb").await.is_err());
    }

    /// Enforce the actual byte count independently of any declared length.
    #[test]
    fn bounded_reads_reject_overflow() {
        assert_eq!(bounded(b"1234".as_slice(), 4).unwrap(), b"1234");
        assert!(bounded(b"12345".as_slice(), 4).is_err());
    }
}
