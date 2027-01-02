// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Each native world owns its media. Publish URLs only after resolving the active references
//! on a blocking worker. HTTP and command workers share one mount and never lock the engine.

use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, RwLock},
    time::{Duration, Instant},
};

use bevy_app::prelude::*;
use bevy_ecs::prelude::*;
use bevy_tasks::IoTaskPool;
use nightfall::prelude::*;
use nightfall_engine::prelude::*;
use nightfall_show_assets::prelude::*;
use nightfall_timeline::prelude::*;
use nightfall_websocket::prelude::*;
use serde::Serialize;
use uuid::Uuid;

mod commands;
mod http;

/// Install a fresh upload scope and URL feed for each world, even on reopening the same draft.
pub(crate) fn install(app: &mut App) {
    let hub = MediaHub::default();
    http::register(
        &mut app.world_mut().resource_mut::<HttpRouteRegistry>(),
        hub.clone(),
    );
    app.insert_resource(hub);
    app.init_resource::<MediaUrls>();
    app.add_resource_feed::<MediaUrls>();
    app.add_systems(PostUpdate, sync_media.before(ClientFeedback));
    commands::install(app);
}

#[derive(Default, Resource, PartialEq, Clone)]
struct MediaUrls(HashMap<String, String>);

/// Transient URLs are excluded from saved board and timeline data.
#[derive(Serialize)]
#[serde(tag = "type", content = "data")]
#[typeshare::typeshare]
enum MediaWsMessage<'a> {
    ShowMedia(&'a HashMap<String, String>),
}

impl ResourceFeed for MediaUrls {
    /// Send the complete authorized map on change and on client resync.
    fn publish(&self, sink: &ClientEventSink) {
        sink.publish(
            DISCRIMINATOR_NON_DROPPABLE,
            &MediaWsMessage::ShowMedia(&self.0),
        );
    }
}

/// The upload ticket distinguishes identical bytes uploaded separately across show switches.
struct Upload {
    pending: PendingAsset,
    filename: String,
    expires: Instant,
}

/// Only blocking workers enter this mutex. The engine swaps a pointer to revoke old URLs.
struct Files {
    mount: MountedAssets,
    uploads: HashMap<Uuid, Upload>,
}

type Storage = Arc<Mutex<Option<Files>>>;

struct View {
    folder: PathBuf,
    names: BTreeSet<String>,
    storage: Storage,
    urls: OnceLock<MediaUrls>,
}

#[derive(Clone, Default, Resource)]
struct MediaHub(Arc<RwLock<Option<Arc<View>>>>);

impl MediaHub {
    /// Take a short-lived reference without holding the publication lock across file I/O.
    fn view(&self) -> Option<Arc<View>> {
        self.0.read().ok()?.clone()
    }

    /// An operation that started in a different draft cannot finish in this one.
    fn current(&self, view: &View) -> bool {
        self.view()
            .is_some_and(|v| Arc::ptr_eq(&v.storage, &view.storage))
    }

    /// Revoking a name takes effect immediately, even when a save delays index construction.
    fn replace(&self, folder: PathBuf, names: BTreeSet<String>) {
        let storage = self
            .view()
            .filter(|v| v.folder == folder)
            .map(|v| v.storage.clone())
            .unwrap_or_default();
        let view = Arc::new(View {
            folder,
            names,
            storage,
            urls: OnceLock::new(),
        });
        *self.0.write().expect("media view lock") = Some(view.clone());
        let hub = self.clone();
        IoTaskPool::get()
            .spawn(async move {
                let mut guard = view.storage.lock().expect("media files lock");
                if !hub.view().is_some_and(|v| Arc::ptr_eq(&view, &v)) {
                    return;
                }
                match view.resolve(&mut guard) {
                    Ok(urls) => {
                        let _ = view.urls.set(urls);
                    }
                    Err(error) => {
                        tracing::warn!(%error,"Could not index show files, media unavailable");
                        let _ = view.urls.set(MediaUrls::default());
                    }
                }
            })
            .detach();
    }
}

/// Only the two approved media families have a representation.
fn representation(name: &str) -> Option<&'static str> {
    if is_board_image_asset(name) {
        return Some(if name.ends_with(".svg") {
            "image/svg+xml"
        } else {
            "image/png"
        });
    }
    if !is_timeline_audio_asset(name) {
        return None;
    }
    match name.rsplit('.').next()?.to_ascii_lowercase().as_str() {
        "mp3" => Some("audio/mpeg"),
        "wav" => Some("audio/wav"),
        "m4a" | "mp4" => Some("audio/mp4"),
        _ => None,
    }
}

/// Choose a single interpretation for every alias, refusing ambiguous stored data.
fn content_type(index: &AssetIndex, digest: &str) -> Option<&'static str> {
    let mut names = index.aliases(digest);
    let mime = representation(names.next()?)?;
    names
        .all(|name| representation(name) == Some(mime))
        .then_some(mime)
}

/// Construct URLs from the indexed digest alone.
fn url(digest: &str) -> String {
    api_path(&format!("/showfiles/current/assets/{digest}"))
}

impl View {
    /// Reuse the upload scope while active references change in the same draft.
    fn resolve(&self, files: &mut Option<Files>) -> std::io::Result<MediaUrls> {
        let files = match files {
            Some(files) => {
                files.mount.refresh(&self.names)?;
                files
            }
            None => files.insert(Files {
                mount: MountedAssets::new(ShowAssets::at(&self.folder), &self.names)?,
                uploads: HashMap::new(),
            }),
        };
        let index = files.mount.index();
        Ok(MediaUrls(
            self.names
                .iter()
                .filter_map(|name| {
                    let id = &index.binding(name)?.digest;
                    content_type(&index, id)?;
                    Some((name.clone(), url(id)))
                })
                .collect(),
        ))
    }
}

/// Gather only references from live data. Ignore unrelated changes to a timeline or button.
fn sync_media(
    app_state: Res<bevy_state::state::State<AppState>>,
    write: Res<super::BackgroundShowfileWrite>,
    hub: Res<MediaHub>,
    boards: Res<DataProvider<Board>>,
    timelines: Res<DataProvider<Timeline>>,
    mut urls: ResMut<MediaUrls>,
    mut last: Local<Option<Arc<View>>>,
) {
    let Some(folder) =
        nightfall::active_show_data_dir().filter(|_| *app_state.get() == AppState::Ready)
    else {
        if hub.view().is_some() {
            *hub.0.write().expect("media view lock") = None;
            urls.0.clear();
            *last = None;
        }
        return;
    };
    let old = hub.view();
    let saved = write.is_changed() && !write.is_active();
    if saved
        || old.as_ref().is_none_or(|v| v.folder != folder)
        || boards.is_changed()
        || timelines.is_changed()
    {
        let names = boards
            .iter()
            .flat_map(Board::image_assets)
            .chain(
                timelines
                    .iter()
                    .filter_map(Timeline::audio_asset)
                    .filter(|n| is_timeline_audio_asset(n))
                    .map(str::to_owned),
            )
            .collect();
        if saved
            || old
                .as_ref()
                .is_none_or(|v| v.folder != folder || v.names != names)
        {
            hub.replace(folder, names);
        }
    }
    if let Some(view) = hub.view()
        && !last.as_ref().is_some_and(|v| Arc::ptr_eq(v, &view))
        && let Some(next) = view.urls.get()
    {
        urls.set_if_neq(next.clone());
        *last = Some(view);
    }
}
