// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::{
    hash::{Hash, Hasher},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
use nightfall_showfile::{parse_showfile_snapshot_json, serialize_showfile_snapshot_json};

use super::{
    ShowfileMetadata, ShowfileSnapshot,
    manifest::write_showfile_manifest_to_dir,
    paths::{
        SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME, SHOWFILE_SNAPSHOT_FILENAME, showfile_path,
        showfile_snapshot_path_from_path,
    },
};

/// Maximum decoded JSON size for one snapshot, shared by plain files and all gzip members.
const MAX_SHOWFILE_JSON_BYTES: u64 = 1024 * 1024 * 1024;

/// Describe oversized snapshots in user-facing units for load, import, and save errors.
fn showfile_size_limit_error(filename: &str, max_bytes: u64) -> String {
    let limit = if max_bytes == MAX_SHOWFILE_JSON_BYTES {
        "1 GiB".to_string()
    } else {
        format!("{max_bytes} bytes")
    };
    format!("Showfile {filename} is too large. The maximum uncompressed snapshot size is {limit}.")
}

/// Replace a show-data directory with a prepared temporary directory.
pub(super) fn replace_showfile_dir_with_temp(
    temp_dir: &Path,
    destination_dir: &Path,
) -> Result<(), String> {
    let parent = destination_dir
        .parent()
        .ok_or("Missing show directory parent")?;
    let previous = temporary_showfile_dir(parent, "previous");
    let existing = destination_dir.try_exists().map_err(|e| e.to_string())?;
    if existing {
        std::fs::rename(destination_dir, &previous)
            .map_err(|e| format!("Could not preserve {}: {e}", destination_dir.display()))?;
    }
    if let Err(error) = std::fs::rename(temp_dir, destination_dir) {
        if existing && let Err(rollback) = std::fs::rename(&previous, destination_dir) {
            return Err(format!(
                "Install failed: {error}. Rollback failed: {rollback}. Previous show retained at {}",
                previous.display()
            ));
        }
        return Err(format!(
            "Could not install {}: {error}",
            destination_dir.display()
        ));
    }
    if existing && let Err(error) = std::fs::remove_dir_all(&previous) {
        tracing::warn!(
            "Unable to remove old show directory {}: {error}",
            previous.display()
        );
    }
    Ok(())
}

