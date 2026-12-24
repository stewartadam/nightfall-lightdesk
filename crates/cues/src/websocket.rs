// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! WebSocket integration for cue commands.
//!
//! This module handles self-registration with the websocket infrastructure and
//! owns all cue-related websocket forwarding logic.

use bevy_ecs::prelude::*;
use bevy_ecs::system::SystemParam;
use nightfall::prelude::{Blueprint, ColorPath};
use nightfall_engine::prelude::*;
use nightfall_fixtures::prelude::FixtureDataProviderExt;
use nightfall_selection_runtime::SpatialSelectionResolver;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::CueCommand;
use crate::cue::{Cue, Sequence};
use crate::duration::{CueDurationProfile, CueDurationResolver};
use crate::sequence_lookahead::{SequenceLookaheadInputs, SequenceLookaheadStates};

/// Resolved cue timing profile for UI/status surfaces.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[typeshare::typeshare]
pub struct CueDurationProfileMessage {
    /// Cue definition UID.
    #[serde(with = "nightfall::serde_uuid_simple")]
    pub cue_uid: Uuid,
    /// Operator-facing cue ID.
    pub cue_id: u32,
    /// Resolved duration profile for the cue definition.
    pub profile: CueDurationProfile,
}

/// Backend-authored lookahead state for one visible sequence editor row.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[typeshare::typeshare]
pub struct SequenceLookaheadRowState {
    /// Cue definition UID for this row.
    #[serde(with = "nightfall::serde_uuid_simple")]
    pub cue_uid: Uuid,
    /// Optional cue part ID. `None` addresses the cue row; `Some(0)` addresses the top-level part.
    pub part_id: Option<u32>,
    /// Whether this row owns lookahead values.
    pub lookahead_enabled: bool,
    /// Downstream source cue IDs whose lookahead assertions may apply from this cue row.
    pub source_cue_ids: Vec<u32>,
}

/// Backend-authored lookahead projection for one sequence.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[typeshare::typeshare]
pub struct SequenceLookaheadStateMessage {
    /// Sequence definition UID.
    #[serde(with = "nightfall::serde_uuid_simple")]
    pub sequence_uid: Uuid,
    /// Lookahead row state keyed by cue and optional part ID.
    pub rows: Vec<SequenceLookaheadRowState>,
}

/// UI payload for removing a cue definition from keyed stores.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[typeshare::typeshare]
pub struct RemovedCueDefinition {
    /// Cue definition UID.
    #[serde(with = "nightfall::serde_uuid_simple")]
    pub uid: Uuid,
}

/// UI payload for removing a sequence definition from keyed stores.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[typeshare::typeshare]
pub struct RemovedSequenceDefinition {
    /// Sequence definition UID.
    #[serde(with = "nightfall::serde_uuid_simple")]
    pub uid: Uuid,
}

/// Committed backend cue definition change ready for websocket publication.
#[derive(Clone, Debug, Message)]
pub enum CueDefinitionChange {
    /// A cue definition was inserted or updated.
    Updated(Box<Cue>),
    /// A cue definition was removed.
    Removed {
        /// Removed cue definition UID.
        uid: Uuid,
    },
}

/// Committed backend sequence definition change ready for websocket publication.
#[derive(Clone, Debug, Message)]
pub enum SequenceDefinitionChange {
    /// A sequence definition was inserted or updated.
    Updated(Box<Sequence>),
    /// A sequence definition was removed.
    Removed {
        /// Removed sequence definition UID.
        uid: Uuid,
    },
}

/// Whether a resynced client still needs the lookahead state of every sequence.
#[derive(Resource, Default)]
pub struct SequenceLookaheadStatesRequested(bool);

impl SequenceLookaheadStatesRequested {
    /// Returns whether the state was requested and clears the request.
    fn take(&mut self) -> bool {
        std::mem::take(&mut self.0)
    }
}

