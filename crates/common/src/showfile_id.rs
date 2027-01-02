// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Persistent show identity shared by storage, commands and replication.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use uuid::{Uuid, Variant, Version};

/// A UUIDv4 allocated once for a show. Use the same text in JSON, CBOR and URL paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
#[typeshare::typeshare(serialized_as = "String")]
pub struct ShowfileId(Uuid);

impl ShowfileId {
    /// Give a new or independently imported show its own identity.
    pub fn allocate() -> Self {
        Self(Uuid::new_v4())
    }

    /// Return the hexadecimal digits used to distinguish matching display names.
    pub fn digits(self) -> String {
        self.0.simple().to_string()
    }
}

impl FromStr for ShowfileId {
    type Err = &'static str;

    /// Accept only canonical, hyphenated version-four identifiers.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let id = Uuid::parse_str(text).map_err(|_| "Invalid show ID")?;
        if id.get_version() != Some(Version::Random)
            || id.get_variant() != Variant::RFC4122
            || id.to_string() != text
        {
            return Err("Expected a canonical UUIDv4 show ID");
        }
        Ok(Self(id))
    }
}

impl TryFrom<String> for ShowfileId {
    type Error = &'static str;

    /// Validate IDs received from a client or read from a library.
    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for ShowfileId {
    /// Format the identity for use in a path or wire message.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl From<ShowfileId> for String {
    /// Keep binary protocols consistent with HTTP clients.
    fn from(id: ShowfileId) -> Self {
        id.to_string()
    }
}
