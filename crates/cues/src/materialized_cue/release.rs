// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use nightfall_fixture_model::prelude::*;
use uuid::Uuid;

use super::*;

impl MaterializedCue {
    /// Returns whether this cue has the release anchor required by its clock domain.
    pub(super) fn has_release_anchor_for_clock(&self, _clock: Option<&InstanceClock>) -> bool {
        self.release_position.is_some()
    }

    /// Releases the materialized cue and starts the release transitions.
    pub fn release(&mut self) {
        self.release_at_playback_position(None);
    }

    /// Releases the materialized cue at an optional source-local playback position.
    pub fn release_at_playback_position(&mut self, release_position: Option<Duration>) {
        let release_position = release_position.unwrap_or_default();
        self.release_position = Some(release_position);
        [&mut self.values.absolute, &mut self.values.relative]
            .iter_mut()
            .for_each(|layer| {
                layer.iter_mut().for_each(|(_, (_, maybe_transition))| {
                    if let Some(transition) = maybe_transition.as_mut() {
                        transition.mark_released_at_position_if_unset(release_position);
                    }
                });
            });
    }

    /// Returns release timing entries materialized by parameter.
    pub(crate) fn release_timings_by_parameter(&self) -> ParameterMap<MaterializedTransition> {
        let mut release_timings = ParameterMap::new();
        for (parameter, (_, transition)) in self
            .values
            .absolute
            .iter()
            .chain(self.values.relative.iter())
        {
            if let Some(transition) = transition {
                release_timings.insert(parameter, transition.clone());
            }
        }
        for (parameter, transition) in self.release_timing_overrides.iter() {
            release_timings.insert(parameter, transition.clone());
        }
        release_timings
    }

    /// Releases this cue at an optional source-local playback position after applying look holds.
    pub fn release_with_ltp_hold_at_playback_position(
        &mut self,
        data_provider: &FixtureDataProviderExt,
        parameter_query: &Query<InstanceRef<Parameter>>,
        release_position: Option<Duration>,
    ) {
        self.apply_release_holds(data_provider, parameter_query);

        let release_position = release_position.unwrap_or_default();
        self.release_position = Some(release_position);
        [&mut self.values.absolute, &mut self.values.relative]
            .iter_mut()
            .for_each(|layer| {
                layer.iter_mut().for_each(|(_, (_, maybe_transition))| {
                    if let Some(transition) = maybe_transition.as_mut() {
                        transition.mark_released_at_position_if_unset(release_position);
                    }
                });
            });
    }

    /// Adjusts this cue's release timing so each fixture fades out the way a lit look should:
    /// LTP values wait for dimmers that fade to dark, and dimmers that rest lit wait for the
    /// colors they dim.
    pub(crate) fn apply_release_holds(
        &mut self,
        data_provider: &FixtureDataProviderExt,
        parameter_query: &Query<InstanceRef<Parameter>>,
    ) {
        self.delay_ltp_release_until_htp_release_complete(data_provider, parameter_query);
        self.hold_lit_dimmers_until_followers_release(data_provider, parameter_query);
    }

    /// Extends LTP release delay while same-fixture intensity is fading out.
    fn delay_ltp_release_until_htp_release_complete(
        &mut self,
        data_provider: &FixtureDataProviderExt,
        parameter_query: &Query<InstanceRef<Parameter>>,
    ) {
        let htp_release_by_fixture_uid =
            self.htp_intensity_release_duration_by_fixture_uid(data_provider, parameter_query);
        if htp_release_by_fixture_uid.is_empty() {
            return;
        }

        let start_position = self.start_position;
        [&mut self.values.absolute, &mut self.values.relative]
            .iter_mut()
            .for_each(|layer| {
                layer.iter_mut().for_each(|(parameter, (_, transition))| {
                    let Ok(parameter_ref) = parameter_query.get(parameter.entity()) else {
                        return;
                    };
                    if !matches!(parameter_ref.metadata.merge_type, MergeStrategy::LTP) {
                        return;
                    }
                    let Some(fixture_ref) =
                        data_provider.try_fixture_ref_for_parameter(&parameter_ref.instance())
                    else {
                        return;
                    };
                    let Some(hold_duration) =
                        htp_release_by_fixture_uid.get(&fixture_ref.fixture_uid)
                    else {
                        return;
                    };
                    if hold_duration.is_zero() {
                        return;
                    }

                    let transition =
                        transition.get_or_insert_with(|| instant_transition(start_position));
                    transition.set_out_timing(
                        hold_duration.saturating_add(transition.delay_out()),
                        transition.fade_out(),
                        transition.curve_out(),
                    );
                });
            });
    }