/// Wrapper for serializing cue lists with WsOutbound-compatible format
#[derive(Serialize)]
#[serde(tag = "type", content = "data")]
#[typeshare::typeshare]
pub enum CueWsMessage<'a> {
    /// List of all cues
    CueDefinitions(&'a [Cue]),
    /// One committed cue definition update.
    CueDefinitionUpdated(&'a Cue),
    /// One committed cue definition removal.
    CueDefinitionRemoved(&'a RemovedCueDefinition),
    /// List of all sequences
    SequenceDefinitions(&'a [Sequence]),
    /// One committed sequence definition update.
    SequenceDefinitionUpdated(&'a Sequence),
    /// One committed sequence definition removal.
    SequenceDefinitionRemoved(&'a RemovedSequenceDefinition),
    /// List of all color path definitions
    ColorPathDefinitions(&'a [ColorPath]),
    /// Resolved timing profiles for all cues
    CueDurationProfiles(&'a [CueDurationProfileMessage]),
    /// Resolved timing profile for one committed cue definition update.
    CueDurationProfileUpdated(&'a CueDurationProfileMessage),
    /// Timing profile removal for one removed cue definition.
    CueDurationProfileRemoved(&'a RemovedCueDefinition),
    /// Backend-authored lookahead projections for all sequences
    SequenceLookaheadStates(&'a [SequenceLookaheadStateMessage]),
    /// A cue command for reactive UI handling
    CueCommand(&'a CueCommand),
}

/// Builds one UI-facing duration profile for a cue definition.
pub fn cue_duration_profile_message(
    cue: &Cue,
    fixture_data_provider: &FixtureDataProviderExt,
    blueprint_data_provider: Option<&DataProvider<Blueprint>>,
    selection_resolver: &SpatialSelectionResolver,
) -> CueDurationProfileMessage {
    CueDurationProfileMessage {
        cue_uid: cue.identifiers.uid,
        cue_id: cue.identifiers.id,
        profile: fixture_data_provider.cue_duration_profile(
            cue,
            blueprint_data_provider,
            selection_resolver,
        ),
    }
}

/// Builds UI-facing duration profiles from the same cue-domain resolver used by timeline planning.
pub fn cue_duration_profile_messages(
    cue_data_provider: &DataProvider<Cue>,
    fixture_data_provider: &FixtureDataProviderExt,
    blueprint_data_provider: Option<&DataProvider<Blueprint>>,
    selection_resolver: &SpatialSelectionResolver,
) -> Vec<CueDurationProfileMessage> {
    cue_data_provider
        .iter()
        .map(|entry| {
            let cue = entry.value();
            cue_duration_profile_message(
                cue,
                fixture_data_provider,
                blueprint_data_provider,
                selection_resolver,
            )
        })
        .collect()
}

/// The cue definitions feed, replayed to clients that resync; edits go out as definition deltas.
#[derive(SystemParam)]
pub(crate) struct CuesFeed<'w> {
    cues: Res<'w, DataProvider<Cue>>,
}

impl ClientFeed for CuesFeed<'static> {
    /// Publishes every cue definition.
    fn publish(feed: &CuesFeed<'_>, sink: &ClientEventSink) {
        let cues: Vec<Cue> = feed
            .cues
            .iter()
            .map(|entry| entry.value().clone())
            .collect();
        sink.publish(
            DISCRIMINATOR_NON_DROPPABLE,
            &CueWsMessage::CueDefinitions(&cues),
        );
    }
}

/// The resolved cue duration profiles feed, resent when fixture or Blueprint data changes how cue
/// timing resolves.
#[derive(SystemParam)]
pub(crate) struct CueDurationProfilesFeed<'w> {
    cues: Res<'w, DataProvider<Cue>>,
    fixture_data_provider: Res<'w, FixtureDataProviderExt>,
    blueprint_data_provider: Option<Res<'w, DataProvider<Blueprint>>>,
    selection_resolver: SpatialSelectionResolver<'w>,
}

impl ClientFeed for CueDurationProfilesFeed<'static> {
    /// Publishes the resolved duration profile of every cue.
    fn publish(feed: &CueDurationProfilesFeed<'_>, sink: &ClientEventSink) {
        let profiles = cue_duration_profile_messages(
            &feed.cues,
            &feed.fixture_data_provider,
            feed.blueprint_data_provider.as_deref(),
            &feed.selection_resolver,
        );
        sink.publish(
            DISCRIMINATOR_NON_DROPPABLE,
            &CueWsMessage::CueDurationProfiles(&profiles),
        );
    }
}

/// The sequence definitions feed, replayed to clients that resync; edits go out as definition
/// deltas.
#[derive(SystemParam)]
pub(crate) struct SequencesFeed<'w> {
    sequences: Res<'w, DataProvider<Sequence>>,
}

impl ClientFeed for SequencesFeed<'static> {
    /// Publishes every sequence definition.
    fn publish(feed: &SequencesFeed<'_>, sink: &ClientEventSink) {
        let sequences: Vec<Sequence> = feed
            .sequences
            .iter()
            .map(|entry| entry.value().clone())
            .collect();
        sink.publish(
            DISCRIMINATOR_NON_DROPPABLE,
            &CueWsMessage::SequenceDefinitions(&sequences),
        );
    }
}

/// The color path definitions feed.
#[derive(SystemParam)]
pub(crate) struct ColorPathsFeed<'w> {
    color_paths: Res<'w, DataProvider<ColorPath>>,
}

impl ClientFeed for ColorPathsFeed<'static> {
    /// Publishes every color path definition.
    fn publish(feed: &ColorPathsFeed<'_>, sink: &ClientEventSink) {
        let color_paths: Vec<ColorPath> = feed
            .color_paths
            .iter()
            .map(|entry| entry.value().clone())
            .collect();
        sink.publish(
            DISCRIMINATOR_NON_DROPPABLE,
            &CueWsMessage::ColorPathDefinitions(&color_paths),
        );
    }
}

/// Send one committed cue definition update and its resolved duration profile.
pub fn send_cue_definition_update(
    cue: &Cue,
    fixture_data_provider: &FixtureDataProviderExt,
    blueprint_data_provider: Option<&DataProvider<Blueprint>>,
    selection_resolver: &SpatialSelectionResolver,
    broadcaster: &ClientEventSink,
) {
    let profile = cue_duration_profile_message(
        cue,
        fixture_data_provider,
        blueprint_data_provider,
        selection_resolver,
    );

    broadcaster.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &CueWsMessage::CueDefinitionUpdated(cue),
    );
    broadcaster.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &CueWsMessage::CueDurationProfileUpdated(&profile),
    );
    tracing::trace!(
        cue_uid = %cue.identifiers.uid,
        "Sending cue definition update to websocket clients"
    );
}

/// Send one committed cue definition removal and remove its duration profile.
pub fn send_cue_definition_removal(uid: Uuid, broadcaster: &ClientEventSink) {
    let removed = RemovedCueDefinition { uid };

    broadcaster.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &CueWsMessage::CueDefinitionRemoved(&removed),
    );
    broadcaster.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &CueWsMessage::CueDurationProfileRemoved(&removed),
    );
    tracing::trace!(
        cue_uid = %uid,
        "Sending cue definition removal to websocket clients"
    );
}

