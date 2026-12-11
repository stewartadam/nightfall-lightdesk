// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! GDTF attribute definitions the editor adds when a channel first uses an attribute.
//!
//! Definitions come from the fixture model's GDTF attribute table, the same one the profile
//! fix-ups read, so a fixture the editor writes carries the units, ranges and colors that an
//! imported fixture would be fixed up to.

use gdtf::fixture_type::FixtureType;
use nightfall_fixture_model::prelude::*;
use quick_xml::escape::escape;

/// Attributes the editor offers when choosing a channel's attribute, in menu order.
const OFFERED: &[&str] = &[
    "Dimmer",
    "Pan",
    "Tilt",
    "ColorAdd_R",
    "ColorAdd_G",
    "ColorAdd_B",
    "ColorAdd_W",
    "ColorAdd_RY",
    "ColorAdd_UV",
    "Color1",
    "CTO",
    "Gobo1",
    "Shutter1",
    "Shutter1Strobe",
    "Iris",
    "Prism1",
    "Frost1",
    "Zoom",
    "Focus1",
    "Control1",
];

/// Lists the offered attributes for clients choosing a channel's attribute, in menu order.
pub(super) fn options() -> Vec<super::commands::DraftAttributeOption> {
    OFFERED
        .iter()
        .filter_map(|name| find(name))
        .map(|attribute| super::commands::DraftAttributeOption {
            name: attribute.name.to_string(),
            pretty: attribute.pretty.to_string(),
            group: attribute.group.to_string(),
        })
        .collect()
}

/// Looks up an attribute in the GDTF attribute table by its exact name.
fn find(name: &str) -> Option<&'static GdtfAttribute> {
    GDTF_ATTRIBUTES
        .iter()
        .find(|attribute| attribute.name == name)
}

/// Physical range a new function for `attribute` covers.
pub(super) fn physical_range(attribute: &str) -> (f64, f64) {
    find(attribute).map_or((0.0, 1.0), |attribute| {
        (
            f64::from(attribute.physical.0),
            f64::from(attribute.physical.1),
        )
    })
}

/// Adds the definition of `attribute`, and its feature group and feature, when the fixture type lacks it.
///
/// Attributes outside the GDTF attribute table are defined as custom attributes under
/// `Control.Control` with no physical unit.
pub(super) fn ensure_attribute(
    fixture_type: &mut FixtureType,
    attribute: &str,
) -> Result<(), String> {
    if attribute.trim().is_empty() {
        return Err("A function needs an attribute".to_string());
    }
    let name = super::edit::gdtf_name(attribute)?;
    let definitions = &mut fixture_type.attribute_definitions;
    if definitions
        .attributes
        .iter()
        .any(|existing| existing.name.as_ref() == Some(&name))
    {
        return Ok(());
    }
    let catalog = find(attribute);
    let (group, feature) =
        catalog.map_or(("Control", "Control"), |entry| (entry.group, entry.feature));
    ensure_feature(fixture_type, group, feature)?;

    let color = catalog
        .and_then(|entry| entry.color)
        .map(|color| format!(r#" Color="{},{},{}""#, color.x, color.y, color.luminance))
        .unwrap_or_default();
    let xml = format!(
        r#"<Attribute Name="{name}" Pretty="{pretty}" Feature="{group}.{feature}" PhysicalUnit="{unit}"{color}/>"#,
        name = escape(attribute),
        pretty = escape(catalog.map_or(attribute, |entry| entry.pretty)),
        unit = catalog.map_or("None", |entry| entry.unit.gdtf_name()),
    );
    let definition = quick_xml::de::from_str(&xml).map_err(|error| error.to_string())?;
    fixture_type
        .attribute_definitions
        .attributes
        .push(definition);
    Ok(())
}

/// Adds a feature group and feature when the fixture type lacks them.
fn ensure_feature(
    fixture_type: &mut FixtureType,
    group: &str,
    feature: &str,
) -> Result<(), String> {
    let group_name = super::edit::gdtf_name(group)?;
    let feature_name = super::edit::gdtf_name(feature)?;
    let groups = &mut fixture_type.attribute_definitions.feature_groups;
    let index = match groups
        .iter()
        .position(|existing| existing.name.as_ref() == Some(&group_name))
    {
        Some(index) => index,
        None => {
            let xml = format!(r#"<FeatureGroup Name="{group}" Pretty="{group}"/>"#);
            groups.push(quick_xml::de::from_str(&xml).map_err(|error| error.to_string())?);
            groups.len() - 1
        }
    };
    let features = &mut groups[index].features;
    if !features
        .iter()
        .any(|existing| existing.name.as_ref() == Some(&feature_name))
    {
        let xml = format!(r#"<Feature Name="{feature}"/>"#);
        features.push(quick_xml::de::from_str(&xml).map_err(|error| error.to_string())?);
    }
    Ok(())
}
