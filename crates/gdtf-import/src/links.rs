// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Links GDTF mode masters and relations to the parameters they name.
//!
//! Both name DMX channels of the mode. A channel declared on a referenced
//! template exists once per reference, so each link resolves to the instance
//! nearest the linking channel (see [`ResolvedMode::linked_channel`]).

use std::collections::HashMap;

use gdtf::dmx_mode::{ChannelFunction, DmxChannel, DmxMode, ModeMaster, Relation};
use nightfall_dmx::prelude::{Attribute, DmxValueResolution};
use nightfall_fixture_model::prelude::*;
use nightfall_fixtures::prelude::*;

use crate::functions::{ordered_functions, scaled};
use crate::resolve::{GdtfDiagnostic, ResolvedMode};

/// Where a resolved channel's parameter lives: `(element index, parameter index)`.
pub(super) type Placement = Option<(usize, usize)>;

/// The mode's relations keyed by the channel and channel function they make follow.
///
/// Keys are addresses in the parsed description, which the conversion borrows unchanged.
type RelationsByFollower<'m> =
    HashMap<(*const DmxChannel, *const ChannelFunction), Vec<&'m Relation>>;

/// Groups the mode's relations by follower, resolving each follower name once.
///
/// Relations whose follower names no channel function are left out; they can't apply to
/// any parameter.
fn relations_by_follower(dmx_mode: &DmxMode) -> RelationsByFollower<'_> {
    let mut by_follower: RelationsByFollower<'_> = HashMap::new();
    for relation in &dmx_mode.relations {
        if let Some((channel, _, function)) = relation.follower(dmx_mode) {
            by_follower
                .entry((std::ptr::from_ref(channel), std::ptr::from_ref(function)))
                .or_default()
                .push(relation);
        }
    }
    by_follower
}

/// What each resolved channel became while building elements.
#[derive(Clone, Copy)]
pub(super) struct LinkTargets<'a> {
    /// Per resolved channel, the parameter it produced.
    pub placements: &'a [Placement],
    /// Per resolved channel demoted for sharing slots, the channel that owns them.
    pub slot_owners: &'a [Option<usize>],
}

/// Fills mode master conditions and relations on every converted parameter's
/// functions, then decides which virtual dimmers respond to masters.
///
/// Links to channels that produced no parameter are dropped with a
/// diagnostic, and links to a channel demoted for sharing another channel's
/// slots resolve to that owner, which is what the fixture receives. A mode
/// master naming a channel function is treated as naming its channel:
/// `ModeFrom`/`ModeTo` are compared with the master channel's DMX value.
pub(super) fn link_functions(
    resolved: &ResolvedMode<'_>,
    dmx_mode: &DmxMode,
    elements: &mut [FixtureElement],
    targets: LinkTargets<'_>,
    diagnostics: &mut Vec<GdtfDiagnostic>,
) {
    let relations = relations_by_follower(dmx_mode);
    for (index, placement) in targets.placements.iter().enumerate() {
        let Some((element, parameter)) = *placement else {
            continue;
        };
        let channel = resolved.channels[index].channel;
        let Some(logical) = channel.logical_channels.first() else {
            continue;
        };
        let resolution = elements[element].parameters[parameter].resolution;
        for (position, function) in ordered_functions(logical, resolution)
            .into_iter()
            .enumerate()
        {
            let mode_master = function.mode_master.as_ref().and_then(|node| {
                let target = match node.mode_master(dmx_mode)? {
                    ModeMaster::DmxChannel(target) | ModeMaster::ChannelFunction(target, ..) => {
                        target
                    }
                };
                let master = link(resolved, elements, targets, index, target);
                if master.is_none() {
                    push_unresolved(diagnostics, node.node.to_string());
                }
                let (master, resolution) = master?;
                Some(ModeMasterCondition {
                    master,
                    dmx_from: scaled(node.from, resolution),
                    dmx_to: scaled(node.to, resolution),
                })
            });
            let followed_by = relations
                .get(&(std::ptr::from_ref(channel), std::ptr::from_ref(function)))
                .map_or(&[][..], Vec::as_slice);
            let linked = function_relations(
                resolved,
                dmx_mode,
                elements,
                targets,
                (index, followed_by),
                diagnostics,
            );
            let target = &mut elements[element].parameters[parameter].functions[position];
            target.mode_master = mode_master;
            target.relations = linked;
        }
    }
    link_nested_dimmers(resolved, elements, targets.placements);
    set_virtual_dimmer_master_response(resolved, elements, targets);
}

