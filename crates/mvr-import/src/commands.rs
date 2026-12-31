// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Engine commands that preview, import and discard a read rig.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bevy_ecs::prelude::*;
use bevy_ecs::system::SystemParam;
use nightfall::prelude::{FixtureRef, Group, Identifiers, SelectionExpr, SpatialSelection};
use nightfall_engine::prelude::*;
use nightfall_fixture_library::FixtureLibraryManager;
use nightfall_fixtures::prelude::*;
use nightfall_fixtures::{FixtureCommand, PatchRoute, RigFixtureUpdate, RouteEndpoint};
use nightfall_object_library::manager::showfile_object_snapshot_dir;
use nightfall_programming::prelude::GroupCommand;
use nightfall_scene_objects::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::plan::{IdExhausted, ImportPlan, ShowFixture, ShowFixtures, ShowGroup, plan_import};
use crate::preview::{DroppedKind, RigImportOptions, RigImportPreview};
use crate::rig::{RigFile, RigPatch, RigScenery};
use crate::scenery::{PlannedScenery, ShowSceneObject};
use crate::sessions::{RigImportSessions, ShowRevisions};

/// Commands for importing a rig the upload route has read.
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
#[serde(deny_unknown_fields)]
pub enum RigImportCommand {
    /// Work out what importing the rig with `options` would do, without changing the show,
    /// and stage that plan for `Commit`. Replies with a `RigImportPreview` carrying the plan
    /// ID; any earlier plan of the session can no longer be committed.
    Preview {
        /// Session the upload returned.
        #[serde(with = "nightfall::serde_uuid_simple")]
        #[typeshare(serialized_as = "String")]
        session: Uuid,
        /// Choices shaping the import.
        options: RigImportOptions,
    },
    /// Import a staged plan exactly as its preview showed it, as one undoable step: add the
    /// rig's new fixtures with their patch and placement, update fixtures already in the
    /// show, and make or refresh its groups.
    ///
    /// Fails without changing anything when a later preview replaced the plan, or when the
    /// show changed since the preview so the import would no longer match it. Fixture types
    /// taken from the file are added to the show first (and to the user's library when
    /// asked), which undo does not remove.
    Commit {
        /// Plan ID the preview returned.
        #[serde(with = "nightfall::serde_uuid_simple")]
        #[typeshare(serialized_as = "String")]
        plan: Uuid,
    },
    /// Forget a read rig and delete its extracted files.
    Discard {
        /// Session the upload returned.
        #[serde(with = "nightfall::serde_uuid_simple")]
        #[typeshare(serialized_as = "String")]
        session: Uuid,
    },
}

impl IngressCommand for RigImportCommand {}

/// The parts of the show an import is planned against.
#[derive(SystemParam)]
pub struct ShowState<'w> {
    /// Fixtures in the show.
    pub(crate) fixtures: Res<'w, FixtureDataProviderExt>,
    /// Output routes, which hold the console patch.
    pub(crate) output_routes: Res<'w, OutputRoutes>,
    /// Groups in the show.
    pub(crate) groups: Res<'w, DataProvider<Group>>,
    /// Objects that use each group, which keep it from being deleted.
    group_references: Res<'w, GroupReferenceIndex>,
    pub(crate) scene_objects: Res<'w, SceneObjectDataProvider>,
}

