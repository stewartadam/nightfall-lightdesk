// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Shared virtual laser design assets, without installation or output state.

use bevy_app::App;
use bevy_ecs::prelude::*;
use nightfall_cues::prelude::{Cue, Sequence};
use nightfall_engine::prelude::*;
use nightfall_fixtures::prelude::{FixtureDataProviderExt, FixtureLayout};
use nightfall_laser_model::playback::{LayerAssertion, LayerValue};
use nightfall_laser_model::{LaserLayer, LaserLibrary, LaserPattern, LaserProjector, PatternId};
use nightfall_undo::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Validate references as a unit before a loaded library becomes visible.
#[derive(Resource, Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "LaserLibrary")]
pub struct LaserLibrarySettings(pub LaserLibrary);

/// Ordinary cues live in a provider, while setup and release belong to each sequence.
#[derive(Clone, Copy, Default)]
struct CueSources<'a> {
    cues: Option<&'a DataProvider<Cue>>,
    sequences: Option<&'a DataProvider<Sequence>>,
}

impl CueSources<'_> {
    /// Include inactive cues and nested parts even when another source masks them.
    fn references(self, assertion: impl Fn(&LayerAssertion) -> bool) -> bool {
        let matches = |cue: &Cue| {
            cue.laser_layers
                .iter()
                .chain(cue.parts.iter().flat_map(|part| &part.laser_layers))
                .any(&assertion)
        };
        self.cues
            .is_some_and(|provider| provider.iter().any(|cue| matches(&cue)))
            || self.sequences.is_some_and(|provider| {
                provider
                    .iter()
                    .any(|sequence| matches(&sequence.setup_cue) || matches(&sequence.release_cue))
            })
    }
}

/// Pattern overrides can name assets absent from every projector's default stack.
fn check_pattern_removal(cues: CueSources<'_>, id: PatternId) -> Result<(), &'static str> {
    if cues.references(|a| a.value == LayerValue::Pattern(id)) {
        return Err("Remove this laser pattern from all cues and cue parts before deleting it");
    }
    Ok(())
}

/// Only protect disappearing identities on the edited projector. Reorders remain valid.
fn check_layer_removal(
    cues: CueSources<'_>,
    uid: Uuid,
    before: &[LaserLayer],
    after: &[LaserLayer],
) -> Result<(), &'static str> {
    for removed in before
        .iter()
        .filter(|old| !after.iter().any(|new| new.id == old.id))
    {
        if cues.references(|a| a.fixture_uid == uid && a.layer_id == removed.id) {
            return Err("Remove this laser layer from all cues and cue parts before deleting it");
        }
    }
    Ok(())
}

impl TryFrom<LaserLibrary> for LaserLibrarySettings {
    type Error = &'static str;

    /// Refuse ambiguous identities and missing patterns even on showfile load.
    fn try_from(library: LaserLibrary) -> Result<Self, Self::Error> {
        library.validate()?;
        Ok(Self(library))
    }
}

impl LaserLibrarySettings {
    /// Shared settings key across native and embedded hosts.
    pub const SECTION: SettingsSection<Self> = SettingsSection::new("laser_library");

    /// Start from the latest section, replacing only the targeted asset or layer stack.
    fn edited(
        &self,
        command: &LaserLibraryCommand,
        fixtures: Option<&FixtureDataProviderExt>,
        cues: CueSources<'_>,
    ) -> Result<Self, &'static str> {
        let mut next = self.0.clone();
        match command {
            LaserLibraryCommand::SavePattern(pattern) => {
                let mut pattern = pattern.clone();
                pattern.name = pattern.name.trim().to_owned();
                if let Some(existing) = next.patterns.iter_mut().find(|p| p.id == pattern.id) {
                    *existing = pattern;
                } else {
                    next.patterns.push(pattern);
                }
            }
            LaserLibraryCommand::SetProjector {
                expected_layers,
                projector,
            } => {
                let uid = projector.fixture_uid;
                let current = next.projectors.iter_mut().find(|p| p.fixture_uid == uid);
                let baseline = current.as_deref().map_or(&[][..], |p| p.layers.layers());
                if baseline != expected_layers.as_slice() {
                    return Err(
                        "Projector layers changed since this edit began. Reload the stack and retry.",
                    );
                }
                check_layer_removal(cues, uid, baseline, projector.layers.layers())?;
                if projector.layers.layers().is_empty() {
                    // Also allow clearing a stack after its fixture was removed.
                    next.projectors.retain(|p| p.fixture_uid != uid);
                } else {
                    if fixtures
                        .and_then(|f| f.inner.get(uid).ok())
                        .is_none_or(|f| f.layout != Some(FixtureLayout::VirtualLaser))
                    {
                        return Err("Select a patched virtual laser projector");
                    }
                    if let Some(existing) = current {
                        *existing = projector.clone();
                    } else {
                        next.projectors.push(projector.clone());
                    }
                }
            }
            LaserLibraryCommand::DeletePattern { id } => {
                check_pattern_removal(cues, *id)?;
                if next
                    .projectors
                    .iter()
                    .any(|p| p.layers.layers().iter().any(|l| l.pattern_id == *id))
                {
                    return Err("Remove this pattern from all projector layers before deleting it");
                }
                let index = next
                    .patterns
                    .iter()
                    .position(|p| p.id == *id)
                    .ok_or("Unknown laser pattern")?;
                next.patterns.remove(index);
            }
        }
        next.try_into()
    }
}

