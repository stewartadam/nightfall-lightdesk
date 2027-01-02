// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Snapshot an active rig on demand, then package the reviewed subset off the engine thread.

mod scenery;

use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    io::{self, Cursor},
    sync::{Arc, Mutex},
};

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use bevy_app::{App, Update};
use bevy_ecs::prelude::*;
use nightfall_fixture_library::{
    DefinitionFile, FixtureLibraryManager, FixtureSource, editor::generate_profile,
};
use nightfall_fixture_model::prelude::fixture_asset_etag;
use nightfall_fixtures::prelude::Fixture;
use nightfall_mvr::{
    prelude::{DmxAddress, FixtureAddress},
    writer::{self, Kind, Layer, Object},
};
use nightfall_scene_objects::prelude::SceneObject;
use nightfall_websocket::prelude::{ApiProblem, HttpRouteRegistry};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::{commands::ShowState, placement::export_transform, rig::RigPatch};

/// Failures during MVR review and download.
#[typeshare::typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum MvrExportProblemCode {
    #[serde(rename = "mvr.busy")]
    Busy,
    #[serde(rename = "mvr.export_failed")]
    ExportFailed,
    #[serde(rename = "mvr.review_expired")]
    ReviewExpired,
    #[serde(rename = "mvr.invalid_export")]
    InvalidExport,
}

impl nightfall_websocket::prelude::ProblemCode for MvrExportProblemCode {
    /// Pair each public code with its only valid HTTP status.
    fn status(&self) -> StatusCode {
        match self {
            Self::Busy => StatusCode::SERVICE_UNAVAILABLE,
            Self::ExportFailed => StatusCode::INTERNAL_SERVER_ERROR,
            Self::ReviewExpired => StatusCode::GONE,
            Self::InvalidExport => StatusCode::UNPROCESSABLE_ENTITY,
        }
    }
}

/// Snapshot requests are serviced only when a review is opened.
#[derive(Resource)]
struct Requests(mpsc::Receiver<oneshot::Sender<Snapshot>>);

/// Engine-owned data needed to prepare one export.
struct Snapshot {
    groups: Vec<Group>,
    patch: BTreeMap<Uuid, Patch>,
    fixtures: Vec<(Fixture, Option<(DefinitionFile, String)>)>,
    scenery: Vec<SceneObject>,
}

/// Resolved routes and any breaks that cannot be represented by a single address.
#[derive(Default)]
struct Patch {
    routes: Vec<RigPatch>,
    partial: bool,
}

/// Retain only data needed for the archive after generating fixture definitions.
struct Light {
    mode: String,
    placement: nightfall_fixtures::prelude::FixturePlacement,
    patch: Vec<RigPatch>,
}

type Sessions = Arc<Mutex<VecDeque<(Uuid, Arc<Plan>)>>>;

/// Public review data excludes disk paths and binary assets.
#[derive(Serialize)]
struct Review {
    session: Uuid,
    fixtures: Vec<Row>,
    scenery: Vec<Row>,
    groups: Vec<Group>,
    profiles: BTreeMap<String, Profile>,
}

#[derive(Serialize)]
struct Group {
    name: String,
    members: Vec<Uuid>,
}

#[derive(Serialize)]
struct Row {
    uid: Uuid,
    id: u32,
    name: String,
    category: String,
    profile: Option<String>,
    patch: Vec<String>,
    issue: Option<String>,
}