impl ShowState<'_> {
    /// Records the starting point for checking edits to existing import targets.
    fn revisions(&self) -> ShowRevisions {
        ShowRevisions {
            fixtures: self.fixtures.inner.revision(),
            groups: self.groups.revision(),
            scenery: self.scene_objects.revision(),
        }
    }

    /// Two previews can both say "moved" even if someone moved the fixture again.
    fn updates_changed(&self, since: ShowRevisions, rig: &RigFile, plan: &ImportPlan) -> bool {
        let fixtures = self.fixtures.inner.changes_since(since.fixtures);
        let scenery = self.scene_objects.changes_since(since.scenery);
        plan.updates
            .iter()
            .any(|update| fixtures.contains(&rig.fixtures[update.index].uid))
            || plan
                .remove_fixtures
                .iter()
                .any(|uid| fixtures.contains(uid))
            || plan
                .scenery
                .objects
                .iter()
                .any(|object| object.existing && scenery.contains(&rig.scenery[object.index].uid))
    }

    /// Reads the fixtures with their console patch, and the groups.
    fn snapshot(&self) -> ShowFixtures {
        let mut patches: std::collections::HashMap<Uuid, (Vec<RigPatch>, bool)> =
            std::collections::HashMap::new();
        for route in &self.output_routes.routes {
            let OutputTarget::Console { universe, address } = &route.target else {
                continue;
            };
            let (uids, dmx_break, whole) = match &route.source {
                OutputSource::Fixture {
                    uids,
                    element,
                    param,
                } => (uids, 1, element.is_none() && param.is_none()),
                OutputSource::FixtureBreak { uids, dmx_break } => (uids, *dmx_break, true),
                _ => continue,
            };
            // Any console route naming several fixtures blocks a repatch, as in `PatchRig`.
            let shared = uids.len() > 1;
            for uid in uids {
                let entry = patches.entry(*uid).or_default();
                entry.1 |= shared;
                if let (false, true, Some(universe), Some(address)) =
                    (shared, whole, universe, address)
                {
                    entry.0.push(RigPatch {
                        dmx_break,
                        universe: universe.start,
                        address: *address,
                    });
                }
            }
        }

        let mut show = ShowFixtures::default();
        for fixture in self.fixtures.inner.iter() {
            let (mut patch, shared_patch) =
                patches.remove(&fixture.identifiers.uid).unwrap_or_default();
            patch.sort_by_key(|entry| entry.dmx_break);
            show.ids.insert(fixture.identifiers.id);
            show.fixtures.insert(
                fixture.identifiers.uid,
                ShowFixture {
                    id: fixture.identifiers.id,
                    label: fixture.identifiers.label.clone(),
                    make: fixture.make.clone(),
                    model: fixture.model.clone(),
                    mode: fixture.mode.clone(),
                    placement: fixture.placement.clone(),
                    patch,
                    shared_patch,
                    rig_source: fixture
                        .rig_source
                        .as_ref()
                        .map(|source| source.file_name.clone()),
                },
            );
        }
        show.groups = self
            .groups
            .iter()
            .map(|entry| ShowGroup {
                id: entry.identifiers.id,
                uid: entry.identifiers.uid,
                label: entry.identifiers.label.clone(),
                members: plain_members(&entry.selection),
                rig_source: entry
                    .rig_source
                    .as_ref()
                    .map(|source| source.file_name.clone()),
                used_by: self
                    .group_references
                    .dependents(entry.identifiers.uid)
                    .into_iter()
                    .map(|dependent| match dependent.split_once(':') {
                        Some((_, description)) => description.to_string(),
                        None => dependent,
                    })
                    .collect(),
            })
            .collect();
        for entry in self.scene_objects.iter() {
            show.scenery.ids.insert(entry.identifiers.id);
            show.scenery.objects.insert(
                entry.identifiers.uid,
                ShowSceneObject {
                    id: entry.identifiers.id,
                    label: entry.identifiers.label.clone(),
                    placement: FixturePlacement {
                        position: entry.placement.position.into(),
                        rotation: entry.placement.rotation.into(),
                    },
                    model_path: match &entry.properties {
                        SceneObjectProperties::Custom(properties) => {
                            Some(properties.model_path.clone())
                        }
                        _ => None,
                    },
                    rig_source: entry
                        .rig_source
                        .as_ref()
                        .map(|source| source.file_name.clone()),
                },
            );
        }
        show
    }
}

/// Returns a group's members when its selection is a plain list of whole fixtures, the form
/// the import writes, or `None` for any other selection.
fn plain_members(selection: &SpatialSelection) -> Option<Vec<Uuid>> {
    if !selection.clauses.is_empty() || !selection.union.is_empty() {
        return None;
    }
    let SelectionExpr::Resolved(refs) = &selection.source else {
        return None;
    };
    refs.iter()
        .map(|reference| reference.index.is_none().then_some(reference.fixture_uid))
        .collect()
}

/// Returns the error for a session that is unknown or was dropped.
fn unknown_session(session: Uuid) -> CommandError {
    CommandError::new(
        "rig_import.unknown_session",
        format!("Rig import session {session} has expired; open the file again"),
    )
}

/// Logs a command lifecycle error, which only happens for commands the tracker lost.
fn log_lifecycle(result: Result<(), CommandLifecycleError>) {
    if let Err(error) = result {
        tracing::error!(%error, "rig_import_command_completion_failed");
    }
}