/// Edits to virtual patterns and projector configuration stored in the show.
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data", deny_unknown_fields)]
pub enum LaserLibraryCommand {
    /// Save a new asset or revise the pattern with the same stable ID.
    SavePattern(LaserPattern),
    /// Replace one projector's ordered stack. An empty stack removes the assignment.
    SetProjector {
        /// Ordered layers from which this draft was created, empty on first assignment.
        expected_layers: Vec<LaserLayer>,
        /// Replacement stack for the same projector.
        projector: LaserProjector,
    },
    /// Delete an unused asset.
    DeletePattern {
        /// Stable identity of the asset to remove.
        #[typeshare(serialized_as = "String")]
        id: PatternId,
    },
}

impl IngressCommand for LaserLibraryCommand {}

/// An internal inverse keeps just the affected row and its original position.
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
enum RestoreLaserLibrary {
    Pattern(PatternId, Option<(usize, LaserPattern)>),
    Projector(Uuid, Option<(usize, LaserProjector)>),
}

impl EngineOperation for RestoreLaserLibrary {}

impl RestoreLaserLibrary {
    /// Capture either the previous asset or its absence before creation.
    fn pattern(library: &LaserLibrary, id: PatternId) -> Self {
        let previous = library
            .patterns
            .iter()
            .position(|p| p.id == id)
            .map(|i| (i, library.patterns[i].clone()));
        Self::Pattern(id, previous)
    }

    /// Preserve a projector's complete drawing order and independent controls.
    fn projector(library: &LaserLibrary, uid: Uuid) -> Self {
        let previous = library
            .projectors
            .iter()
            .position(|p| p.fixture_uid == uid)
            .map(|i| (i, library.projectors[i].clone()));
        Self::Projector(uid, previous)
    }

    /// Replay against the current library, keeping unrelated edits and validating references.
    fn apply(
        &self,
        current: &LaserLibrarySettings,
        cues: CueSources<'_>,
    ) -> Result<LaserLibrarySettings, &'static str> {
        let mut next = current.0.clone();
        match self {
            Self::Pattern(id, previous) => {
                if previous.is_none() {
                    check_pattern_removal(cues, *id)?;
                }
                next.patterns.retain(|p| p.id != *id);
                if let Some((i, pattern)) = previous {
                    next.patterns
                        .insert((*i).min(next.patterns.len()), pattern.clone());
                }
            }
            Self::Projector(uid, previous) => {
                if let Some(projector) = next.projectors.iter().find(|p| p.fixture_uid == *uid) {
                    let after = previous
                        .as_ref()
                        .map_or(&[][..], |(_, p)| p.layers.layers());
                    check_layer_removal(cues, *uid, projector.layers.layers(), after)?;
                }
                next.projectors.retain(|p| p.fixture_uid != *uid);
                if let Some((i, projector)) = previous {
                    next.projectors
                        .insert((*i).min(next.projectors.len()), projector.clone());
                }
            }
        }
        next.try_into()
    }
}

impl Undoable for LaserLibraryCommand {
    /// Preserve the exact prior revision for every successful edit.
    fn inverse(&self, ctx: &UndoContext) -> Option<Box<dyn Undoable>> {
        let current = &ctx.world.resource::<LaserLibrarySettings>().0;
        Some(Box::new(match self {
            Self::SavePattern(pattern) => RestoreLaserLibrary::pattern(current, pattern.id),
            Self::DeletePattern { id } => RestoreLaserLibrary::pattern(current, *id),
            Self::SetProjector { projector, .. } => {
                RestoreLaserLibrary::projector(current, projector.fixture_uid)
            }
        }))
    }

