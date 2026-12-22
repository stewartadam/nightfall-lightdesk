// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

// SPDX-License-Identifier: MPL-2.0

//! Engine adapter. Only opening and staging editable state depend on the current schema.

use std::io::{Read, Write};

use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
use nightfall_showfile::{
    ShowfileSnapshot, current_showfile_metadata, parse_showfile_snapshot_json,
    serialize_showfile_snapshot_json, validate_showfile_asset_versions,
};

use super::{Assets, History};

const LIMIT: u64 = 1024 * 1024 * 1024;

fn validate(snapshot: &ShowfileSnapshot, assets: &Assets) -> Result<(), String> {
    validate_showfile_asset_versions(snapshot)?;
    for timeline in &snapshot.timelines {
        let path = timeline.audio_path.trim();
        if path.starts_with("timeline-audio/") && !assets.contains_key(path) {
            return Err(format!("missing timeline audio asset {path}"));
        }
    }
    for image in snapshot
        .boards
        .iter()
        .flat_map(|b| &b.elements)
        .filter_map(|e| e.image.as_ref())
    {
        if !assets.contains_key(&format!("board-images/{image}")) {
            return Err(format!("missing board image {image}"));
        }
    }
    Ok(())
}

/// A single save's compressed payload, tied to the immutable state used for asset validation.
pub struct EncodedSnapshot<'a> {
    snapshot: &'a ShowfileSnapshot,
    bytes: Vec<u8>,
}

impl<'a> EncodedSnapshot<'a> {
    /// Encode once before publishing the draft, immutable object and discovery copy.
    pub fn new(snapshot: &'a ShowfileSnapshot) -> Result<Self, String> {
        let json = serialize_showfile_snapshot_json(snapshot)?;
        if json.len() as u64 > LIMIT {
            return Err("showfile exceeds 1 GiB".into());
        }
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
        Ok(Self {
            snapshot,
            bytes: gzip.finish().map_err(|e| e.to_string())?,
        })
    }

    /// Resolve asset references from exactly the state represented by the payload.
    pub fn snapshot(&self) -> &'a ShowfileSnapshot {
        self.snapshot
    }

    /// Borrow the complete gzip stream for a single destination.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl History {
    /// Validate the asset map against the source snapshot before staging its encoded bytes.
    pub fn stage_snapshot(
        &mut self,
        encoded: &EncodedSnapshot<'_>,
        assets: Assets,
    ) -> Result<String, String> {
        let snapshot = encoded.snapshot();
        validate(snapshot, &assets)?;
        self.stage(
            encoded.bytes(),
            snapshot.metadata.showfile_version,
            &snapshot.metadata.nightfall_version,
            assets,
        )
        .map_err(|e| e.to_string())
    }

    /// Read through the same migration path as a standalone show.
    pub fn decode(&self, id: &str) -> Result<(ShowfileSnapshot, super::Manifest), String> {
        let (manifest, bytes) = self.load(id).map_err(|e| e.to_string())?;
        let mut json = String::new();
        MultiGzDecoder::new(&bytes[..])
            .take(LIMIT + 1)
            .read_to_string(&mut json)
            .map_err(|e| e.to_string())?;
        if json.len() as u64 > LIMIT {
            return Err("showfile exceeds 1 GiB".into());
        }
        let snapshot = parse_showfile_snapshot_json(&json, id)?;
        validate(&snapshot, &manifest.assets)?;
        Ok((snapshot, manifest))
    }

    /// A migration error, missing asset or failed validation leaves the draft and head intact.
    pub fn restore(&mut self, id: &str) -> Result<ShowfileSnapshot, String> {
        let (mut snapshot, manifest) = self.decode(id)?;
        snapshot.metadata = current_showfile_metadata();
        self.stage_snapshot(&EncodedSnapshot::new(&snapshot)?, manifest.assets)?;
        Ok(snapshot)
    }
}