#[derive(Serialize)]
struct Profile {
    name: String,
    original: bool,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Options {
    session: Uuid,
    fixtures: HashSet<Uuid>,
    scenery: HashSet<Uuid>,
    omit: HashSet<String>,
    patch: bool,
}

enum Asset {
    Original(DefinitionFile, String),
    Generated(Vec<u8>),
}

struct Plan {
    review: Review,
    assets: BTreeMap<String, Asset>,
    lights: BTreeMap<Uuid, Light>,
    scenery: Vec<SceneObject>,
}

/// Registers the read-only review and archive endpoints on disk-capable backends.
pub(super) fn register(app: &mut App) {
    let Some(mut routes) = app.world_mut().get_resource_mut::<HttpRouteRegistry>() else {
        return;
    };
    let (send, receive) = mpsc::channel(2);
    let sessions = Sessions::default();
    let reviews = sessions.clone();
    routes.register_api(
        "/mvr/export/preview",
        post(move || review(send.clone(), reviews.clone())),
    );
    routes.register_api(
        "/mvr/export",
        post(move |Json(options): Json<Options>| download(options, sessions.clone())),
    );
    app.insert_resource(Requests(receive));
    app.add_systems(Update, snapshot.run_if(has_requests));
}

/// Avoids resolving show resources on frames without pending requests.
fn has_requests(queue: Res<Requests>) -> bool {
    !queue.0.is_empty()
}

/// Copies only show state on the engine thread. Asset I/O runs on blocking workers.
fn snapshot(
    mut queue: ResMut<Requests>,
    show: ShowState,
    library: Res<FixtureLibraryManager>,
    resolver: nightfall_selection_runtime::SpatialSelectionResolver,
) {
    if let Ok(reply) = queue.0.try_recv() {
        if reply.is_closed() {
            return;
        }
        let fixtures = show
            .fixtures
            .inner
            .iter()
            .map(|f| {
                let source = f
                    .library_asset_etag
                    .as_deref()
                    .and_then(|revision| library.find_revision(&f.make, &f.model, Some(revision)))
                    .filter(|p| {
                        matches!(p.source, FixtureSource::Gdtf(_))
                            && p.mode_names().contains(&f.mode)
                    })
                    .map(|p| (p.file.clone(), p.revision.clone()));
                (f.clone(), source)
            })
            .collect();
        let scenery = show.scene_objects.iter().cloned().collect();
        let mut patch = BTreeMap::<Uuid, Patch>::new();
        for ((uid, dmx_break), address) in
            nightfall_fixtures::route_validation::console_break_addresses(
                &show.output_routes,
                &show.fixtures,
            )
        {
            let item = patch.entry(uid).or_default();
            if let Some(a) = address {
                item.routes.push(RigPatch {
                    dmx_break,
                    universe: a.universe,
                    address: a.address,
                });
            } else {
                item.partial = true;
            }
        }
        // Drop group storage guards before resolving expressions that can read other groups.
        let mut sources: Vec<_> = show
            .groups
            .iter()
            .map(|g| {
                (
                    g.identifiers.id,
                    g.identifiers.label.clone(),
                    g.selection.clone(),
                )
            })
            .collect();
        sources.sort_by_key(|g| g.0);
        let groups = sources
            .into_iter()
            .map(|(_, name, selection)| {
                let mut seen = HashSet::new();
                Group {
                    name,
                    members: resolver
                        .resolve(&selection)
                        .into_value()
                        .canonical
                        .into_iter()
                        .map(|r| r.fixture_uid)
                        .filter(|uid| seen.insert(*uid))
                        .collect(),
                }
            })
            .collect();
        let _ = reply.send(Snapshot {
            groups,
            patch,
            fixtures,
            scenery,
        });
    }
}

/// Keeps the last few immutable plans so downloading never reinterprets a changed patch.
async fn review(send: mpsc::Sender<oneshot::Sender<Snapshot>>, sessions: Sessions) -> Response {
    let (reply, receive) = oneshot::channel();
    if send.try_send(reply).is_err() {
        return ApiProblem::new(
            MvrExportProblemCode::Busy,
            "Could not read the current rig. Try again.",
        )
        .into_response();
    }
    let Ok(snapshot) = receive.await else {
        return ApiProblem::new(
            MvrExportProblemCode::Busy,
            "Could not read the current rig. Try again.",
        )
        .into_response();
    };
    let Ok(plan) = tokio::task::spawn_blocking(move || Plan::new(snapshot)).await else {
        return ApiProblem::new(
            MvrExportProblemCode::ExportFailed,
            "Could not prepare the export.",
        )
        .into_response();
    };
    let plan = Arc::new(plan);
    let mut queue = sessions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    queue.push_back((plan.review.session, plan.clone()));
    while queue.len() > crate::sessions::MAX_SESSIONS {
        queue.pop_front();
    }
    drop(queue);
    Json(&plan.review).into_response()
}

/// Responds with the selected rig or a diagnostic without modifying the live show.
async fn download(options: Options, sessions: Sessions) -> Response {
    let plan = sessions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(id, _)| *id == options.session)
        .map(|(_, plan)| plan.clone());
    let Some(plan) = plan else {
        return ApiProblem::new(
            MvrExportProblemCode::ReviewExpired,
            "Review expired. Reopen the export dialog.",
        )
        .into_response();
    };
    match tokio::task::spawn_blocking(move || plan.write(&options)).await {
        Ok(Ok(bytes)) => (
            [
                ("content-type", "application/octet-stream"),
                ("content-disposition", "attachment; filename=rig.mvr"),
            ],
            bytes,
        )
            .into_response(),
        Ok(Err(error)) => {
            ApiProblem::new(MvrExportProblemCode::InvalidExport, error.to_string()).into_response()
        }
        Err(_) => ApiProblem::new(
            MvrExportProblemCode::ExportFailed,
            "Could not prepare the export.",
        )
        .into_response(),
    }
}