    /// Identify the operator action in undo history.
    fn description(&self) -> String {
        match self {
            Self::SavePattern(pattern) => format!("Save laser pattern {}", pattern.name),
            Self::SetProjector { .. } => "Edit projector layers".to_owned(),
            Self::DeletePattern { .. } => "Delete laser pattern".to_owned(),
        }
    }
}

impl Undoable for RestoreLaserLibrary {
    /// Capture the opposite revision before applying undo or redo.
    fn inverse(&self, ctx: &UndoContext) -> Option<Box<dyn Undoable>> {
        let current = &ctx.world.resource::<LaserLibrarySettings>().0;
        Some(Box::new(match self {
            Self::Pattern(id, _) => Self::pattern(current, *id),
            Self::Projector(uid, _) => Self::projector(current, *uid),
        }))
    }

    /// Name internal restores in history without exposing a client command.
    fn description(&self) -> String {
        "Restore laser library".to_owned()
    }
}

/// Apply a previously validated revision captured by the undo registry.
fn restore(
    mut events: MessageReader<EngineOperationEnvelope<RestoreLaserLibrary>>,
    mut settings: ResMut<LaserLibrarySettings>,
    cues: Option<Res<DataProvider<Cue>>>,
    sequences: Option<Res<DataProvider<Sequence>>>,
    mut responder: CommandResponder,
) {
    let sources = CueSources {
        cues: cues.as_deref(),
        sequences: sequences.as_deref(),
    };
    for event in events.read() {
        let result = event
            .operation
            .apply(&settings, sources)
            .map(|next| settings.set_if_neq(next));
        let Some(command_id) = event.command_id else {
            continue;
        };
        let response = match result {
            Ok(_) => responder.succeed(command_id),
            Err(reason) => responder.fail(
                command_id,
                CommandError::new("laser_library.invalid", reason),
            ),
        };
        if let Err(error) = response {
            tracing::error!(%command_id, %error, "laser_library_restore_failed");
        }
    }
}

/// Check fixture identities at command time, before publishing the section.
fn handle_edits(
    mut events: MessageReader<CommandEnvelope<LaserLibraryCommand>>,
    mut settings: ResMut<LaserLibrarySettings>,
    fixtures: Option<Res<FixtureDataProviderExt>>,
    cues: Option<Res<DataProvider<Cue>>>,
    sequences: Option<Res<DataProvider<Sequence>>>,
    mut responder: CommandResponder,
) {
    let sources = CueSources {
        cues: cues.as_deref(),
        sequences: sequences.as_deref(),
    };
    for event in events.read() {
        let response = match settings.edited(&event.command, fixtures.as_deref(), sources) {
            Ok(next) => {
                settings.set_if_neq(next);
                responder.succeed(event.command_id)
            }
            Err(reason) => responder.fail(
                event.command_id,
                CommandError::new("laser_library.invalid", reason),
            ),
        };
        if let Err(error) = response {
            tracing::error!(command_id = %event.command_id, %error, "laser_library_completion_failed");
        }
    }
}

/// Register the show-backed section and the command handler that checks the live patch.
pub(super) fn build(app: &mut App) {
    app.register_settings_section(LaserLibrarySettings::SECTION);
    if app.is_plugin_added::<UndoPlugin>() {
        register_client_command::<LaserLibraryCommand>(app, Undo::Captured);
        register_engine_operation::<RestoreLaserLibrary>(app);
        let mut registry = app.world_mut().resource_mut::<UndoRegistry>();
        registry.register::<LaserLibraryCommand>();
        registry.register_operation::<RestoreLaserLibrary>();
        app.add_systems(
            ApplyCommands,
            restore
                .after(handle_edits)
                .in_set(EventHandling)
                .in_set(SettingsCommandHandling),
        );
    } else {
        register_client_command::<LaserLibraryCommand>(app, Undo::Skipped);
    }
    app.add_systems(
        ApplyCommands,
        handle_edits
            .in_set(EventHandling)
            .in_set(SettingsCommandHandling),
    );
}

#[cfg(test)]
mod tests {
    use nightfall_fixtures::prelude::Fixture;
    use nightfall_laser_model::LayerId;

