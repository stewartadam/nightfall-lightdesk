// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Exercise real GDTF wheel entries through the shared archive policy.

use std::{path::Path, sync::Arc};

use nightfall_archive_delivery::{Archive, Kind, Source};
use nightfall_gdtf_import::testing::{GdtfBuilder, GeometrySpec};

use crate::http_routes::wheel_path;

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const MAX_WHEEL_MEDIA_BYTES: usize = 16 << 20;

/// Index the declared wheel, then resolve its bytes just as the HTTP handler does.
fn extract_wheel_media(path: &Path, name: &str) -> Option<Vec<u8>> {
    let path = path.to_owned();
    let entry = wheel_path(name);
    let archive = Archive::index(&path, [(entry.clone(), Kind::Png)]).ok()?;
    Source::new(Arc::new(archive), move || Ok(path.clone()))
        .extract(&entry)
        .map(|(_, data)| data)
}

/// A minimal payload carrying the PNG signature.
pub(crate) const PNG: &[u8] = b"\x89PNG\r\n\x1a\nsource-payload";

/// Writes a GDTF archive holding the given extra files.
fn write_archive(path: &Path, files: &[(&str, &[u8])]) {
    files
        .iter()
        .fold(
            GdtfBuilder::new("Test", "Gobo").geometry(GeometrySpec::generic("Base")),
            |builder, (name, data)| builder.file(name, data),
        )
        .write_to(path);
}

/// Reads the named entry with or without a `.png` suffix, and rejects missing or non-PNG entries.
#[test]
fn extracts_named_wheel_media() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("optics.gdtf");
    write_archive(
        &path,
        &[
            ("wheels/stars.png", PNG),
            ("wheels/invalid.png", b"not a PNG"),
        ],
    );
    assert_eq!(extract_wheel_media(&path, "stars").unwrap(), PNG);
    assert_eq!(extract_wheel_media(&path, "stars.png").unwrap(), PNG);
    assert!(extract_wheel_media(&path, "missing").is_none());
    assert!(extract_wheel_media(&path, "invalid").is_none());
}

/// Rejects a missing archive or a file that is not a ZIP container.
#[test]
fn rejects_missing_and_corrupt_archives() {
    let directory = tempfile::tempdir().unwrap();
    assert!(extract_wheel_media(&directory.path().join("absent.gdtf"), "stars").is_none());
    let corrupt = directory.path().join("corrupt.gdtf");
    std::fs::write(&corrupt, b"definitely not a zip archive").unwrap();
    assert!(extract_wheel_media(&corrupt, "stars").is_none());
}

/// Reads a little-endian unsigned field of `width` bytes at `offset`.
fn read_le(bytes: &[u8], offset: usize, width: usize) -> usize {
    bytes[offset..offset + width]
        .iter()
        .rev()
        .fold(0, |value, byte| (value << 8) | usize::from(*byte))
}

/// Overwrites the little-endian `u32` field at `offset`.
fn write_u32(bytes: &mut [u8], offset: usize, value: usize) {
    bytes[offset..offset + 4].copy_from_slice(&u32::try_from(value).unwrap().to_le_bytes());
}

/// Builds an archive whose last entry is `wheels/stars.png` holding `payload`, and
/// returns its bytes with that entry's local header offset, data offset and compressed size.
fn archive_with_stars(payload: &[u8]) -> (Vec<u8>, usize, usize, usize) {
    let bytes = GdtfBuilder::new("Test", "Gobo")
        .geometry(GeometrySpec::generic("Base"))
        .file("wheels/stars.png", payload)
        .to_bytes();
    let name = b"wheels/stars.png";
    let header = bytes
        .windows(name.len())
        .position(|window| window == name)
        .expect("local header name")
        - 30;
    let data = header + 30 + read_le(&bytes, header + 26, 2) + read_le(&bytes, header + 28, 2);
    let compressed = read_le(&bytes, header + 18, 4);
    (bytes, header, data, compressed)
}

/// Rejects a truncated wheel entry.
#[test]
fn rejects_truncated_archive_as_corrupt() {
    let mut payload = PNG_SIGNATURE.to_vec();
    let mut state = 0x2545_f491_u32;
    payload.extend((0..4096).map(|_| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as u8
    }));
    let (bytes, header, data, compressed) = archive_with_stars(&payload);
    let kept = compressed / 2;
    let mut truncated = bytes[..data + kept].to_vec();
    truncated.extend_from_slice(&bytes[data + compressed..]);
    write_u32(&mut truncated, header + 18, kept);
    let central = data
        + kept
        + truncated[data + kept..]
            .windows(4)
            .rposition(|window| window == b"PK\x01\x02")
            .expect("central record");
    write_u32(&mut truncated, central + 20, kept);
    let end = truncated.len() - 22;
    let directory_offset = read_le(&truncated, end + 16, 4);
    write_u32(
        &mut truncated,
        end + 16,
        directory_offset - (compressed - kept),
    );

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("truncated.gdtf");
    std::fs::write(&path, truncated).unwrap();
    assert!(extract_wheel_media(&path, "stars").is_none());
}

/// Reports an entry whose header is intact but whose compressed data is damaged as corrupt.
#[test]
fn rejects_damaged_entry_data_as_corrupt() {
    let (mut bytes, _, data, compressed) = archive_with_stars(PNG);
    bytes[data..data + compressed].fill(0xFF);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("damaged.gdtf");
    std::fs::write(&path, bytes).unwrap();
    assert!(extract_wheel_media(&path, "stars").is_none());
}

/// Rejects entries larger than the media limit even when they carry a PNG signature.
#[test]
fn rejects_oversize_wheel_media() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("oversize.gdtf");
    let mut oversize = PNG_SIGNATURE.to_vec();
    oversize.resize(MAX_WHEEL_MEDIA_BYTES + 1, 0);
    write_archive(&path, &[("wheels/huge.png", &oversize)]);
    assert!(extract_wheel_media(&path, "huge").is_none());
}
