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

impl History {
    /// Stage current engine state without ever writing to an earlier revision.
    pub fn stage_snapshot(
        &mut self,
        snapshot: &ShowfileSnapshot,
        assets: Assets,
    ) -> Result<String, String> {
        validate(snapshot, &assets)?;
        let json = serialize_showfile_snapshot_json(snapshot)?;
        if json.len() as u64 > LIMIT {
            return Err("showfile exceeds 1 GiB".into());
        }
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
        self.stage(
            &gzip.finish().map_err(|e| e.to_string())?,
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
        self.stage_snapshot(&snapshot, manifest.assets)?;
        Ok(snapshot)
    }
}