    use super::*;

    /// Create a named asset and two independently controlled instances.
    fn example() -> (LaserPattern, LaserProjector) {
        let pattern = LaserPattern {
            id: PatternId(Uuid::from_u128(1)),
            name: "Blue tunnel".to_owned(),
            shape: "tunnel".to_owned(),
            strokes: None,
            timing: None,
            scale: 80.0,
            rotation: 45.0,
        };
        let layer = LaserLayer {
            id: LayerId(Uuid::from_u128(2)),
            pattern_id: pattern.id,
            phase: 0.0,
            speed: -30.0,
            intensity: 50.0,
        };
        let second = LaserLayer {
            id: LayerId(Uuid::from_u128(3)),
            phase: 180.0,
            ..layer
        };
        let projector = LaserProjector {
            fixture_uid: Uuid::from_u128(4),
            layers: vec![layer, second].try_into().unwrap(),
        };
        (pattern, projector)
    }

    /// Exercise the actual settings capture and restore path, including ordered layers.
    #[test]
    fn laser_library_reopens_and_resets_on_an_empty_show() {
        let (pattern, projector) = example();
        let settings = LaserLibrarySettings(LaserLibrary {
            patterns: vec![pattern],
            projectors: vec![projector],
        });
        let mut world = World::new();
        register_settings_section(&mut world, LaserLibrarySettings::SECTION);
        world.insert_resource(settings.clone());
        sync_settings_values(&mut world);
        let snapshot = world.resource::<SettingsValues>().saved();
        let layers = &snapshot["laser_library"]["projectors"][0]["layers"];
        assert_eq!(layers[1]["phase"], 180.0);
        assert_eq!(layers[0]["pattern_id"], "00000000000000000000000000000001");
        load_saved_settings(&mut world, &Default::default());
        assert_eq!(
            *world.resource::<LaserLibrarySettings>(),
            LaserLibrarySettings::default()
        );
        load_saved_settings(&mut world, &snapshot);
        assert_eq!(*world.resource::<LaserLibrarySettings>(), settings);
    }

    /// Undo uses stable layer identities and exact pool order, even for deleted assets.
    #[test]
    fn laser_library_captures_undo_and_redo() {
        let (pattern, projector) = example();
        let original = LaserLibrarySettings(LaserLibrary {
            patterns: vec![pattern],
            projectors: vec![projector.clone()],
        });
        let mut world = World::new();
        world.insert_resource(original.clone());
        let clear = LaserLibraryCommand::SetProjector {
            expected_layers: projector.layers.layers().to_vec(),
            projector: LaserProjector {
                layers: Default::default(),
                ..projector
            },
        };
        let undo = clear.inverse(&UndoContext { world: &world }).unwrap();
        let edited = original
            .edited(&clear, None, CueSources::default())
            .unwrap();
        world.insert_resource(edited.clone());
        let redo = undo.inverse(&UndoContext { world: &world }).unwrap();
        assert_eq!(
            undo.as_any()
                .downcast_ref::<RestoreLaserLibrary>()
                .unwrap()
                .apply(&edited, CueSources::default())
                .unwrap(),
            original
        );
        assert_eq!(
            redo.as_any()
                .downcast_ref::<RestoreLaserLibrary>()
                .unwrap()
                .apply(&original, CueSources::default())
                .unwrap(),
            edited
        );
    }

    /// Isolated hosts without an undo dispatcher must still register the section.
    #[test]
    fn laser_library_registers_with_and_without_undo() {
        for undo in [false, true] {
            let mut app = App::new();
            app.add_plugins(nightfall_engine::EnginePlugin);
            if undo {
                app.add_plugins(UndoPlugin);
            }
            build(&mut app);
            assert!(app.world().contains_resource::<LaserLibrarySettings>());
            assert_eq!(
                app.world()
                    .contains_resource::<Messages<EngineOperationEnvelope<RestoreLaserLibrary>>>(),
                undo
            );
        }
    }

    /// A replay must preserve unrelated changes and cannot strand a layer.
    #[test]
    fn laser_library_undo_checks_the_latest_revision() {
        let (pattern, projector) = example();
        let undo_creation = RestoreLaserLibrary::Pattern(pattern.id, None);
        let other = LaserPattern {
            id: PatternId(Uuid::from_u128(77)),
            ..pattern.clone()
        };
        let mut current = LaserLibrarySettings(LaserLibrary {
            patterns: vec![pattern, other.clone()],
            projectors: vec![projector],
        });
        assert!(
            undo_creation
                .apply(&current, CueSources::default())
                .is_err()
        );
        current.0.projectors.clear();
        let restored = undo_creation
            .apply(&current, CueSources::default())
            .unwrap();
        assert_eq!(restored.0.patterns, [other]);
    }