/// Keeps readable fixture names while preventing archive path components.
fn safe_name(name: &str) -> String {
    name.chars()
        .take(60)
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

impl Plan {
    /// Resolves the exact profile or prepares a generated fallback with a visible diagnostic.
    fn new(snapshot: Snapshot) -> Self {
        let Snapshot {
            groups,
            mut patch,
            fixtures,
            scenery,
        } = snapshot;
        let mut assets = BTreeMap::new();
        let mut profiles = BTreeMap::new();
        let mut rows = Vec::new();
        let mut lights = BTreeMap::new();
        for (f, source) in fixtures {
            let uid = f.identifiers.uid;
            let mut item = patch.remove(&uid).unwrap_or_default();
            item.routes.sort_by_key(|r| r.dmx_break);
            let name = if source.is_some() {
                format!("{} {}", f.make, f.model)
            } else {
                format!("{} {} · {}", f.make, f.model, f.mode)
            };
            let stem = format!("{}@{}", safe_name(&f.make), safe_name(&f.model));
            let original = source.is_some();
            let (revision, asset, error) = if let Some((file, revision)) = source {
                (
                    revision.clone(),
                    Some(Asset::Original(file, revision)),
                    None,
                )
            } else {
                match generate_profile(&f) {
                    Ok(bytes) => (
                        fixture_asset_etag(&bytes),
                        Some(Asset::Generated(bytes)),
                        None,
                    ),
                    Err(reason) => (fixture_asset_etag(name.as_bytes()), None, Some(reason)),
                }
            };
            let spec = format!("{stem}@{}.gdtf", safe_name(&revision));
            if let Some(asset) = asset {
                assets.entry(spec.clone()).or_insert(asset);
            }
            profiles.entry(spec.clone()).or_insert(Profile {
                name,
                original,
                error,
            });
            let patch = item
                .routes
                .iter()
                .map(|p| format!("{}.{:03}", p.universe, p.address))
                .collect();
            let issue = item.partial.then(|| {
                "A partial or unresolved route has no single DMX start and was omitted".into()
            });
            rows.push(Row {
                uid,
                id: f.identifiers.id,
                name: f.identifiers.label,
                category: format!("{} {} · {}", f.make, f.model, f.mode),
                profile: Some(spec),
                patch,
                issue,
            });
            lights.insert(
                uid,
                Light {
                    mode: f.mode,
                    placement: f.placement,
                    patch: item.routes,
                },
            );
        }
        rows.sort_by_key(|r| r.id);
        let mut objects: Vec<_> = scenery.iter().map(scenery::row).collect();
        objects.sort_by_key(|r| r.id);
        let review = Review {
            session: Uuid::new_v4(),
            fixtures: rows,
            scenery: objects,
            groups,
            profiles,
        };
        Self {
            review,
            assets,
            lights,
            scenery,
        }
    }

    /// Converts console addresses to zero-based MVR breaks and copies only selected assets.
    fn write(&self, options: &Options) -> io::Result<Vec<u8>> {
        let mut fixtures = Vec::new();
        for row in &self.review.fixtures {
            if !options.fixtures.contains(&row.uid) {
                continue;
            }
            let f = &self.lights[&row.uid];
            let p = &f.placement.position;
            let r = &f.placement.rotation;
            let spec = row
                .profile
                .clone()
                .ok_or_else(|| io::Error::other("Missing fixture type"))?;
            let addresses = if options.patch {
                f.patch
                    .iter()
                    .map(|route| {
                        Ok(FixtureAddress {
                            dmx_break: u32::from(
                                route
                                    .dmx_break
                                    .checked_sub(1)
                                    .ok_or_else(|| io::Error::other("Invalid DMX break"))?,
                            ),
                            address: Some(DmxAddress {
                                universe: route.universe.into(),
                                channel: route.address,
                            }),
                        })
                    })
                    .collect::<io::Result<_>>()?
            } else {
                Vec::new()
            };
            fixtures.push(Object {
                uuid: row.uid,
                name: row.name.clone(),
                matrix: export_transform([p.x, p.y, p.z], [r.x, r.y, r.z]),
                kind: Kind::Fixture {
                    id: row.id,
                    embed: !options.omit.contains(&spec),
                    spec,
                    mode: f.mode.clone(),
                    addresses,
                },
            });
        }
        let mut layers = vec![layer("Fixtures", fixtures)];
        let models = scenery::append(&mut layers, &self.scenery, &options.scenery)?;
        let zip = writer::write(
            Cursor::new(Vec::new()),
            "Nightfall",
            env!("CARGO_PKG_VERSION"),
            &layers,
            |name, sink| {
                if let Some(bytes) = models.get(name) {
                    return sink.write_all(bytes);
                }
                match self.assets.get(name) {
                    Some(Asset::Generated(bytes)) => sink.write_all(bytes),
                    Some(Asset::Original(file, revision)) => {
                        let bytes = std::fs::read(file.path()?)?;
                        if fixture_asset_etag(&bytes) != *revision {
                            return Err(io::Error::other(
                                "Fixture definition changed. Reopen the export dialog.",
                            ));
                        }
                        sink.write_all(&bytes)
                    }
                    None => Err(io::Error::other(format!(
                        "Choose external matching for {name}"
                    ))),
                }
            },
        )?;
        Ok(zip.into_inner())
    }
}

/// Stable layer identities let receiving tools recognize a revised rig.
fn layer(name: &str, objects: Vec<Object>) -> Layer {
    Layer {
        uuid: Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!("nightfall:mvr:{name}").as_bytes(),
        ),
        name: name.into(),
        objects,
    }
}

