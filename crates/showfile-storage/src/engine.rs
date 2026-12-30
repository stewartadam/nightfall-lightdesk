// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Engine adapter. Only opening and saving editable state depend on the current schema.

use std::io::{self, Read, Write};

use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
use nightfall_showfile::{
    ShowfileSnapshot, parse_showfile_snapshot_json, serialize_showfile_snapshot_json,
    validate_showfile_asset_versions,
};

use super::{Assets, BasedOn, Manifest, NewRevision, ShowStorage, ShowStorageWriter};

/// Largest snapshot accepted before compression, matching the standalone showfile limit.
const LIMIT: u64 = 1024 * 1024 * 1024;

/// List the timeline audio and board images that a show refers to but `assets` lacks.
///
/// A show can lose assets before it reaches the show's storage, for example when it comes from an export
/// without assets. Callers report these instead of refusing to save.
pub fn missing_assets(snapshot: &ShowfileSnapshot, assets: &Assets) -> Vec<String> {
    let audio = snapshot
        .timelines
        .iter()
        .map(|timeline| timeline.audio_path.trim())
        .filter(|path| path.starts_with("timeline-audio/"))
        .map(str::to_owned);
    let images = snapshot
        .boards
        .iter()
        .flat_map(|board| &board.elements)
        .filter_map(|element| element.image.as_ref())
        .map(|image| format!("board-images/{image}"));
    audio
        .chain(images)
        .filter(|name| !assets.contains_key(name))
        .collect()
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

impl ShowStorageWriter {
    /// Save an encoded snapshot together with the assets it uses, and return the revision's ID.
    ///
    /// The save is parsed back from disk before it is published, and earlier saves beyond
    /// `retention` expire only after that.
    pub fn publish_snapshot(
        &mut self,
        encoded: &EncodedSnapshot<'_>,
        state_hash: &str,
        assets: Assets,
        based_on: Option<BasedOn>,
        retention: u32,
    ) -> Result<String, String> {
        let snapshot = encoded.snapshot();
        validate_showfile_asset_versions(snapshot)?;
        self.publish(
            NewRevision {
                snapshot: encoded.bytes(),
                showfile_version: snapshot.metadata.showfile_version,
                nightfall_version: &snapshot.metadata.nightfall_version,
                state_hash,
                assets,
                saved_at_ms: None,
                based_on,
            },
            retention,
            |bytes| {
                parse(bytes, "the new save")
                    .map(drop)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
            },
        )
        .map_err(|e| e.to_string())
    }
}

/// Decompress and parse a stored snapshot, migrating it the same way as a standalone show.
fn parse(bytes: &[u8], source: &str) -> Result<ShowfileSnapshot, String> {
    let mut json = String::new();
    MultiGzDecoder::new(bytes)
        .take(LIMIT + 1)
        .read_to_string(&mut json)
        .map_err(|e| e.to_string())?;
    if json.len() as u64 > LIMIT {
        return Err("showfile exceeds 1 GiB".into());
    }
    let snapshot = parse_showfile_snapshot_json(&json, source)?;
    validate_showfile_asset_versions(&snapshot)?;
    Ok(snapshot)
}

impl ShowStorage {
    /// Parse and migrate a revision the same way as a standalone show. Its assets are not checked.
    pub fn decode(&self, id: &str) -> Result<(ShowfileSnapshot, Manifest), String> {
        let manifest = self.manifest(id).map_err(|e| e.to_string())?.clone();
        let bytes = self.snapshot(id).map_err(|e| e.to_string())?;
        Ok((parse(&bytes, id)?, manifest))
    }
}
