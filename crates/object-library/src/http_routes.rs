// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Resolve library and mounted object tokens to verified model URLs outside the frame loop.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};

use bevy_ecs::prelude::*;
use nightfall_archive_delivery::{Archive, Delivery, Kind, Source};
use nightfall_engine::prelude::*;
use nightfall_scene_objects::prelude::SceneObjectDataProvider;
use nightfall_show_assets::prelude::ShowAssets;

use crate::manager::{
    ObjectLibraryManager, ObjectModelPathScope, decode_object_path, encode_object_path,
    encode_showfile_object_path,
};
use crate::showfile::{SHOWFILE_OBJECT_SNAPSHOTS_DIR, scene_object_model_path};
use crate::websocket::ObjectLibraryWsMessage;

const MODEL: &str = "model.glb";

/// Keep transient URLs out of the saved scene object properties.
#[derive(Default, Resource, PartialEq)]
pub(crate) struct ModelUrls(HashMap<String, String>);

impl ResourceFeed for ModelUrls {
    /// Publish on change and resync so the renderer and both previews use the same revision.
    fn publish(&self, sink: &ClientEventSink) {
        sink.publish(
            DISCRIMINATOR_NON_DROPPABLE,
            &ObjectLibraryWsMessage::ObjectModels(&self.0),
        );
    }
}

#[derive(Default)]
struct Models {
    sources: Vec<Source>,
    urls: ModelUrls,
}

impl Models {
    /// A token can select a model only through this scan of authorized bundles.
    fn add(
        &mut self,
        token: String,
        resolve: impl Fn() -> std::io::Result<PathBuf> + Send + Sync + 'static,
    ) {
        let Ok(path) = resolve() else { return };
        let Ok(archive) = Archive::index(&path, [(MODEL.to_owned(), Kind::Glb)]) else {
            return;
        };
        let Some(url) = archive.url("object-models", MODEL) else {
            return;
        };
        self.urls.0.insert(token, url);
        self.sources.push(Source::new(Arc::new(archive), resolve));
    }

    /// Keep the library revision in the URL when a show has lost its snapshot.
    fn fallback(&mut self, token: &str) {
        let Ok(model) = decode_object_path(token) else {
            return;
        };
        if model.scope != ObjectModelPathScope::ShowfileData || self.urls.0.contains_key(token) {
            return;
        }
        let Some(name) =
            source_bundle_filename_from_snapshot_bundle_filename(&model.bundle_filename)
        else {
            return;
        };
        if let Some(url) = self
            .urls
            .0
            .get(&encode_object_path(Path::new(name)))
            .cloned()
        {
            self.urls.0.insert(token.to_owned(), url);
        }
    }
}

#[derive(Default, Resource)]
pub(crate) struct ModelIndex {
    pub delivery: Delivery,
    folder: Option<PathBuf>,
    tokens: BTreeSet<String>,
    pending: Option<tokio::sync::oneshot::Receiver<Models>>,
}