#[cfg(test)]
mod tests {
    use nightfall_mvr::prelude::MvrArchive;

    use super::*;

    /// A partial export preserves patch and readable identity without needing an installed profile.
    #[test]
    fn exports_only_reviewed_members() {
        let mut patch = BTreeMap::new();
        let mut fixtures = vec![];
        for id in 1..=2 {
            let uid = Uuid::from_u128(u128::from(id));
            let mut f = Fixture::default();
            f.identifiers.uid = uid;
            f.identifiers.id = id;
            f.make = "Acme".into();
            f.model = "Light".into();
            f.mode = "Basic".into();
            f.identifiers.label = format!("Light {id}");
            patch.insert(
                uid,
                Patch {
                    routes: vec![RigPatch {
                        dmx_break: 2,
                        universe: 2,
                        address: 1,
                    }],
                    partial: false,
                },
            );
            fixtures.push((f, None));
        }
        let plan = Plan::new(Snapshot {
            groups: vec![],
            patch,
            fixtures,
            scenery: vec![SceneObject::new_truss(3, "FOH", Default::default())],
        });
        let mut options = Options {
            session: plan.review.session,
            fixtures: HashSet::from([Uuid::from_u128(2)]),
            scenery: HashSet::from([plan.review.scenery[0].uid]),
            omit: plan.review.profiles.keys().cloned().collect(),
            patch: true,
        };
        let archive = MvrArchive::open(Cursor::new(plan.write(&options).unwrap())).unwrap();
        assert_eq!(archive.scene().placed_objects().len(), 2);
        let lights = archive.scene().placed_fixtures();
        assert_eq!(lights.len(), 1);
        let f = lights[0].fixture().unwrap();
        assert_eq!(f.numeric_id(), Some(2));
        let a = f.addresses()[0].as_ref().copied().unwrap();
        assert_eq!(a.dmx_break, 1);
        assert_eq!(a.address.unwrap().absolute(), 513);
        options.patch = false;
        options.scenery.clear();
        let archive = MvrArchive::open(Cursor::new(plan.write(&options).unwrap())).unwrap();
        assert_eq!(archive.file_names().count(), 1);
        assert!(
            archive.scene().placed_fixtures()[0]
                .fixture()
                .unwrap()
                .addresses()
                .is_empty()
        );
    }
}