/// Send one committed sequence definition update.
pub fn send_sequence_definition_update(sequence: &Sequence, broadcaster: &ClientEventSink) {
    broadcaster.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &CueWsMessage::SequenceDefinitionUpdated(sequence),
    );
    tracing::trace!(
        sequence_uid = %sequence.identifiers.uid,
        "Sending sequence definition update to websocket clients"
    );
}

/// Send one committed sequence definition removal.
pub fn send_sequence_definition_removal(uid: Uuid, broadcaster: &ClientEventSink) {
    let removed = RemovedSequenceDefinition { uid };

    broadcaster.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &CueWsMessage::SequenceDefinitionRemoved(&removed),
    );
    tracing::trace!(
        sequence_uid = %uid,
        "Sending sequence definition removal to websocket clients"
    );
}

/// Forward cue commands to the UI for reactive handling.
///
/// Note: CRUD commands (StoreCue, RenameCue, DeleteCue, StoreSequence,
/// RenameSequence, DeleteSequence) are intentionally NOT forwarded here
/// because the command echo would be sent before we know if the operation
/// succeeded. Instead, domain handlers emit committed definition changes after
/// backend stores are updated.
pub fn forward_commands(
    mut events: MessageReader<CommandEnvelope<CueCommand>>,
    _broadcaster: Res<ClientEventSink>,
) {
    // Drain the events to avoid them accumulating
    for _event in events.read() {
        // CRUD commands are not forwarded - rely on change detection instead
    }
}