/// Index a new mount or inventory, ignoring transforms and discarding superseded jobs.
pub(crate) fn refresh(
    library: Res<ObjectLibraryManager>,
    scene: Res<SceneObjectDataProvider>,
    mut index: ResMut<ModelIndex>,
    mut urls: ResMut<ModelUrls>,
) {
    let folder = nightfall::active_show_data_dir();
    let mut rescan = library.is_changed() || folder != index.folder;
    if scene.is_changed() {
        let tokens = scene
            .iter()
            .filter_map(scene_object_model_path)
            .map(str::to_owned)
            .collect();
        if index.tokens != tokens {
            index.tokens = tokens;
            rescan = true;
        }
    }
    if rescan {
        if folder != index.folder || library.is_changed() {
            index.delivery.replace([]);
            urls.set_if_neq(ModelUrls::default());
        }
        index.folder = folder.clone();
        let tokens = index.tokens.clone();
        let paths = library
            .list_objects()
            .into_iter()
            .map(|p| p.file_path.clone())
            .collect::<Vec<_>>();
        let (send, receive) = tokio::sync::oneshot::channel();
        index.pending = Some(receive);
        bevy_tasks::IoTaskPool::get()
            .spawn(async move {
                let mut models = Models::default();
                for path in paths {
                    if send.is_closed() {
                        return;
                    }
                    models.add(encode_object_path(&path), move || Ok(path.clone()));
                }
                if let Some(folder) = folder {
                    let show = ShowAssets::at(&folder);
                    for file in show.list(SHOWFILE_OBJECT_SNAPSHOTS_DIR).unwrap_or_default() {
                        if send.is_closed() {
                            return;
                        }
                        let path = Path::new(&file);
                        if path.components().count() != 1
                            || !path
                                .extension()
                                .is_some_and(|ext| ext.eq_ignore_ascii_case("robj"))
                        {
                            continue;
                        }
                        let assets = show.clone();
                        let name = format!("{SHOWFILE_OBJECT_SNAPSHOTS_DIR}/{file}");
                        models.add(encode_showfile_object_path(path), move || {
                            assets.path(&name)
                        });
                    }
                }
                for token in tokens {
                    models.fallback(&token);
                }
                let _ = send.send(models);
            })
            .detach();
    }
    if let Some(receiver) = index.pending.as_mut() {
        match receiver.try_recv() {
            Ok(models) => {
                index.delivery.replace(models.sources);
                urls.set_if_neq(models.urls);
                index.pending = None;
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                index.pending = None;
                tracing::warn!("Object indexing stopped, keeping the last published models");
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
        }
    }
}

/// Return the library bundle a show's copy was made from. A copy is named after a fingerprint
/// of its contents, 16 hex digits, followed by the library bundle's name. Copies from earlier
/// versions carry a 32-digit ID instead.
fn source_bundle_filename_from_snapshot_bundle_filename(bundle_filename: &str) -> Option<&str> {
    let (prefix, source_bundle_filename) = bundle_filename.split_once('-')?;
    let is_version_prefix = matches!(prefix.len(), 16 | 32)
        && prefix
            .chars()
            .all(|character| character.is_ascii_hexdigit());
    if !is_version_prefix || source_bundle_filename.is_empty() {
        return None;
    }
    Some(source_bundle_filename)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{manager::write_object_bundle, metadata::ObjectMetadata};

    /// A missing snapshot publishes the fallback's actual URL. A replacement invalidates
    /// that URL even before the next library scan finishes.
    #[test]
    fn show_and_library_revisions_stay_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("deck.robj");
        let copy = dir.path().join("1234567890abcdef-deck.robj");
        let meta = ObjectMetadata::new("Deck");
        write_object_bundle(&library, &meta, b"glTFnew").unwrap();
        write_object_bundle(&copy, &meta, b"glTFold").unwrap();
        let local = encode_showfile_object_path(&copy);
        let installed = encode_object_path(&library);
        let mut models = Models::default();
        let path = library.clone();
        models.add(installed.clone(), move || Ok(path.clone()));
        models.fallback(&local);
        assert_eq!(models.urls.0[&local], models.urls.0[&installed]);
        models.add(local.clone(), move || Ok(copy.clone()));
        models.fallback(&local);
        assert_ne!(models.urls.0[&local], models.urls.0[&installed]);
        assert_eq!(models.sources[0].extract(MODEL).unwrap().1, b"glTFnew");
        assert!(models.sources[0].extract("object.json").is_none());
        write_object_bundle(&library, &meta, b"glTFreplacement").unwrap();
        assert!(models.sources[0].extract(MODEL).is_none());
        assert_eq!(models.sources[1].extract(MODEL).unwrap().1, b"glTFold");
    }

    /// Recognize current and older snapshot names.
    #[test]
    fn snapshot_filename_source_bundle_extracts_suffix() {
        let source = source_bundle_filename_from_snapshot_bundle_filename(
            "40f4d2e51f2e4f7d8eb8f7f89dcbce2f-road-case.robj",
        );
        assert_eq!(source, Some("road-case.robj"));
        let source =
            source_bundle_filename_from_snapshot_bundle_filename("40f4d2e51f2e4f7d-road-case.robj");
        assert_eq!(source, Some("road-case.robj"));
    }

    /// Never use arbitrary filenames for fallback.
    #[test]
    fn snapshot_filename_source_bundle_rejects_non_snapshot_names() {
        let source = source_bundle_filename_from_snapshot_bundle_filename("road-case.robj");
        assert_eq!(source, None);

        let source = source_bundle_filename_from_snapshot_bundle_filename(
            "not-a-uuid-prefix-road-case.robj",
        );
        assert_eq!(source, None);
    }
}
