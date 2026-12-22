// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

// SPDX-License-Identifier: MPL-2.0

//! The saved show owns immutable assets. The editable directory is a disposable
//! checkout so imports, undo and external media consumers retain normal paths.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use nightfall::draft_assets::{self, Bindings};
use nightfall_showfile_history::{Assets, EncodedSnapshot, History, Manifest, fingerprint};

use super::{ShowfileSnapshot, paths::*, storage::write_encoded_snapshot_to_dir};

pub(super) fn managed(path: &Path) -> bool {
    path.join("history.json").symlink_metadata().is_ok()
        || (path.join("revisions").is_dir() && path.join("snapshots").is_dir())
}

fn files(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_dir() {
            files(root, &path, out)?;
            continue;
        }
        if !kind.is_file() {
            return Err(format!("Unsupported show asset {}", path.display()));
        }
        let name = path
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .ok_or("Invalid show asset name")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        if !matches!(
            name.as_str(),
            draft_assets::FILE
                | SHOWFILE_MANIFEST_FILENAME
                | SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME
                | SHOWFILE_SNAPSHOT_FILENAME
                | LEGACY_SHOWFILE_DRAFT_METADATA_FILENAME
        ) {
            out.push(name);
        }
    }
    Ok(())
}

fn referenced(snapshot: &ShowfileSnapshot, name: &str) -> bool {
    if name.starts_with("timeline-audio/")
        && super::assets::is_showfile_timeline_audio_file(Path::new(name))
    {
        return snapshot
            .timelines
            .iter()
            .any(|t| t.audio_path.trim() == name);
    }
    if let Some(image) = name.strip_prefix("board-images/")
        && nightfall::prelude::is_board_image_id(image)
    {
        return snapshot
            .boards
            .iter()
            .flat_map(|b| &b.elements)
            .any(|e| e.image.as_deref() == Some(image));
    }
    #[cfg(feature = "object-library")]
    if name.starts_with("scene-objects/") && name.ends_with(".robj") {
        use nightfall_object_library::showfile::{imported_model_bundle, scene_object_model_path};
        let root = Path::new("");
        return snapshot
            .scene_objects
            .iter()
            .filter_map(scene_object_model_path)
            .filter_map(|token| imported_model_bundle(token, root, root))
            .any(|bundle| bundle.source == Path::new(name));
    }
    true
}

/// Publish the revision with its referenced assets before refreshing the discovery copy.
pub(super) fn save(
    root: &Path,
    draft: &Path,
    encoded: &EncodedSnapshot<'_>,
    hash: u64,
    retention: u32,
) -> Result<(), String> {
    let snapshot = encoded.snapshot();
    let mut history = if managed(root) {
        History::open(root)
    } else {
        History::create(root)
    }
    .map_err(|e| format!("Cannot open show history: {e}"))?;
    let mut names = vec![];
    files(draft, draft, &mut names)?;
    let bindings = draft_assets::bindings(draft).map_err(|e| e.to_string())?;
    let mut assets: Assets = bindings
        .iter()
        .filter(|(name, _)| referenced(snapshot, name))
        .map(|(n, id)| (n.clone(), id.clone()))
        .collect();
    for name in names.into_iter().filter(|name| referenced(snapshot, name)) {
        let id = history
            .intern_file(&draft.join(&name))
            .map_err(|e| format!("Cannot store {name}: {e}"))?;
        assets.insert(name, id);
    }
    #[cfg(feature = "object-library")]
    {
        use nightfall_object_library::showfile::{imported_model_bundle, scene_object_model_path};
        for token in snapshot
            .scene_objects
            .iter()
            .filter_map(scene_object_model_path)
        {
            if let Some(bundle) = imported_model_bundle(token, draft, draft)
                && !bundle.source.is_file()
                && !bundle
                    .source
                    .strip_prefix(draft)
                    .ok()
                    .and_then(Path::to_str)
                    .is_some_and(|name| assets.contains_key(name))
            {
                return Err(format!("Missing model bundle {}", bundle.source.display()));
            }
        }
    }
    history.stage_snapshot(encoded, assets)?;
    history.save(retention).map_err(|e| e.to_string())?;
    // The top-level snapshot is a discovery and interchange cache. Revisions
    // and their media become visible together via history.json.
    if let Err(error) = write_encoded_snapshot_to_dir(encoded, root, hash, None) {
        if !root.join(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME).is_file() {
            return Err(error);
        }
        tracing::warn!("Revision committed but discovery cache needs repair: {error}");
    }
    if let Err(error) = history.collect(bindings.into_values().collect()) {
        tracing::warn!("Retained unused show assets: {error}");
    }
    Ok(())
}