/// Build a unique temporary directory path beside a show-data directory.
pub(super) fn temporary_showfile_dir(parent: &Path, folder_name: &str) -> PathBuf {
    parent.join(format!(
        ".{folder_name}.tmp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ))
}

/// Write a gzip snapshot and its matching discovery sidecar into a show-data directory.
pub(super) fn write_showfile_snapshot_with_manifest_to_dir(
    showfile_snapshot: &ShowfileSnapshot,
    show_data_dir: &Path,
    state_hash: u64,
    based_on_state_hash: Option<u64>,
) -> Result<(), String> {
    write_snapshot_to_dir(
        showfile_snapshot,
        show_data_dir,
        state_hash,
        based_on_state_hash,
        true,
    )
}

/// Write plain JSON for interchange and archives that provide their own compression.
pub(super) fn write_showfile_json_with_manifest_to_dir(
    snapshot: &ShowfileSnapshot,
    directory: &Path,
    state_hash: u64,
) -> Result<(), String> {
    write_snapshot_to_dir(snapshot, directory, state_hash, None, false)
}

/// Publish the exact gzip bytes used by the selected revision, with per-destination metadata.
pub(super) fn write_encoded_snapshot_to_dir(
    encoded: &nightfall_showfile_history::EncodedSnapshot<'_>,
    show_data_dir: &Path,
    state_hash: u64,
    based_on_state_hash: Option<u64>,
) -> Result<(), String> {
    publish_snapshot(
        show_data_dir,
        state_hash,
        based_on_state_hash,
        true,
        |file| file.write_all(encoded.bytes()),
    )
}

/// Stream single-use drafts and exports directly to the temporary file.
fn write_snapshot_to_dir(
    showfile_snapshot: &ShowfileSnapshot,
    show_data_dir: &Path,
    state_hash: u64,
    based_on_state_hash: Option<u64>,
    compressed: bool,
) -> Result<(), String> {
    let json = serialize_showfile_snapshot_json(showfile_snapshot)?;
    if json.len() as u64 > MAX_SHOWFILE_JSON_BYTES {
        let filename = if compressed {
            SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME
        } else {
            SHOWFILE_SNAPSHOT_FILENAME
        };
        return Err(showfile_size_limit_error(
            &show_data_dir.join(filename).display().to_string(),
            MAX_SHOWFILE_JSON_BYTES,
        ));
    }
    publish_snapshot(
        show_data_dir,
        state_hash,
        based_on_state_hash,
        compressed,
        |file| {
            if compressed {
                let mut encoder = GzEncoder::new(file, Compression::default());
                encoder.write_all(json.as_bytes())?;
                encoder.finish()?;
                Ok(())
            } else {
                file.write_all(json.as_bytes())
            }
        },
    )
}

/// Close the writer before rename, then retire the alternate encoding and publish the sidecar.
fn publish_snapshot(
    show_data_dir: &Path,
    state_hash: u64,
    based_on_state_hash: Option<u64>,
    compressed: bool,
    write_payload: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> Result<(), String> {
    std::fs::create_dir_all(show_data_dir).map_err(|error| {
        format!(
            "failed to create showfile directory {}: {}",
            show_data_dir.display(),
            error
        )
    })?;
    let (filename, alternate) = if compressed {
        (
            SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME,
            SHOWFILE_SNAPSHOT_FILENAME,
        )
    } else {
        (
            SHOWFILE_SNAPSHOT_FILENAME,
            SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME,
        )
    };
    let path = show_data_dir.join(filename);
    let write = || -> Result<(), std::io::Error> {
        let mut temporary = tempfile::NamedTempFile::new_in(show_data_dir)?;
        write_payload(temporary.as_file_mut())?;
        temporary
            .into_temp_path()
            .persist(&path)
            .map_err(|error| error.error)?;
        match std::fs::remove_file(show_data_dir.join(alternate)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    };
    write().map_err(|error| format!("failed to write showfile {}: {error}", path.display()))?;
    write_showfile_manifest_to_dir(show_data_dir, state_hash, based_on_state_hash)
}

/// Best-effort repair a sidecar for a selected snapshot already parsed from disk.
pub(super) fn repair_showfile_manifest_for_existing_snapshot_to_dir(
    show_data_dir: &Path,
    state_hash: u64,
    based_on_state_hash: Option<u64>,
) {
    if let Err(error) = write_showfile_manifest_for_existing_snapshot_to_dir(
        show_data_dir,
        state_hash,
        based_on_state_hash,
    ) {
        tracing::warn!(
            show_data_dir = %show_data_dir.display(),
            "Failed to repair rebuildable showfile manifest: {error}"
        );
    }
}

/// Write a sidecar for a selected snapshot that has already been parsed from disk.
fn write_showfile_manifest_for_existing_snapshot_to_dir(
    show_data_dir: &Path,
    state_hash: u64,
    based_on_state_hash: Option<u64>,
) -> Result<(), String> {
    write_showfile_manifest_to_dir(show_data_dir, state_hash, based_on_state_hash)
}

/// Read and deserialize a canonical or named showfile JSON from disk.
pub(super) fn read_showfile_snapshot(name: Option<&str>) -> Result<ShowfileSnapshot, String> {
    let path = showfile_path(name)?;
    read_showfile_snapshot_from_path(&path)
}

/// Read and deserialize a showfile snapshot from an explicit path.
pub(crate) fn read_showfile_snapshot_from_path(path: &Path) -> Result<ShowfileSnapshot, String> {
    // Never combine a stale discovery snapshot with a newer set of media.
    let root = if path.is_file() && path.ends_with(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME) {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    if let Some((history, id)) = super::history::selected(root)? {
        return history.decode(&id).map(|(snapshot, _)| snapshot);
    }
    let path = showfile_snapshot_path_from_path(path);
    let filename = path.display().to_string();
    tracing::debug!("Loading showfile: {}", filename);
    let json = read_showfile_json_from_path(&path)?;
    parse_showfile_snapshot_json(&json, &filename)
}

/// Decode bounded gzip or plain JSON, validating the complete stream and checksum when within the limit.
pub(super) fn read_showfile_json_from_path(path: &Path) -> Result<String, String> {
    let path = showfile_snapshot_path_from_path(path);
    let filename = path.display().to_string();
    let file = std::fs::File::open(&path)
        .map_err(|error| format!("failed to open showfile {}: {}", filename, error))?;
    let reader: Box<dyn Read> = if path.extension().is_some_and(|extension| extension == "gz") {
        Box::new(MultiGzDecoder::new(file))
    } else {
        Box::new(file)
    };
    read_showfile_json_with_limit(reader, &filename, MAX_SHOWFILE_JSON_BYTES)
}

/// Read at most one byte beyond the decoded limit to distinguish an exact fit from oversized input.
fn read_showfile_json_with_limit(
    mut reader: impl Read,
    filename: &str,
    max_bytes: u64,
) -> Result<String, String> {
    let mut json = Vec::new();
    reader
        .by_ref()
        .take(max_bytes)
        .read_to_end(&mut json)
        .map_err(|error| format!("failed to read showfile {filename}: {error}"))?;
    // Probe separately so a single oversized byte cannot double the JSON buffer's capacity.
    loop {
        match reader.read(&mut [0]) {
            Ok(0) => break,
            Ok(_) => return Err(showfile_size_limit_error(filename, max_bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(format!("failed to read showfile {filename}: {error}")),
        }
    }
    String::from_utf8(json).map_err(|error| format!("failed to read showfile {filename}: {error}"))
}

/// Hash a showfile snapshot after replacing volatile save metadata with a stable baseline.
///
/// The hash covers a canonical JSON form with every object's keys sorted, so two snapshots of
/// identical state hash the same even when a persisted `HashMap` iterates in a different order.
pub(super) fn hash_showfile_snapshot_with_metadata(
    snapshot: &ShowfileSnapshot,
    metadata: &ShowfileMetadata,
) -> Result<u64, String> {
    let to_value = |value: Result<serde_json::Value, serde_json::Error>| {
        value.map_err(|error| format!("failed to serialize showfile json: {error}"))
    };
    let mut value = to_value(serde_json::to_value(snapshot))?;
    let serde_json::Value::Object(fields) = &mut value else {
        return Err("failed to serialize showfile json: snapshot is not an object".to_string());
    };
    fields.insert(
        "metadata".to_string(),
        to_value(serde_json::to_value(metadata))?,
    );
    value.sort_all_objects();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.to_string().hash(&mut hasher);
    Ok(hasher.finish())
}

/// Hashes a live show's contents for backups, ignoring its metadata, which records when and by
/// which build the snapshot was taken rather than what the show holds.
///
/// The tempo, bar length, master levels and global variables are left out too: they change while
/// the show runs, such as variables driven by a playing timeline's parameter lanes, and the
/// backup follows them through live state checkpoints instead of reloading the whole show.
/// Launch quantize stays in, since only a reload carries it to the backup.
pub(crate) fn live_showfile_revision(mut snapshot: ShowfileSnapshot) -> Result<u64, String> {
    snapshot.variables.clear();
    snapshot.tempo.bpm = 0.0;
    snapshot.tempo.beats_per_bar = 0;
    for master in &mut snapshot.masters {
        master.level_percent = 0.0;
    }
    hash_showfile_snapshot_with_metadata(&snapshot, &ShowfileMetadata::default())
}

#[cfg(test)]
mod tests {
    use super::super::{
        listing::list_available_showfiles_in_root,
        manifest::read_current_showfile_manifest_from_dir,
    };
    use super::*;

    /// A live tempo move or a variable a timeline lane drives leaves the backup revision alone,
    /// while a launch quantize change, which only a reload carries to the backup, changes it.
    #[test]
    fn live_revision_ignores_tempo_but_not_launch_quantize() {
        let show = ShowfileSnapshot::default();
        let base = live_showfile_revision(show.clone()).unwrap();

        let mut automated = show.clone();
        automated.variables.insert(
            "intensity".into(),
            nightfall::variables::VariableValue::Float(0.5),
        );
        assert_eq!(live_showfile_revision(automated).unwrap(), base);

        let mut faster = show.clone();
        faster.tempo.bpm = 140.0;
        faster.tempo.beats_per_bar = 3;
        assert_eq!(live_showfile_revision(faster).unwrap(), base);

        let mut quantized = show;
        quantized.tempo.launch_quantize = nightfall_tempo::LaunchQuantize::Bar;
        assert_ne!(live_showfile_revision(quantized).unwrap(), base);
    }

    /// Encode one gzip member for boundary and concatenated-stream regression cases.
    fn gzip_member(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    /// Plain and compressed JSON accept exact limits and reject a one-byte overflow before parsing.
    #[test]
    fn snapshot_decoding_enforces_decoded_byte_limit() {
        let json = "\"ééé\"";
        for compressed in [false, true] {
            for limit in [json.len() as u64, json.len() as u64 - 1] {
                let encoded = gzip_member(json.as_bytes());
                let reader: Box<dyn Read> = if compressed {
                    Box::new(MultiGzDecoder::new(encoded.as_slice()))
                } else {
                    Box::new(json.as_bytes())
                };
                let result = read_showfile_json_with_limit(reader, "boundary.json", limit);
                if limit == json.len() as u64 {
                    assert_eq!(result.unwrap(), json);
                } else {
                    let error = result.unwrap_err();
                    assert!(error.contains("boundary.json"), "{error}");
                    assert!(
                        error.contains("maximum uncompressed snapshot size is 7 bytes"),
                        "{error}"
                    );
                }
            }
        }
    }

    /// Oversized streams stop reading after the sentinel byte rather than allocating for the full input.
    #[test]
    fn oversized_snapshot_reads_only_limit_plus_one_bytes() {
        let mut input = std::io::Cursor::new(vec![b' '; 4096]);
        let error = read_showfile_json_with_limit(&mut input, "large.json", 64).unwrap_err();
        assert!(
            error.contains("maximum uncompressed snapshot size is 64 bytes"),
            "{error}"
        );
        assert_eq!(input.position(), 65);
    }

    /// Concatenated gzip members share one decoded limit instead of receiving independent budgets.
    #[test]
    fn gzip_members_share_snapshot_size_limit() {
        let member = gzip_member(&[b' '; 40]);
        let encoded = [member.as_slice(), member.as_slice()].concat();
        let decoder = MultiGzDecoder::new(encoded.as_slice());
        let error = read_showfile_json_with_limit(decoder, "members.json.gz", 64).unwrap_err();
        assert!(
            error.contains("maximum uncompressed snapshot size is 64 bytes"),
            "{error}"
        );
        let decoder = MultiGzDecoder::new(encoded.as_slice());
        assert_eq!(
            read_showfile_json_with_limit(decoder, "members.json.gz", 80).unwrap(),
            " ".repeat(80)
        );
    }

    /// Reaching the exact decoded limit still rejects corrupt checksums and truncated footers.
    #[test]
    fn exact_limit_gzip_still_validates_checksum() {
        let json = b"{}";
        let encoded = gzip_member(json);
        let mut bad_checksum = encoded.clone();
        let checksum_offset = bad_checksum.len() - 8;
        bad_checksum[checksum_offset] ^= 1;
        for damaged in [bad_checksum, encoded[..encoded.len() - 4].to_vec()] {
            let decoder = MultiGzDecoder::new(damaged.as_slice());
            let error = read_showfile_json_with_limit(decoder, "corrupt.json.gz", 2).unwrap_err();
            assert!(
                error.contains("failed to read showfile corrupt.json.gz"),
                "{error}"
            );
        }
    }

    /// Production errors identify the offending snapshot and explain the user-facing 1 GiB cap.
    #[test]
    fn snapshot_size_error_explains_one_gib_limit() {
        assert_eq!(MAX_SHOWFILE_JSON_BYTES, 1_073_741_824);
        assert_eq!(
            showfile_size_limit_error("tour/showfile.json.gz", MAX_SHOWFILE_JSON_BYTES),
            "Showfile tour/showfile.json.gz is too large. The maximum uncompressed snapshot size is 1 GiB."
        );
    }

    /// Snapshots that differ only in JSON object key order hash the same, so a saved show whose
    /// maps iterate in a different order on the next autosave still reads as clean.
    #[test]
    fn snapshot_hash_ignores_object_key_order() {
        let metadata = nightfall_showfile::current_showfile_metadata();
        let snapshot_with_audio_settings = |pairs: &[(&str, &str)]| {
            let mut fields = serde_json::Map::new();
            for (key, value) in pairs {
                fields.insert(key.to_string(), serde_json::json!(value));
            }
            let mut snapshot = ShowfileSnapshot {
                metadata: metadata.clone(),
                ..Default::default()
            };
            snapshot
                .settings
                .insert("audio".to_string(), serde_json::Value::Object(fields));
            snapshot
        };
        let forward = snapshot_with_audio_settings(&[("input", "mic"), ("output", "speakers")]);
        let reverse = snapshot_with_audio_settings(&[("output", "speakers"), ("input", "mic")]);
        assert_ne!(
            serialize_showfile_snapshot_json(&forward).unwrap(),
            serialize_showfile_snapshot_json(&reverse).unwrap(),
            "fixture must exercise differing key order"
        );
        assert_eq!(
            hash_showfile_snapshot_with_metadata(&forward, &metadata).unwrap(),
            hash_showfile_snapshot_with_metadata(&reverse, &metadata).unwrap()
        );
        let changed = snapshot_with_audio_settings(&[("input", "line"), ("output", "speakers")]);
        assert_ne!(
            hash_showfile_snapshot_with_metadata(&forward, &metadata).unwrap(),
            hash_showfile_snapshot_with_metadata(&changed, &metadata).unwrap()
        );
    }

    /// Gzip storage preserves JSON and semantic hashes while keeping manifests and discovery usable.
    #[test]
    fn compressed_snapshots_roundtrip_and_remain_discoverable() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Tour.nightfall-show");
        let snapshot = ShowfileSnapshot {
            metadata: nightfall_showfile::current_showfile_metadata(),
            ..Default::default()
        };
        let json = serialize_showfile_snapshot_json(&snapshot).unwrap();
        let hash = hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata).unwrap();
        write_showfile_json_with_manifest_to_dir(&snapshot, &directory, hash).unwrap();
        write_showfile_snapshot_with_manifest_to_dir(&snapshot, &directory, hash, Some(hash))
            .unwrap();
        let path = directory.join(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..2], &[0x1f, 0x8b]);
        assert!(bytes.len() < json.len());
        assert!(!directory.join(SHOWFILE_SNAPSHOT_FILENAME).exists());
        assert_eq!(read_showfile_json_from_path(&directory).unwrap(), json);
        let loaded = read_showfile_snapshot_from_path(&path).unwrap();
        assert_eq!(
            hash_showfile_snapshot_with_metadata(&loaded, &loaded.metadata).unwrap(),
            hash
        );
        assert!(
            read_current_showfile_manifest_from_dir(&directory)
                .unwrap()
                .matches_clean_state_hash(&super::super::manifest::snapshot_hash_label(hash))
        );
        let shows = list_available_showfiles_in_root(root.path()).unwrap();
        assert_eq!(shows.len(), 1);
        assert!(shows[0].has_saved_snapshot);
        super::super::backup::backup_show_data_directory(&directory, 2).unwrap();
        let draft = root.path().join("drafts/Tour.nightfall-show");
        let mut edited = snapshot.clone();
        edited.settings.insert(
            "audio".to_string(),
            serde_json::json!({ "output_device": "draft selection" }),
        );
        let edited_hash = hash_showfile_snapshot_with_metadata(&edited, &edited.metadata).unwrap();
        write_showfile_snapshot_with_manifest_to_dir(&edited, &draft, edited_hash, Some(hash))
            .unwrap();
        let shows = list_available_showfiles_in_root(root.path()).unwrap();
        assert!(shows[0].draft.is_some());
        assert_eq!(shows[0].revisions.len(), 1);
        let revision = Path::new(&shows[0].revisions[0].path);
        assert_eq!(read_showfile_json_from_path(revision).unwrap(), json);
        assert_eq!(
            read_showfile_snapshot_from_path(&draft).unwrap().settings["audio"]["output_device"],
            "draft selection"
        );
        let diagnostic =
            crate::diagnostic_showfile::read_stored_showfile(directory.clone()).unwrap();
        assert_eq!(
            serialize_showfile_snapshot_json(&diagnostic.snapshot).unwrap(),
            json
        );

        write_showfile_json_with_manifest_to_dir(&snapshot, &directory, hash).unwrap();
        assert!(!path.exists());
        assert_eq!(
            std::fs::read_to_string(directory.join(SHOWFILE_SNAPSHOT_FILENAME)).unwrap(),
            json
        );
        read_current_showfile_manifest_from_dir(&directory).unwrap();
    }

    /// Truncation, checksum failures, and trailing garbage must fail rather than load partial data.
    #[test]
    fn damaged_gzip_snapshots_are_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let snapshot = ShowfileSnapshot {
            metadata: nightfall_showfile::current_showfile_metadata(),
            ..Default::default()
        };
        write_showfile_snapshot_with_manifest_to_dir(&snapshot, directory.path(), 1, None).unwrap();
        let path = directory.path().join(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME);
        let bytes = std::fs::read(&path).unwrap();
        let mut bad_checksum = bytes.clone();
        let checksum_offset = bad_checksum.len() - 8;
        bad_checksum[checksum_offset] ^= 1;
        let mut trailing_garbage = bytes.clone();
        trailing_garbage.extend_from_slice(b"garbage");
        for damaged in [
            bytes[..bytes.len() - 4].to_vec(),
            bad_checksum,
            trailing_garbage,
        ] {
            std::fs::write(&path, damaged).unwrap();
            let error = read_showfile_snapshot_from_path(directory.path()).unwrap_err();
            assert!(error.contains("failed to read showfile"), "{error}");
            assert!(
                error.contains(SHOWFILE_COMPRESSED_SNAPSHOT_FILENAME),
                "{error}"
            );
        }
    }
}