    /// Only a patched virtual laser accepts layers, and references block asset deletion.
    #[test]
    fn laser_library_checks_patch_and_dependencies_before_editing() {
        use LaserLibraryCommand::*;
        let (pattern, projector) = example();
        let mut fixtures = FixtureDataProviderExt::default();
        let mut fixture = Fixture::default();
        fixture.identifiers.uid = projector.fixture_uid;
        fixture.identifiers.id = 1;
        fixtures.inner.add(fixture.clone()).unwrap();
        let assign = SetProjector {
            expected_layers: vec![],
            projector: projector.clone(),
        };
        let empty = LaserLibrarySettings::default();
        let mut saved = empty
            .edited(&SavePattern(pattern.clone()), None, CueSources::default())
            .unwrap();
        assert!(
            saved
                .edited(&assign, Some(&fixtures), CueSources::default())
                .is_err()
        );
        fixtures.inner.remove(&projector.fixture_uid).unwrap();
        fixture.layout = Some(FixtureLayout::VirtualLaser);
        fixtures.inner.add(fixture).unwrap();
        assert!(
            empty
                .edited(&assign, Some(&fixtures), CueSources::default())
                .is_err()
        );
        saved = saved
            .edited(&assign, Some(&fixtures), CueSources::default())
            .unwrap();
        let delete = DeletePattern { id: pattern.id };
        assert!(saved.edited(&delete, None, CueSources::default()).is_err());
        let clear = SetProjector {
            expected_layers: projector.layers.layers().to_vec(),
            projector: LaserProjector {
                layers: Default::default(),
                ..projector
            },
        };
        let cleared = saved.edited(&clear, None, CueSources::default()).unwrap();
        assert_eq!(
            cleared
                .edited(&delete, None, CueSources::default())
                .unwrap(),
            empty
        );
    }

