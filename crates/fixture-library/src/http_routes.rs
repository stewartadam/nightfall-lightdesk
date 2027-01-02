// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Project names from fixture metadata onto approved archive entries. Keep references
//! in the importer, with only ordered URLs reaching the renderer.

use std::sync::{Arc, OnceLock};

use bevy_ecs::prelude::*;
use nightfall_archive_delivery::{Archive, Delivery, Kind, Source};
use nightfall_fixtures::geometry::{FixtureMedia, MeshCandidate, MeshFormat};

use crate::{DefinitionFile, FixtureLibraryManager, FixtureSource};

/// Cheap description data shared with an indexing worker. A new scan owns new slots.
#[derive(Clone, Default, Debug)]
pub(crate) struct DeclaredMedia {
    models: Vec<String>,
    wheels: Vec<String>,
    thumbnail: Option<String>,
    pub urls: Arc<OnceLock<FixtureMedia>>,
}

impl DeclaredMedia {
    /// Take only files explicitly referenced by the fixture description.
    pub fn from_description(gdtf: &gdtf::GdtfFile) -> Self {
        let Some(fixture) = gdtf.description.fixture_types.first() else {
            return Self::default();
        };
        Self {
            models: fixture
                .models
                .iter()
                .filter_map(|m| m.file.clone())
                .collect(),
            wheels: fixture
                .wheels
                .iter()
                .flat_map(|w| &w.slots)
                .filter_map(|s| s.media_name.clone())
                .collect(),
            thumbnail: fixture.thumbnail.clone(),
            ..Default::default()
        }
    }

    /// Keep the metadata's spelling as a key, even when it already includes the extension.
    fn entries(&self) -> Vec<(String, Kind)> {
        let mut entries = Vec::new();
        for name in &self.models {
            for (entry, kind, _) in candidates(name) {
                entries.push((entry, kind));
            }
        }
        for wheel in &self.wheels {
            entries.push((wheel_path(wheel), Kind::Png));
        }
        if let Some(name) = &self.thumbnail
            && !name.contains('/')
        {
            entries.push((png_path(name), Kind::Png));
        }
        entries
    }

    /// Publish both formats when available so a client can recover from a decoding error.
    fn publish(&self, archive: &Archive) -> FixtureMedia {
        let mut media = FixtureMedia::default();
        for name in &self.models {
            let urls: Vec<_> = candidates(name)
                .into_iter()
                .filter_map(|(path, _, format)| {
                    Some(MeshCandidate {
                        format,
                        url: archive.url("gdtf", &path)?,
                    })
                })
                .collect();
            if !urls.is_empty() {
                media.models.insert(name.clone(), urls);
            }
        }
        for name in &self.wheels {
            if let Some(url) = archive.url("gdtf", &wheel_path(name)) {
                media.wheels.insert(name.clone(), url);
            }
        }
        media.thumbnail = self
            .thumbnail
            .as_ref()
            .and_then(|n| archive.url("gdtf", &png_path(n)));
        media
    }
}

/// The renderer gets candidates in this order, each with its own decoder.
fn candidates(name: &str) -> [(String, Kind, MeshFormat); 2] {
    [
        (
            format!("models/gltf/{name}.glb"),
            Kind::Glb,
            MeshFormat::Glb,
        ),
        (
            format!("models/3ds/{name}.3ds"),
            Kind::ThreeDs,
            MeshFormat::Max3ds,
        ),
    ]
}

/// Normalize authoring tools that include a PNG extension.
fn png_path(name: &str) -> String {
    format!("{}.png", name.strip_suffix(".png").unwrap_or(name))
}

/// Resolve a wheel slot in its format-defined directory.
pub(crate) fn wheel_path(name: &str) -> String {
    format!("wheels/{}", png_path(name))
}

/// Hold results until the engine can install the whole generation in one update.
struct Scanned {
    sources: Vec<Source>,
    urls: Vec<(DeclaredMedia, FixtureMedia)>,
}

#[derive(Default, Resource)]
pub(crate) struct IndexedArchives {
    pub delivery: Delivery,
    pending: Option<tokio::sync::oneshot::Receiver<Scanned>>,
}