/// Send committed cue definition changes.
pub fn send_cue_definition_changes(
    mut events: MessageReader<CueDefinitionChange>,
    fixture_data_provider: Res<FixtureDataProviderExt>,
    blueprint_data_provider: Option<Res<DataProvider<Blueprint>>>,
    selection_resolver: SpatialSelectionResolver,
    broadcaster: Res<ClientEventSink>,
) {
    for event in events.read() {
        match event {
            CueDefinitionChange::Updated(cue) => send_cue_definition_update(
                cue,
                &fixture_data_provider,
                blueprint_data_provider.as_deref(),
                &selection_resolver,
                &broadcaster,
            ),
            CueDefinitionChange::Removed { uid } => {
                send_cue_definition_removal(*uid, &broadcaster);
            }
        }
    }
}

/// Send committed sequence definition changes.
pub fn send_sequence_definition_changes(
    mut events: MessageReader<SequenceDefinitionChange>,
    broadcaster: Res<ClientEventSink>,
) {
    for event in events.read() {
        match event {
            SequenceDefinitionChange::Updated(sequence) => {
                send_sequence_definition_update(sequence, &broadcaster);
            }
            SequenceDefinitionChange::Removed { uid } => {
                send_sequence_definition_removal(*uid, &broadcaster);
            }
        }
    }
}

/// Sends the lookahead state of every sequence when a client resynced or an edit changed it.
///
/// Resync only requests the state, so it is sent from client output after `ResyncComplete` and
/// stays off the client's readiness boundary.
pub fn send_sequence_lookahead_states(
    mut states: Local<SequenceLookaheadStates>,
    mut requested: ResMut<SequenceLookaheadStatesRequested>,
    inputs: SequenceLookaheadInputs,
    broadcaster: Res<ClientEventSink>,
) {
    let updated = states.refresh(&inputs);
    if !requested.take() && !updated {
        return;
    }
    let messages = states.messages();
    broadcaster.publish(
        DISCRIMINATOR_NON_DROPPABLE,
        &CueWsMessage::SequenceLookaheadStates(&messages),
    );
    tracing::debug!(
        state_count = messages.len(),
        "Sending sequence lookahead states to websocket clients"
    );
}