    /// Neither ordinary edits nor undo may orphan a cue-only pattern or layer.
    #[test]
    fn laser_library_preserves_cue_and_part_targets() {
        use nightfall_cues::prelude::CuePart;

        let (pattern, projector) = example();
        let id = PatternId(Uuid::from_u128(77));
        let library = LaserLibrarySettings(LaserLibrary {
            patterns: vec![pattern.clone(), LaserPattern { id, ..pattern }],
            projectors: vec![projector.clone()],
        });
        let uid = projector.fixture_uid;
        let layers = projector.layers.layers();
        let assertion = LayerAssertion {
            fixture_uid: uid,
            layer_id: layers[1].id,
            value: LayerValue::Pattern(id),
        };
        let delete = LaserLibraryCommand::DeletePattern { id };
        let clear = LaserLibraryCommand::SetProjector {
            expected_layers: layers.to_vec(),
            projector: LaserProjector {
                fixture_uid: uid,
                layers: Default::default(),
            },
        };
        let undo_pattern = RestoreLaserLibrary::Pattern(id, None);
        let undo_projector = RestoreLaserLibrary::Projector(uid, None);
        let assert_protected = |sources: CueSources<'_>| {
            for command in [&delete, &clear] {
                let error = library.edited(command, None, sources).unwrap_err();
                assert!(error.contains("cues and cue parts"));
            }
            for undo in [&undo_pattern, &undo_projector] {
                assert!(undo.apply(&library, sources).is_err());
            }
        };
        for nested in [false, true] {
            let mut cue = Cue::default();
            if nested {
                cue.parts.push(CuePart {
                    laser_layers: vec![assertion],
                    ..Default::default()
                });
            } else {
                cue.laser_layers.push(assertion);
            }
            let mut cues = DataProvider::<Cue>::default();
            cues.add(cue.clone()).unwrap();
            let sources = CueSources {
                cues: Some(&cues),
                sequences: None,
            };
            for sequence in [
                Sequence {
                    setup_cue: cue.clone(),
                    ..Default::default()
                },
                Sequence {
                    release_cue: cue,
                    ..Default::default()
                },
            ] {
                let mut sequences = DataProvider::<Sequence>::default();
                sequences.add(sequence).unwrap();
                let built_in = CueSources {
                    cues: None,
                    sequences: Some(&sequences),
                };
                assert_protected(built_in);
            }
            assert_protected(sources);
            // Layer IDs are scoped to the projector, and drawing order is independent.
            check_layer_removal(sources, Uuid::from_u128(88), layers, &[]).unwrap();
            check_layer_removal(sources, uid, layers, &[layers[1], layers[0]]).unwrap();
            check_layer_removal(sources, uid, layers, &layers[1..]).unwrap();
            assert!(check_layer_removal(sources, uid, layers, &layers[..1]).is_err());
            cues.clear();
            let empty = CueSources {
                cues: Some(&cues),
                sequences: None,
            };
            for command in [&delete, &clear] {
                library.edited(command, None, empty).unwrap();
            }
            for undo in [&undo_pattern, &undo_projector] {
                undo.apply(&library, empty).unwrap();
            }
        }
    }

    /// A concurrent reordering must block a stale replacement or deletion.
    #[test]
    fn laser_library_drafts_require_the_same_ordered_baseline() {
        let (pattern, projector) = example();
        let library = LaserLibrarySettings(LaserLibrary {
            patterns: vec![pattern],
            projectors: vec![projector.clone()],
        });
        let mut stale = projector.layers.layers().to_vec();
        stale.reverse();
        for layers in [projector.layers.clone(), Default::default()] {
            let command = LaserLibraryCommand::SetProjector {
                expected_layers: stale.clone(),
                projector: LaserProjector {
                    layers,
                    ..projector.clone()
                },
            };
            let error = library
                .edited(&command, None, CueSources::default())
                .unwrap_err();
            assert!(error.contains("Reload the stack"));
        }
        assert_eq!(library.0.projectors, [projector]);
    }

    /// Validate through the public storage entry before the show reaches the world.
    #[test]
    fn laser_library_corruption_prevents_show_replacement() {
        let (pattern, projector) = example();
        let mut snapshot = crate::contributors::collect_save_contributions(&[]);
        snapshot
            .settings
            .insert("future".to_owned(), serde_json::json!({"untouched": true}));
        snapshot.settings.insert(
            "laser_library".to_owned(),
            serde_json::json!({
                "patterns": [pattern],
                "projectors": [projector],
            }),
        );
        let mut data = serde_json::to_value(&snapshot).unwrap();
        let parsed = crate::parse_showfile_snapshot_json(&data.to_string(), "valid").unwrap();
        assert_eq!(parsed.settings, snapshot.settings);
        data["settings"]["laser_library"]["patterns"] = serde_json::json!([]);
        let error = crate::parse_showfile_snapshot_json(&data.to_string(), "broken").unwrap_err();
        assert!(error.contains("settings.laser_library"));
        assert!(error.contains("missing pattern"));
        data.as_object_mut().unwrap().remove("settings");
        let parsed = crate::parse_showfile_snapshot_json(&data.to_string(), "no settings").unwrap();
        assert!(parsed.settings.is_empty());
    }

    /// Reject bad saved data with the same limits as commands.
    #[test]
    fn laser_library_validates_loaded_assets_and_references() {
        let (pattern, projector) = example();
        let snapshot = serde_json::json!({"patterns":[pattern], "projectors":[projector]});
        for (path, bad) in [
            ("/patterns/0/shape", serde_json::json!("invalid")),
            ("/patterns/0/name", serde_json::json!("   ")),
            ("/patterns/0/scale", serde_json::json!(0)),
            ("/patterns/0/rotation", serde_json::json!(360)),
            (
                "/patterns/0/id",
                serde_json::json!("FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF"),
            ),
            ("/projectors/0/layers/0/speed", serde_json::json!(61)),
            ("/projectors/0/layers/0/intensity", serde_json::json!(-1)),
            ("/projectors/0/layers/0/phase", serde_json::json!(360)),
            (
                "/projectors/0/layers/0/pattern_id",
                serde_json::json!("00000000000000000000000000000002"),
            ),
            (
                "/projectors/0/layers",
                serde_json::json!(vec![projector.layers.layers()[0]; 9]),
            ),
        ] {
            let mut invalid = snapshot.clone();
            *invalid.pointer_mut(path).unwrap() = bad;
            assert!(
                serde_json::from_value::<LaserLibrarySettings>(invalid).is_err(),
                "{path}"
            );
        }
    }
}