pub(super) fn selected(path: &Path) -> Result<Option<(History, String)>, String> {
    let (root, id) = if managed(path) {
        (path, None)
    } else if let Some(parent) = path.parent().filter(|p| p.ends_with("revisions"))
        && let Some(root) = parent.parent().filter(|p| managed(p))
    {
        (root, path.file_name().and_then(|n| n.to_str()))
    } else {
        return Ok(None);
    };
    let history = History::open(root).map_err(|e| e.to_string())?;
    let id = id
        .map(str::to_owned)
        .or_else(|| history.saved().last().cloned())
        .ok_or("Missing saved revision")?;
    if !history.saved().contains(&id) {
        return Err("Revision is no longer available".into());
    }
    Ok(Some((history, id)))
}

/// Write a new private map atomically, before dropping any local media.
fn write_map(root: &Path, map: &Bindings) -> io::Result<()> {
    let tmp = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(tmp.as_file(), map)?;
    tmp.into_temp_path()
        .persist(root.join(draft_assets::FILE))
        .map_err(|e| e.error)
}

/// A validated revision needs physical files only for directory-scanned packages.
pub(super) fn checkout(history: &History, manifest: &Manifest, temp: &Path) -> io::Result<()> {
    fs::create_dir(temp)?;
    let mut map = Bindings::new();
    for (name, id) in &manifest.assets {
        if draft_assets::media(name) {
            map.insert(name.clone(), id.clone());
            continue;
        }
        let path = temp.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        if fingerprint(history.asset(id)?, fs::File::create_new(path)?)? != *id {
            return Err(io::Error::other("Asset checksum mismatch"));
        }
    }
    write_map(temp, &map)
}

/// Convert imported files to references only after the final saved directory exists.
pub(super) fn bind_saved(root: &Path, draft: &Path) -> io::Result<()> {
    let history = History::open(root)?;
    let manifest = history.manifest(
        history
            .saved()
            .last()
            .ok_or_else(|| io::Error::other("Missing saved revision"))?,
    )?;
    let mut map = draft_assets::bindings(draft)?;
    let mut remove = vec![];
    for (name, id) in manifest.assets {
        if draft_assets::media(&name) {
            let local = draft.join(&name);
            if local.try_exists()? {
                remove.push(local);
            }
            map.insert(name, id);
        }
    }
    write_map(draft, &map)?;
    for local in remove {
        fs::remove_file(local)?
    }
    Ok(())
}

/// Saving under a different name and exporting must be independent of the original.
pub(super) fn materialize(source: &Path, dest: &Path) -> Result<(), String> {
    let expand = || -> io::Result<()> {
        for (name, id) in draft_assets::bindings(source)? {
            let target = dest.join(&name);
            if target.try_exists()? {
                continue;
            }
            let (_, path) = draft_assets::resolve(source, &name)?;
            fs::create_dir_all(target.parent().unwrap())?;
            if fingerprint(fs::File::open(path)?, fs::File::create_new(target)?)? != id {
                return Err(io::Error::other("Invalid source media"));
            }
        }
        let private = dest.join(draft_assets::FILE);
        if private.try_exists()? {
            fs::remove_file(private)?
        }
        Ok(())
    };
    expand().map_err(|e| e.to_string())
}

/// Keep the existing timestamped revision selection contract. The sequence
/// disambiguates saves in the same second, including after the show is moved.
pub(super) fn revisions(root: &Path) -> Result<Vec<(String, PathBuf, u64)>, String> {
    if !managed(root) {
        return Ok(vec![]);
    }
    let name = showfile_name_from_dir(root)?;
    let h = History::open(root).map_err(|e| e.to_string())?;
    h.saved()
        .iter()
        .rev()
        .skip(1)
        .map(|id| {
            let m = h.manifest(id).map_err(|e| e.to_string())?;
            let time = jiff::Timestamp::from_millisecond(
                m.timestamp_ms
                    .try_into()
                    .map_err(|_| "Invalid revision time")?,
            )
            .map_err(|e| e.to_string())?
            .strftime("%Y%m%d-%H%M%S");
            Ok((
                format!("{name}-{time}-{}.nightfall-show", m.sequence),
                root.join("revisions").join(id),
                m.timestamp_ms,
            ))
        })
        .collect()
}