/// Makes each physical dimmer follow the nearest physical dimmer on a geometry
/// above it, as a `Multiply` relation, unless the profile already gives it a
/// relation.
///
/// A GDTF attribute acts on its geometry and everything below it, so a master
/// dimmer on a body scales the cells below it even when each cell has a dimmer
/// of its own. Profiles rarely state this as a relation. Both channels are
/// real, so the fixture applies the scaling and only the visualizer simulates it.
fn link_nested_dimmers(
    resolved: &ResolvedMode<'_>,
    elements: &mut [FixtureElement],
    placements: &[Placement],
) {
    let physical_dimmer = |index: usize| {
        placements[index].filter(|(element, parameter)| {
            let parameter = &elements[*element].parameters[*parameter];
            parameter.attribute == Attribute::Intensity && parameter.dmx_slots != DmxSlots::Virtual
        })
    };
    let dimmer_on = |instance: usize| {
        (0..placements.len())
            .filter(|index| resolved.channels[*index].instance == instance)
            .find_map(physical_dimmer)
    };
    let mut links = Vec::new();
    for index in 0..placements.len() {
        let Some((element, parameter)) = physical_dimmer(index) else {
            continue;
        };
        let instance = resolved.channels[index].instance;
        let master = std::iter::successors(resolved.instances[instance].parent, |current| {
            resolved.instances[*current].parent
        })
        .find_map(dimmer_on);
        if let Some((master_element, _)) = master {
            links.push((element, parameter, master_element));
        }
    }
    for (element, parameter, master_element) in links {
        let functions = &mut elements[element].parameters[parameter].functions;
        if functions
            .iter()
            .any(|function| !function.relations.is_empty())
        {
            continue;
        }
        let relation = FunctionRelation {
            master: ElementParameterRef {
                element: master_element as u32,
                attribute: Attribute::Intensity,
            },
            kind: RelationKind::Multiply,
        };
        for function in functions {
            function.relations.push(relation.clone());
        }
    }
}

/// Converts `followed_by`, the relations that make a function of resolved channel `index`
/// follow a master, into fixture relations linked to the master's parameter.
fn function_relations(
    resolved: &ResolvedMode<'_>,
    dmx_mode: &DmxMode,
    elements: &[FixtureElement],
    targets: LinkTargets<'_>,
    (index, followed_by): (usize, &[&Relation]),
    diagnostics: &mut Vec<GdtfDiagnostic>,
) -> Vec<FunctionRelation> {
    followed_by
        .iter()
        .filter_map(|relation| {
            let master = relation
                .master(dmx_mode)
                .and_then(|target| link(resolved, elements, targets, index, target));
            if master.is_none() {
                push_unresolved(diagnostics, relation.master.to_string());
            }
            Some(FunctionRelation {
                master: master?.0,
                kind: match relation.type_ {
                    gdtf::dmx_mode::RelationType::Multiply => RelationKind::Multiply,
                    gdtf::dmx_mode::RelationType::Override => RelationKind::Override,
                },
            })
        })
        .collect()
}

/// Resolves a link from channel `from` to `target`'s parameter and its resolution.
fn link(
    resolved: &ResolvedMode<'_>,
    elements: &[FixtureElement],
    targets: LinkTargets<'_>,
    from: usize,
    target: &DmxChannel,
) -> Option<(ElementParameterRef, DmxValueResolution)> {
    let linked = resolved.linked_channel(from, target)?;
    let owner = targets.slot_owners[linked].unwrap_or(linked);
    let (element, parameter) = targets.placements[owner]?;
    let parameter = &elements[element].parameters[parameter];
    Some((
        ElementParameterRef {
            element: element as u32,
            attribute: parameter.attribute.clone(),
        },
        parameter.resolution,
    ))
}