/// Plans importing a read rig with `options` against the current show and stages the plan
/// as the session's only committable one, returning its preview with the new plan ID.
/// Fails if the session expired or the show cannot fit the requested objects.
pub fn stage_plan(
    session: Uuid,
    options: &RigImportOptions,
    sessions: &RigImportSessions,
    library: &FixtureLibraryManager,
    show: &ShowState,
) -> Result<RigImportPreview, CommandError> {
    let rig = sessions
        .get(session)
        .ok_or_else(|| unknown_session(session))?;
    let plan = plan_import(session, &rig, library, &show.snapshot(), options).map_err(|error| {
        sessions.unstage(session);
        ids_exhausted(error)
    })?;
    sessions
        .stage(session, options.clone(), plan.preview, show.revisions())
        .ok_or_else(|| unknown_session(session))
}

/// Reports numbering failure before any changes are dispatched.
fn ids_exhausted(error: IdExhausted) -> CommandError {
    CommandError::new("rig_import.ids_exhausted", error.to_string())
}

/// Asks for another preview when the staged targets no longer match the show.
fn show_changed() -> CommandError {
    CommandError::new(
        "rig_import.show_changed",
        "The show changed since this preview. Review the import again.",
    )
}

/// Returns whether two previews show the same import, comparing them as the client sees
/// them so a placement that isn't a number (NaN from a broken file) still matches itself.
fn same_preview(a: &RigImportPreview, b: &RigImportPreview) -> bool {
    match (serde_json::to_value(a), serde_json::to_value(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Answers preview and discard commands.
///
/// Commits are turned into fixture commands before this runs, so one reaching it means the
/// expansion stage did not run and it fails.
pub fn handle_rig_import_commands(
    mut events: MessageReader<CommandEnvelope<RigImportCommand>>,
    sessions: Res<RigImportSessions>,
    library: Res<FixtureLibraryManager>,
    show: ShowState,
    mut responder: CommandResponder,
) {
    for event in events.read() {
        let result = match &event.command {
            RigImportCommand::Preview { session, options } => {
                match stage_plan(*session, options, &sessions, &library, &show) {
                    Ok(preview) => responder.succeed_with_output(event.command_id, &preview),
                    Err(error) => responder.fail(event.command_id, error),
                }
            }
            RigImportCommand::Discard { session } => {
                sessions.remove(*session);
                responder.succeed(event.command_id)
            }
            RigImportCommand::Commit { .. } => responder.fail(
                event.command_id,
                CommandError::new(
                    "rig_import.not_expanded",
                    "The rig import could not be applied",
                ),
            ),
        };
        log_lifecycle(result);
    }
}

/// Group stores and scene object deletes of commits waiting for their `PatchRig` and scenery
/// stores to settle, by commit.
///
/// A commit's groups name its fixtures, so they are stored only once the fixtures are in the
/// show, and removals wait with them. When anything queued before them fails, none of them
/// are queued.
#[derive(Resource, Default)]
pub struct DeferredGroupStores(HashMap<CommandId, DeferredGroups>);

impl DeferredGroupStores {
    /// Returns whether no commit is still waiting for its fixtures before storing groups.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The group stores one commit queues once its fixtures are imported.
struct DeferredGroups {
    /// Existing objects and free numbers that must still match the preview.
    targets: DeferredTargets,
    /// Undo group of the commit, which the group stores join.
    undo_id: UndoId,
    /// Commands queued ahead of the groups, whose outcomes all arrive before the groups go.
    queued_first: usize,
    /// One `StoreGroup` command per group.
    stores: Vec<DynEnginePayload>,
}

/// Group writes and removals can wait a frame for fixture patching. Keep the identities
/// behind their numeric IDs so a later edit cannot redirect a write or its undo.
struct DeferredTargets {
    /// The last changes visible to the preview.
    since: ShowRevisions,
    /// Group name to its number and, for updates, the identity being replaced.
    groups: HashMap<String, (u32, Option<Uuid>)>,
    /// Scene objects and groups selected for removal.
    removed: Vec<(DroppedKind, Uuid)>,
}

impl DeferredTargets {
    /// Keeps only the targets of commands that may have to wait.
    fn new(since: ShowRevisions, plan: &ImportPlan) -> Self {
        Self {
            since,
            groups: plan
                .groups
                .iter()
                .map(|group| (group.name.clone(), (group.id, group.existing)))
                .collect(),
            removed: plan
                .preview
                .dropped
                .iter()
                .filter(|row| row.remove && row.kind != DroppedKind::Fixture)
                .map(|row| (row.kind, row.uid))
                .collect(),
        }
    }

    /// Checks only the affected objects. Unrelated edits can proceed.
    fn changed(&self, show: &ShowState) -> bool {
        let groups = show.groups.changes_since(self.since.groups);
        let scenery = show.scene_objects.changes_since(self.since.scenery);
        // A new group with the same label would make a previously unique match ambiguous.
        if !groups.is_empty()
            && show.groups.iter().any(|group| {
                groups.contains(&group.identifiers.uid)
                    && self.groups.contains_key(&group.identifiers.label)
            })
        {
            return true;
        }
        self.groups.values().any(|(id, existing)| match existing {
            Some(uid) => groups.contains(uid),
            None => show.groups.from_id(*id).is_ok(),
        }) || self.removed.iter().any(|(kind, uid)| match kind {
            DroppedKind::Group => {
                groups.contains(uid) || !show.group_references.dependents(*uid).is_empty()
            }
            DroppedKind::SceneObject => scenery.contains(uid),
            DroppedKind::Fixture => false,
        })
    }
}

/// Replaces each queued rig import commit with a `PatchRig` fixture command and a scene
/// object store per piece of scenery, followed by a group store per group once those succeed.
///
/// Runs in the pending command expansion stage, so the replacement commands inherit the
/// commit's command and undo IDs: the commit finishes when all of them have, and undo
/// captures the whole import as one step. Fixture types from the file are installed into
/// the show package (and the user library when asked) first, because the fixtures are built
/// from the library. The group stores wait in [`DeferredGroupStores`] for
/// [`release_deferred_group_stores`].
pub fn expand_rig_import_commits(
    mut pending: ResMut<PendingCommandBuffer>,
    mut deferred: ResMut<DeferredGroupStores>,
    sessions: Res<RigImportSessions>,
    mut library: ResMut<FixtureLibraryManager>,
    show_state: ShowState,
    mut responder: CommandResponder,
) {
    // Commits in one frame are planned against what earlier commits will change.
    let mut snapshot = None;
    for envelope in pending.drain() {
        let Some(RigImportCommand::Commit { plan: plan_id }) = envelope
            .payload
            .as_any()
            .downcast_ref::<RigImportCommand>()
            .cloned()
        else {
            pending.push(envelope);
            continue;
        };
        let Some((staged, rig)) = sessions.staged(plan_id) else {
            log_lifecycle(responder.fail(
                envelope.command_id,
                CommandError::new(
                    "rig_import.stale_plan",
                    "This preview is out of date or expired; preview the import again",
                ),
            ));
            continue;
        };
        let options = staged.options;
        let show = snapshot.get_or_insert_with(|| show_state.snapshot());
        let mut plan = match plan_import(staged.session, &rig, &*library, show, &options) {
            Ok(plan) => plan,
            Err(error) => {
                log_lifecycle(responder.fail(envelope.command_id, ids_exhausted(error)));
                continue;
            }
        };
        plan.preview.plan = plan_id;
        let targets = DeferredTargets::new(staged.revisions, &plan);
        if !same_preview(&plan.preview, &staged.preview)
            || show_state.updates_changed(staged.revisions, &rig, &plan)
            || targets.changed(&show_state)
        {
            log_lifecycle(responder.fail(envelope.command_id, show_changed()));
            continue;
        }
        let commands = match build_import(&rig, &plan, &mut library, &show_state, &options) {
            Ok(commands) => commands,
            Err(error) => {
                log_lifecycle(responder.fail(envelope.command_id, error));
                continue;
            }
        };
        let ImportCommands {
            patch,
            scenery,
            after_fixtures,
        } = commands;
        let total = usize::from(patch.is_some()) + scenery.len() + after_fixtures.len();
        if let Err(error) = responder.expect_completions(envelope.command_id, total) {
            tracing::error!(%error, "rig_import_command_completion_failed");
            log_lifecycle(responder.fail(
                envelope.command_id,
                CommandError::new(
                    "rig_import.not_tracked",
                    "The rig import could not be applied",
                ),
            ));
            continue;
        }
        show.apply(&rig, &plan);
        let mut now: Vec<DynEnginePayload> = patch.into_iter().chain(scenery).collect();
        if now.is_empty() || after_fixtures.is_empty() {
            now.extend(after_fixtures);
        } else {
            deferred.0.insert(
                envelope.command_id,
                DeferredGroups {
                    targets,
                    undo_id: envelope.undo_id,
                    queued_first: now.len(),
                    stores: after_fixtures,
                },
            );
        }
        for command in now {
            pending.push(PayloadEnvelope::with_context(
                envelope.command_id,
                envelope.undo_id,
                command,
            ));
        }
    }
}

/// Queues the group stores of each commit whose `PatchRig` and scenery stores have succeeded,
/// under the commit's command and undo IDs, and fails them unqueued when any of those failed.
///
/// A commit that already finished, for example because it was canceled, just drops its
/// group stores.
pub fn release_deferred_group_stores(
    mut pending: ResMut<PendingCommandBuffer>,
    mut deferred: ResMut<DeferredGroupStores>,
    show: ShowState,
    mut responder: CommandResponder,
) {
    let waiting = std::mem::take(&mut deferred.0);
    for (command_id, groups) in waiting {
        let Some(command) = responder.active_command(command_id) else {
            continue;
        };
        if command.received_completions() < groups.queued_first {
            deferred.0.insert(command_id, groups);
            continue;
        }
        let error = if command.first_error().is_some() {
            Some(CommandError::new(
                "rig_import.groups_skipped",
                "Groups and removals were skipped because the import failed",
            ))
        } else if groups.targets.changed(&show) {
            Some(CommandError::new(
                "rig_import.show_changed",
                "The show changed during import. Earlier changes were applied. \
                 Group changes and scene object removals were skipped. Review the import again.",
            ))
        } else {
            None
        };
        if let Some(error) = error {
            for _ in &groups.stores {
                log_lifecycle(responder.fail(command_id, error.clone()));
            }
            continue;
        }
        for store in groups.stores {
            pending.push(PayloadEnvelope::with_context(
                command_id,
                groups.undo_id,
                store,
            ));
        }
    }
}

/// The commands that apply one import plan.
struct ImportCommands {
    /// The `PatchRig` adding and updating fixtures, when any change.
    patch: Option<DynEnginePayload>,
    /// One `StoreSceneObject` per piece of scenery the import adds or moves.
    scenery: Vec<DynEnginePayload>,
    /// Commands that wait for the fixtures and scenery to be stored: one `StoreGroup` per
    /// group the import makes or refreshes, then one `DeleteSceneObject` per scene object and
    /// one `DeleteGroup` per group it removes, so a failed import removes nothing.
    after_fixtures: Vec<DynEnginePayload>,
}

/// Installs the fixture types the plan needs and builds the commands that apply it: one
/// `PatchRig` for the fixtures, when any change, one scene object store per piece of scenery,
/// and one group store per group, followed by one delete per scene object and group to
/// remove.
fn build_import(
    rig: &RigFile,
    plan: &ImportPlan,
    library: &mut FixtureLibraryManager,
    show: &ShowState,
    options: &RigImportOptions,
) -> Result<ImportCommands, CommandError> {
    if plan.is_empty() {
        return Err(CommandError::new(
            "rig_import.nothing_to_import",
            "The file has nothing to import or update",
        ));
    }
    install_fixture_types(plan, library, options.add_to_user_library)?;

    let mut add = Vec::with_capacity(plan.fixtures.len());
    let mut routes = Vec::new();
    for planned in &plan.fixtures {
        let source = &planned.source;
        let rig_fixture = &rig.fixtures[planned.index];
        let (mut fixture, _geometry) = library
            .create_fixture_from_revision(
                &source.make,
                &source.model,
                source.revision.as_deref(),
                &planned.mode,
                planned.id,
            )
            .map_err(|error| {
                CommandError::new(
                    "rig_import.fixture_type_failed",
                    format!("{}: {error}", rig_fixture.name),
                )
            })?;
        fixture.identifiers.uid = rig_fixture.uid;
        fixture.identifiers.label = planned.label.clone();
        fixture.placement = rig_fixture.placement.clone();
        fixture.rig_source = Some(RigSource {
            file_name: rig.file_name.clone(),
        });
        routes.extend(
            rig_fixture
                .patch
                .iter()
                .map(|patch| patch_route(planned.id, patch)),
        );
        add.push(fixture);
    }
    let mut update = Vec::with_capacity(plan.updates.len());
    for planned in &plan.updates {
        let rig_fixture = &rig.fixtures[planned.index];
        if planned.repatch {
            routes.extend(
                rig_fixture
                    .patch
                    .iter()
                    .map(|patch| patch_route(planned.id, patch)),
            );
        }
        update.push(RigFixtureUpdate {
            uid: rig_fixture.uid,
            label: planned.label.clone(),
            placement: planned.placement.clone(),
            repatch: planned.repatch,
        });
    }

    let remove = plan.remove_fixtures.clone();
    let patch = (!add.is_empty() || !update.is_empty() || !remove.is_empty()).then(|| {
        Box::new(FixtureCommand::PatchRig {
            add,
            update,
            routes,
            remove,
        }) as DynEnginePayload
    });
    let mut stores: Vec<DynEnginePayload> = Vec::new();
    for planned in &plan.groups {
        let selection = SpatialSelection::identity(SelectionExpr::Resolved(
            planned
                .members
                .iter()
                .map(|uid| FixtureRef {
                    fixture_uid: *uid,
                    index: None,
                })
                .collect(),
        ));
        let group = match planned.existing.and_then(|uid| show.groups.get(uid).ok()) {
            Some(existing) => Group {
                selection,
                ..(*existing).clone()
            },
            None => Group {
                identifiers: Identifiers {
                    id: planned.id,
                    uid: planned.uid,
                    label: planned.name.clone(),
                },
                selection,
                description: format!("Imported from {}", rig.file_name),
                rig_source: Some(RigSource {
                    file_name: rig.file_name.clone(),
                }),
            },
        };
        stores.push(Box::new(GroupCommand::StoreGroup(group)));
    }
    let mut scenery_stores: Vec<DynEnginePayload> = Vec::new();
    if !plan.scenery.objects.is_empty() {
        let folder = write_scenery_bundles(rig, &plan.scenery.objects)?;
        tracing::debug!(folder = %folder.display(), "rig_import_scenery_written");
        for planned in &plan.scenery.objects {
            let scenery = &rig.scenery[planned.index];
            let existing = scenery_object(show, scenery.uid, planned.existing);
            scenery_stores.push(Box::new(SceneObjectCommand::StoreSceneObject(
                scene_object_for(&rig.file_name, scenery, planned, existing),
            )));
        }
    }
    for id in &plan.remove_scenery {
        stores.push(Box::new(SceneObjectCommand::DeleteSceneObject(*id)));
    }
    for id in &plan.remove_groups {
        stores.push(Box::new(GroupCommand::DeleteGroup(*id)));
    }
    Ok(ImportCommands {
        patch,
        scenery: scenery_stores,
        after_fixtures: stores,
    })
}

/// Returns the scene object already in the show for an update, if it is still there.
fn scenery_object(show: &ShowState, uid: Uuid, existing: bool) -> Option<SceneObject> {
    existing
        .then(|| show.scene_objects.get(uid).ok())
        .flatten()
        .map(|object| (*object).clone())
}

/// Builds the scene object to store for a piece of scenery: a custom object drawing the
/// imported model around its own origin.
///
/// An object already in the show keeps its ID, colour and scale, and its label unless the
/// plan renames it. A new object records `file_name` as the rig file it came from.
fn scene_object_for(
    file_name: &str,
    scenery: &RigScenery,
    planned: &PlannedScenery,
    existing: Option<SceneObject>,
) -> SceneObject {
    let placement = SceneObjectPlacement {
        position: scenery.placement.position.into(),
        rotation: scenery.placement.rotation.into(),
    };
    let mut object = existing.unwrap_or_else(|| SceneObject {
        identifiers: Identifiers {
            id: planned.id,
            uid: scenery.uid,
            label: String::new(),
        },
        object_type: SceneObjectType::Custom,
        placement: SceneObjectPlacement::default(),
        properties: SceneObjectProperties::Custom(CustomProperties::default()),
        rig_source: Some(RigSource {
            file_name: file_name.to_string(),
        }),
    });
    if let Some(label) = &planned.label {
        object.identifiers.label = label.clone();
    }
    object.placement = placement;
    let mut properties = match object.properties {
        SceneObjectProperties::Custom(properties) => properties,
        _ => CustomProperties::default(),
    };
    properties.model_path = planned.model_path.clone();
    properties.keep_model_origin = true;
    properties.library_object_name = None;
    properties.library_object_version = None;
    object.object_type = SceneObjectType::Custom;
    object.properties = SceneObjectProperties::Custom(properties);
    object
}

/// Copies the model bundle of every planned scene object into the show's scene object
/// folder, skipping bundles already there, and returns the folder.
fn write_scenery_bundles(
    rig: &RigFile,
    planned: &[PlannedScenery],
) -> Result<PathBuf, CommandError> {
    let failed = |error: String| {
        CommandError::new(
            "rig_import.scenery_failed",
            format!("Could not add the scenery models to the show: {error}"),
        )
    };
    let folder = showfile_object_snapshot_dir().map_err(|error| failed(error.to_string()))?;
    std::fs::create_dir_all(&folder).map_err(|error| failed(error.to_string()))?;
    for planned in planned {
        let destination = folder.join(&planned.bundle);
        if destination.exists() {
            continue;
        }
        let scenery = &rig.scenery[planned.index];
        let model = scenery
            .model
            .as_ref()
            .ok_or_else(|| failed(format!("{} has no model", scenery.name)))?;
        // Copied under a temporary name and renamed, so a half-written bundle never carries
        // the final name the existence check above trusts.
        let partial = folder.join(format!("{}.partial", planned.bundle));
        std::fs::copy(&model.path, &partial)
            .and_then(|_| std::fs::rename(&partial, &destination))
            .map_err(|error| {
                let _ = std::fs::remove_file(&partial);
                failed(error.to_string())
            })?;
    }
    Ok(folder)
}

/// Builds the route patching one break of a fixture to its console address.
fn patch_route(id: u32, patch: &RigPatch) -> PatchRoute {
    let source = if patch.dmx_break <= 1 {
        RouteEndpoint::Fixture {
            ids: vec![id],
            element: None,
            param: None,
        }
    } else {
        RouteEndpoint::FixtureBreak {
            ids: vec![id],
            dmx_break: patch.dmx_break,
        }
    };
    PatchRoute {
        source,
        target: RouteEndpoint::Console {
            universe: Some(DmxRange::single(patch.universe)),
            address: Some(patch.address),
        },
    }
}

/// Copies the GDTF files the plan takes from the rig into the show package, and into the
/// user library when asked, then rescans the library so fixtures can be built from them.
fn install_fixture_types(
    plan: &ImportPlan,
    library: &mut FixtureLibraryManager,
    add_to_user_library: bool,
) -> Result<(), CommandError> {
    let mut files: Vec<&Path> = plan
        .fixtures
        .iter()
        .filter_map(|planned| planned.source.install.as_deref())
        .collect();
    files.sort();
    files.dedup();
    if files.is_empty() {
        return Ok(());
    }

    let install_failed = |error: std::io::Error| {
        CommandError::new(
            "rig_import.install_failed",
            format!("Could not add the fixture types to the show: {error}"),
        )
    };
    let show_dir = library
        .showfile_directory()
        .map(Path::to_path_buf)
        .or_else(nightfall::active_show_data_dir)
        .ok_or_else(|| {
            CommandError::new(
                "rig_import.no_show_folder",
                "The show has no folder to add fixture types to",
            )
        })?;
    let package_fixtures = show_dir.join("fixtures");
    for file in &files {
        copy_unique(file, &package_fixtures).map_err(install_failed)?;
        if add_to_user_library {
            copy_unique(file, library.library_path()).map_err(install_failed)?;
        }
    }
    // One full scan picks up the package and the user library. Selecting a package folder
    // when another is selected already does that scan; selecting the first one only
    // overlays the package, so the user library needs its own scan.
    let reload = match library.showfile_directory() {
        Some(current) if current == show_dir => library.scan(),
        Some(_) => library.set_showfile_directory(Some(show_dir)),
        None => library
            .set_showfile_directory(Some(show_dir))
            .and_then(|()| {
                if add_to_user_library {
                    library.scan()
                } else {
                    Ok(())
                }
            }),
    };
    reload.map_err(|error| {
        CommandError::new(
            "rig_import.rescan_failed",
            format!("Could not load the added fixture types: {error}"),
        )
    })
}

/// Copies a file into `dir` under its own name unless an identical file is already there.
///
/// Extracted GDTF files are named by their content fingerprint, so a file of the same name
/// is the same fixture type revision.
fn copy_unique(file: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let name = file
        .file_name()
        .ok_or_else(|| std::io::Error::other("fixture type file has no name"))?;
    let target = dir.join(name);
    if !target.exists() {
        std::fs::copy(file, &target)?;
    }
    Ok(target)
}