/// Requests the sequence lookahead state when a client resyncs, so client output sends it after
/// `ResyncComplete` rather than on the resync's readiness boundary.
pub(crate) fn request_sequence_lookahead_on_resync(
    mut resync: ResyncReplies,
    mut requested: ResMut<SequenceLookaheadStatesRequested>,
) {
    if resync.sink().is_some() {
        requested.0 = true;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::Duration;

    use bevy_app::App;
    use bevy_ecs::system::SystemState;
    use moonshine_kind::Instance;
    use nightfall::prelude::{
        FixtureRef, Group, Identifiers, PartialTransition, SelectionExpr, SpatialSelection,
        TransitionMode, ValueSource,
    };
    use nightfall_dmx::prelude::{Attribute, ParameterValue};
    use nightfall_engine::prelude::{AssertionSet, BoundAssertionSet};
    use nightfall_fixture_model::prelude::*;
    use nightfall_fixtures::prelude::{Fixture, FixtureElement, Parameter, ParameterValues};
    use serde::Serialize;

    use super::*;

    /// Serializes one websocket payload through the backend CBOR codec and decodes it for assertions.
    fn cbor_payload_value<T: Serialize>(payload: &T) -> serde_json::Value {
        let encoded = minicbor_serde::to_vec(payload).expect("payload should encode as CBOR");
        minicbor_serde::from_slice(&encoded).expect("payload should decode as JSON value")
    }

    /// Verifies direct UUID fields in cue websocket payloads serialize as UI string keys.
    #[test]
    fn cue_websocket_payload_uuids_serialize_as_strings() {
        let cue_uid = Uuid::from_u128(0x1234567890abcdef1234567890abcdef);
        let sequence_uid = Uuid::from_u128(0xfedcba0987654321fedcba0987654321);

        let profile = CueDurationProfileMessage {
            cue_uid,
            cue_id: 7,
            profile: CueDurationProfile::default(),
        };
        let profile_value = cbor_payload_value(&CueWsMessage::CueDurationProfileUpdated(&profile));
        assert_eq!(
            profile_value["data"]["cue_uid"],
            cue_uid.simple().to_string()
        );

        let removed_cue = RemovedCueDefinition { uid: cue_uid };
        let removed_cue_value =
            cbor_payload_value(&CueWsMessage::CueDefinitionRemoved(&removed_cue));
        assert_eq!(
            removed_cue_value["data"]["uid"],
            cue_uid.simple().to_string()
        );

        let removed_sequence = RemovedSequenceDefinition { uid: sequence_uid };
        let removed_sequence_value =
            cbor_payload_value(&CueWsMessage::SequenceDefinitionRemoved(&removed_sequence));
        assert_eq!(
            removed_sequence_value["data"]["uid"],
            sequence_uid.simple().to_string()
        );

        let lookahead = SequenceLookaheadStateMessage {
            sequence_uid,
            rows: vec![SequenceLookaheadRowState {
                cue_uid,
                part_id: None,
                lookahead_enabled: true,
                source_cue_ids: Vec::new(),
            }],
        };
        let lookahead_value =
            cbor_payload_value(&CueWsMessage::SequenceLookaheadStates(&[lookahead]));
        assert_eq!(
            lookahead_value["data"][0]["sequence_uid"],
            sequence_uid.simple().to_string()
        );
        assert_eq!(
            lookahead_value["data"][0]["rows"][0]["cue_uid"],
            cue_uid.simple().to_string()
        );
    }

    /// Verifies UI-facing cue duration profiles use the cue-domain duration resolver.
    #[test]
    fn cue_duration_profile_messages_resolve_cue_timing() {
        let mut app = App::new();
        app.insert_resource(DataProvider::<Group>::default());
        app.insert_resource(FixtureDataProviderExt::default());

        let fixture_uid = Uuid::new_v4();
        let fixture_ref = FixtureRef {
            fixture_uid,
            index: Some(1),
        };
        let parameter_metadata = ParameterMetadata {
            attribute: Attribute::Intensity,
            ..Default::default()
        };
        let parameter = unsafe {
            Instance::<Parameter>::from_entity_unchecked(
                app.world_mut()
                    .spawn(Parameter {
                        metadata: parameter_metadata.clone(),
                        values: ParameterValues::default(),
                    })
                    .id(),
            )
        };
        let mut fixtures = app.world_mut().resource_mut::<FixtureDataProviderExt>();
        fixtures
            .inner
            .add(Fixture {
                identifiers: Identifiers {
                    id: 1,
                    uid: fixture_uid,
                    label: "fixture-1".to_owned(),
                },
                elements: vec![FixtureElement {
                    label: "main".to_owned(),
                    parameters: vec![parameter_metadata],
                }],
                ..Default::default()
            })
            .expect("test fixture should be stored");
        fixtures.add_parameter(fixture_ref.clone(), Attribute::Intensity, parameter);

        let cue_uid = Uuid::new_v4();
        let mut cues = DataProvider::<Cue>::default();
        cues.add(Cue {
            identifiers: Identifiers {
                id: 7,
                uid: cue_uid,
                label: "timed cue".to_owned(),
            },
            transitions: PartialTransition {
                delay_in: Some(TransitionMode::Fixed(Duration::from_millis(200))),
                fade_in: Some(TransitionMode::Fixed(Duration::from_millis(500))),
                fade_out: Some(TransitionMode::Fixed(Duration::from_millis(300))),
                ..Default::default()
            },
            instructions: vec![BoundAssertionSet {
                selection: SpatialSelection::identity(SelectionExpr::Resolved(vec![fixture_ref])),
                assertions: AssertionSet {
                    blueprint_application: None,
                    values: HashMap::from([(
                        Attribute::Intensity,
                        ValueSource::Inline(ParameterValue::Absolute { value: 255.0 }),
                    )]),
                    ..Default::default()
                },
            }],
            ..Default::default()
        })
        .expect("test cue should be stored");

        let mut system_state =
            SystemState::<(Res<FixtureDataProviderExt>, SpatialSelectionResolver)>::new(
                app.world_mut(),
            );
        let (fixture_data_provider, selection_resolver) = system_state
            .get(app.world_mut())
            .expect("test system parameters should be available");
        let profiles =
            cue_duration_profile_messages(&cues, &fixture_data_provider, None, &selection_resolver);

        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].cue_uid, cue_uid);
        assert_eq!(profiles[0].cue_id, 7);
        assert_eq!(profiles[0].profile.max_delay_in, Duration::from_millis(200));
        assert_eq!(profiles[0].profile.max_fade_in, Duration::from_millis(500));
        assert_eq!(
            profiles[0].profile.assertion_duration,
            Duration::from_millis(700)
        );
        assert_eq!(
            profiles[0].profile.release_duration,
            Duration::from_millis(300)
        );
    }
}