impl IndexedArchives {
    /// Revoke old sources now. Replacing the receiver discards late results after a rescan.
    pub fn start(&mut self, library: &FixtureLibraryManager) {
        self.delivery.replace([]);
        let profiles = library
            .list_fixtures()
            .into_iter()
            .filter_map(|profile| {
                let FixtureSource::Gdtf(metadata) = &profile.source else {
                    return None;
                };
                Some((
                    metadata.media.clone(),
                    library.definition_copies(profile),
                    profile.revision.clone(),
                ))
            })
            .collect::<Vec<_>>();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.pending = Some(receiver);
        bevy_tasks::IoTaskPool::get()
            .spawn(async move {
                let mut ready = Scanned {
                    sources: Vec::new(),
                    urls: Vec::new(),
                };
                for (declared, files, identity) in profiles {
                    if sender.is_closed() {
                        return;
                    }
                    let Some(archive) = files
                        .iter()
                        .find_map(|file| index(file, &identity, &declared))
                    else {
                        continue;
                    };
                    ready
                        .urls
                        .push((declared.clone(), declared.publish(&archive)));
                    let archive = Arc::new(archive);
                    for file in files {
                        ready
                            .sources
                            .push(Source::new(archive.clone(), move || file.path()));
                    }
                }
                let _ = sender.send(ready);
            })
            .detach();
    }

    /// Install all authorized sources before republishing fixture geometry.
    pub fn publish(&mut self) -> bool {
        let Some(receiver) = &mut self.pending else {
            return false;
        };
        match receiver.try_recv() {
            Ok(ready) => {
                self.pending = None;
                self.delivery.replace(ready.sources);
                for (declared, urls) in ready.urls {
                    let _ = declared.urls.set(urls);
                }
                true
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => false,
            Err(_) => {
                self.pending = None;
                tracing::warn!("GDTF indexing stopped, archive media unavailable");
                false
            }
        }
    }
}

/// Skip replaced files while the directory watcher prepares a fresh scan.
fn index(file: &DefinitionFile, identity: &str, declared: &DeclaredMedia) -> Option<Archive> {
    let path = file.path().ok()?;
    let bytes = nightfall_archive_delivery::snapshot(&path).ok()?;
    if nightfall_fixture_model::prelude::fixture_asset_etag(&bytes) != identity {
        return None;
    }
    Archive::from_bytes(&bytes, declared.entries())
        .map_err(|error| tracing::warn!(%error,"Cannot index GDTF archive, skipping media"))
        .ok()
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    /// Published URLs keep preference order and exclude resources absent from the description.
    #[test]
    fn importer_offers_only_declared_media() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.gdtf");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for name in [
            "models/3ds/Body.3ds",
            "models/gltf/Body.glb",
            "wheels/Stars 1.png",
            "thumbnail.png",
            "wheels/Other.png",
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"not decoded while indexing").unwrap();
        }
        zip.finish().unwrap();
        let declared = DeclaredMedia {
            models: vec!["Body".into()],
            wheels: vec!["Stars 1.png".into(), "Stars 1".into()],
            thumbnail: Some("thumbnail".into()),
            ..Default::default()
        };
        let archive = Archive::index(&path, declared.entries()).unwrap();
        let media = declared.publish(&archive);

        // The packaged copy must publish the same URL even after removing the library file.
        let show = nightfall_show_assets::prelude::ShowAssets::at(
            &dir.path()
                .join("Tour")
                .join(nightfall_show_assets::prelude::DRAFT_DIR),
        );
        show.change(|writer| writer.add_file("fixtures/spot.gdtf", &path))
            .unwrap();
        let identity = crate::manager::fixture_source_version(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let packaged = DefinitionFile::Show {
            assets: show,
            file_name: "spot.gdtf".into(),
        };
        let copy = index(&packaged, &identity, &declared).unwrap();
        assert_eq!(declared.publish(&copy), media);
        assert!(index(&packaged, "stale", &declared).is_none());
        let models = &media.models["Body"];
        assert_eq!(models[0].format, MeshFormat::Glb);
        assert_eq!(models[1].format, MeshFormat::Max3ds);
        assert_ne!(models[0].url, models[1].url);
        assert_eq!(media.wheels["Stars 1"], media.wheels["Stars 1.png"]);
        assert!(media.wheels["Stars 1"].ends_with("/wheels/Stars%201.png"));
        assert!(media.thumbnail.unwrap().ends_with("/thumbnail.png"));
        assert!(archive.url("gdtf", "wheels/Other.png").is_none());
    }
}