    /// Fades this cue's look out the way a real dimmer would where a dimmer rests lit.
    ///
    /// Releasing a dimmer toward a lit default while the colors it dims fade toward dark would
    /// brighten a dim look before it went out. So each parameter that a lit-resting dimmer in
    /// this cue scales through a `Multiply` relation releases over at least the dimmer's release
    /// span, keeping its own delay and curve, and the dimmer holds its level until those
    /// followers finish, then fades to its default with its own fade.
    fn hold_lit_dimmers_until_followers_release(
        &mut self,
        data_provider: &FixtureDataProviderExt,
        parameter_query: &Query<InstanceRef<Parameter>>,
    ) {
        let start_position = self.start_position;
        let mut lit_dimmer_release = ParameterMap::<Duration>::new();
        for (parameter, (_, transition)) in self
            .values
            .absolute
            .iter()
            .chain(self.values.relative.iter())
        {
            let Ok(parameter_ref) = parameter_query.get(parameter.entity()) else {
                continue;
            };
            if parameter_ref.metadata.default_is_dark() {
                continue;
            }
            let release = transition
                .as_ref()
                .map(MaterializedTransition::release_duration)
                .unwrap_or_default();
            lit_dimmer_release.insert(parameter, release);
        }
        if lit_dimmer_release.is_empty() {
            return;
        }

        let mut follower_release = ParameterMap::<Duration>::new();
        for layer in [&mut self.values.absolute, &mut self.values.relative] {
            for (parameter, (_, transition)) in layer.iter_mut() {
                let Ok(parameter_ref) = parameter_query.get(parameter.entity()) else {
                    continue;
                };
                let masters: Vec<ParameterRef> = multiply_masters(&parameter_ref, data_provider)
                    .filter(|master| lit_dimmer_release.contains_key(*master))
                    .collect();
                let Some(dimmer_release) = masters
                    .iter()
                    .filter_map(|master| lit_dimmer_release.get(*master).copied())
                    .max()
                else {
                    continue;
                };
                let own_release = transition
                    .as_ref()
                    .map(MaterializedTransition::release_duration)
                    .unwrap_or_default();
                if own_release < dimmer_release {
                    let transition =
                        transition.get_or_insert_with(|| instant_transition(start_position));
                    let delay = transition.delay_out();
                    transition.set_out_timing(
                        delay,
                        dimmer_release.saturating_sub(delay),
                        transition.curve_out(),
                    );
                }
                let release = own_release.max(dimmer_release);
                for master in masters {
                    let held = follower_release.get(master).copied().unwrap_or_default();
                    follower_release.insert(master, held.max(release));
                }
            }
        }

        for layer in [&mut self.values.absolute, &mut self.values.relative] {
            for (parameter, (_, transition)) in layer.iter_mut() {
                let Some(hold) = follower_release.get(parameter).copied() else {
                    continue;
                };
                if hold.is_zero() {
                    continue;
                }
                let transition =
                    transition.get_or_insert_with(|| instant_transition(start_position));
                transition.set_out_timing(hold, transition.fade_out(), transition.curve_out());
            }
        }
    }

    /// Returns intensity release duration by fixture for this cue's output, counting only
    /// dimmers that release dark: a dimmer that rests lit gives its colors nothing to wait for.
    fn htp_intensity_release_duration_by_fixture_uid(
        &self,
        data_provider: &FixtureDataProviderExt,
        parameter_query: &Query<InstanceRef<Parameter>>,
    ) -> HashMap<Uuid, Duration> {
        let mut release_by_fixture_uid: HashMap<Uuid, Duration> = HashMap::new();
        for (parameter, (_, transition)) in self
            .values
            .absolute
            .iter()
            .chain(self.values.relative.iter())
        {
            let Ok(parameter_ref) = parameter_query.get(parameter.entity()) else {
                continue;
            };
            if !matches!(parameter_ref.metadata.merge_type, MergeStrategy::HTP)
                || !matches!(
                    parameter_ref.metadata.attribute,
                    Attribute::Intensity | Attribute::VirtualIntensity
                )
                || !parameter_ref.metadata.default_is_dark()
            {
                continue;
            }
            let Some(fixture_ref) =
                data_provider.try_fixture_ref_for_parameter(&parameter_ref.instance())
            else {
                continue;
            };
            let release_duration = transition
                .as_ref()
                .map(MaterializedTransition::release_duration)
                .unwrap_or_default();
            let entry = release_by_fixture_uid
                .entry(fixture_ref.fixture_uid)
                .or_default();
            *entry = (*entry).max(release_duration);
        }
        release_by_fixture_uid
    }

    /// Returns the longest release duration across this cue's materialized parameters.
    pub(crate) fn max_release_duration(&self) -> Duration {
        self.values
            .absolute
            .iter()
            .chain(self.values.relative.iter())
            .filter_map(|(_, (_, transition))| {
                transition
                    .as_ref()
                    .map(MaterializedTransition::release_duration)
            })
            .max()
            .unwrap_or_default()
    }
}

/// Returns a transition that changes instantly, starting at `start_position`, for a value that
/// was materialized without one but needs release timing.
fn instant_transition(start_position: Duration) -> MaterializedTransition {
    MaterializedTransition::from(MaterializedTransitionDescriptor {
        delay_in: Duration::ZERO,
        fade_in: Duration::ZERO,
        curve_in: FadeCurve::Linear,
        delay_out: Duration::ZERO,
        fade_out: Duration::ZERO,
        curve_out: FadeCurve::Linear,
        start_position,
        release_position: None,
    })
}

/// Returns the parameters that scale `parameter` through a `Multiply` relation on any of its
/// functions, resolved on the parameter's own fixture.
fn multiply_masters<'a>(
    parameter: &'a InstanceRef<Parameter>,
    data_provider: &'a FixtureDataProviderExt,
) -> impl Iterator<Item = ParameterRef> + 'a {
    let fixture_uid = data_provider
        .try_fixture_ref_for_parameter(&parameter.instance())
        .map(|fixture_ref| fixture_ref.fixture_uid);
    parameter
        .metadata
        .functions
        .iter()
        .flat_map(|function| function.relations.iter())
        .filter(|relation| matches!(relation.kind, RelationKind::Multiply))
        .filter_map(move |relation| {
            let master_element = FixtureRef {
                fixture_uid: fixture_uid?,
                index: Some(relation.master.element + 1),
            };
            data_provider
                .try_parameter_for_element_attribute(&master_element, &relation.master.attribute)
                .map(ParameterRef::from)
        })
}
