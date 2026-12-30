// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! String keys for attribute maps shared by the desk, showfiles and clients.

use serde::{Deserialize, Deserializer, Serializer};
use serde_with::{DeserializeAs, SerializeAs};

use crate::attributes::Attribute;

/// Escape labels that could be interpreted as a built-in attribute or an escape.
const CUSTOM_PREFIX: &str = "Custom:";

/// Keep fixture-defined keys such as `Pattern` distinct while retaining the
/// existing names of standard attributes. Tagged attribute values are unaffected.
pub struct AttributeAsKey;

/// Field adapter for string-keyed attribute maps with unmodified values.
/// Use with `#[serde(with = "nightfall_dmx::AttributeMapAsStrings")]`.
pub type AttributeMapAsStrings =
    serde_with::As<std::collections::HashMap<AttributeAsKey, serde_with::Same>>;

impl SerializeAs<Attribute> for AttributeAsKey {
    /// Emit ordinary labels verbatim and escape collisions exactly once.
    fn serialize_as<S: Serializer>(value: &Attribute, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Attribute::Custom { label }
                if label.starts_with(CUSTOM_PREFIX) || label.parse::<Attribute>().is_ok() =>
            {
                serializer.collect_str(&format_args!("{CUSTOM_PREFIX}{label}"))
            }
            Attribute::Custom { label } => serializer.serialize_str(label),
            _ => serializer.collect_str(value),
        }
    }
}

impl<'de> DeserializeAs<'de, Attribute> for AttributeAsKey {
    /// Fixture-defined names are open-ended and may be loaded before the patch.
    fn deserialize_as<D: Deserializer<'de>>(deserializer: D) -> Result<Attribute, D::Error> {
        let key = String::deserialize(deserializer)?;
        if let Some(label) = key.strip_prefix(CUSTOM_PREFIX) {
            return Ok(Attribute::Custom {
                label: label.to_owned(),
            });
        }
        match key.parse() {
            Ok(Attribute::Custom { .. }) | Err(_) => Ok(Attribute::Custom { label: key }),
            Ok(standard) => Ok(standard),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde::Serialize;

    use super::*;

    /// Use the same map adapter as programmer instructions and persisted cues.
    #[serde_with::serde_as]
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Values(#[serde_as(as = "HashMap<AttributeAsKey, _>")] HashMap<Attribute, u8>);

    /// Custom names colliding with standard names or the escape prefix must stay distinct.
    #[test]
    fn attribute_keys_preserve_collisions_and_unknown_labels() {
        let mut values = Values(HashMap::from([(Attribute::Intensity, 255)]));
        for (index, name) in [
            "Intensity",
            "intensity",
            "Custom",
            "Custom:Intensity",
            "未知",
        ]
        .iter()
        .enumerate()
        {
            values.0.insert(
                Attribute::Custom {
                    label: name.to_string(),
                },
                index as u8,
            );
        }
        let json = serde_json::to_value(&values).unwrap();
        assert_eq!(json["Intensity"], 255);
        assert_eq!(json["Custom:Intensity"], 0);
        assert_eq!(json["Custom:Custom:Intensity"], 3);
        assert_eq!(serde_json::from_value::<Values>(json).unwrap(), values);
    }
}
