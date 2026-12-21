// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Profile-level model of fixture parameters and how a fixture interprets them.
//!
//! This crate has no ECS or engine dependencies so the console and the web
//! visualizer (through WebAssembly) share one implementation of parameter
//! value mappings, mode masters, relations and DMX profiles.

pub mod asset;
pub mod evaluation;
pub mod gdtf_attributes;
pub mod parameter;
pub mod profile_fixups;

/// Prelude for ergonomic imports.
pub mod prelude {
    pub use crate::asset::{fixture_asset_etag, fixture_name_key};
    pub use crate::evaluation::{
        ChannelReading, FixtureEvaluator, FixtureModel, MAX_RELATION_DEPTH, RelationScope,
    };
    pub use crate::gdtf_attributes::{
        GDTF_ATTRIBUTES, GdtfAttribute, gdtf_attribute, gdtf_attribute_name,
    };
    pub use crate::parameter::{
        CieColor, DmxSlots, ElementParameterRef, FunctionRelation, MergeStrategy,
        ModeMasterCondition, OpticalFunction, OpticalFunctionKind, ParameterFunction,
        ParameterFunctionSet, ParameterMetadata, PhysicalUnit, PrismFacet, ProfilePoint,
        RelationKind, WheelFamily, evaluate_profile,
    };
    pub use crate::profile_fixups::{
        fix_up_element, fix_up_saved_element, unauthored_physical_range,
    };
}