/// Stops virtual dimmers from responding to intensity masters where another
/// dimmer on the same light path already does, so masters scale each path
/// once.
///
/// A virtual dimmer that follows another dimmer receives the master through
/// it. A virtual dimmer at the root of a chain gives up its master response
/// only when it masters channels and a physical dimmer covers all of them: each
/// follower controls the physical dimmer's geometry or one below it, whose
/// output the master already scales through that dimmer. A virtual copy of
/// a physical dimmer, demoted for sharing its slots, mirrors that dimmer and
/// gives up its response too. Other virtual dimmers, including root dimmers
/// driving a separate light path or mastering nothing, keep responding.
fn set_virtual_dimmer_master_response(
    resolved: &ResolvedMode<'_>,
    elements: &mut [FixtureElement],
    targets: LinkTargets<'_>,
) {
    let LinkTargets {
        placements,
        slot_owners,
    } = targets;
    let parameter_of = |index: usize| {
        placements[index].map(|(element, parameter)| &elements[element].parameters[parameter])
    };
    let is_dimmer = |parameter: &ParameterMetadata, is_virtual: bool| {
        parameter.attribute == Attribute::Intensity
            && (parameter.dmx_slots == DmxSlots::Virtual) == is_virtual
    };
    let physical_dimmers: Vec<usize> = (0..placements.len())
        .filter(|index| parameter_of(*index).is_some_and(|parameter| is_dimmer(parameter, false)))
        .map(|index| resolved.channels[index].instance)
        .collect();
    let covered = |index: usize| {
        let instance = resolved.channels[index].instance;
        physical_dimmers
            .iter()
            .any(|dimmer| is_within(resolved, instance, *dimmer))
    };
    let mut silenced = Vec::new();
    for (index, placement) in placements.iter().enumerate() {
        let Some((element, position)) = *placement else {
            continue;
        };
        let dimmer = &elements[element].parameters[position];
        if !is_dimmer(dimmer, true) {
            continue;
        }
        let mirrors_physical_dimmer = slot_owners[index]
            .and_then(parameter_of)
            .is_some_and(|owner| is_dimmer(owner, false));
        let follows = dimmer
            .functions
            .iter()
            .any(|function| !function.relations.is_empty());
        let reference = ElementParameterRef {
            element: element as u32,
            attribute: dimmer.attribute.clone(),
        };
        let followers: Vec<usize> = (0..placements.len())
            .filter(|follower| {
                parameter_of(*follower).is_some_and(|parameter| {
                    parameter
                        .functions
                        .iter()
                        .flat_map(|function| &function.relations)
                        .any(|relation| relation.master == reference)
                })
            })
            .collect();
        let path_is_covered = !physical_dimmers.is_empty()
            && !followers.is_empty()
            && followers.into_iter().all(covered);
        if follows || mirrors_physical_dimmer || path_is_covered {
            silenced.push((element, position));
        }
    }
    for (element, position) in silenced {
        elements[element].parameters[position].scaled_by_intensity_masters = false;
    }
}

/// Returns true when geometry instance `instance` is `ancestor` or lies below it.
fn is_within(resolved: &ResolvedMode<'_>, instance: usize, ancestor: usize) -> bool {
    std::iter::successors(Some(instance), |current| {
        resolved.instances[*current].parent
    })
    .any(|current| current == ancestor)
}

/// Records an unresolved link once.
fn push_unresolved(diagnostics: &mut Vec<GdtfDiagnostic>, link: String) {
    let diagnostic = GdtfDiagnostic::UnresolvedLink { link };
    if !diagnostics.contains(&diagnostic) {
        diagnostics.push(diagnostic);
    }
}
