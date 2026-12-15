// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! What the demo keeps in browser storage, and a ZIP of all of it.
//!
//! Reset demo deletes the demo's storage, so before it does, the page says what is stored
//! and offers it as one download. The archive is laid out like the desktop app's data folder,
//! so its show folders, drafts and fixture files can be copied into the desktop app as they are.

use std::io::Cursor;
use std::path::Path;

use serde::Serialize;

/// Folder that holds the archive's contents, and the archive's file name without `.zip`.
pub const ARCHIVE_ROOT: &str = "nightfall-demo-files";

/// Folder of the data directory that holds the fixture library's files.
const FIXTURES_DIR: &str = "fixtures";

/// What the demo keeps in browser storage, for the Reset demo dialog.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct DemoStorageSummary {
    /// Shows in the showfile library, not counting deleted ones.
    pub shows: usize,
    /// Files in the fixture library folder.
    pub fixture_files: usize,
    /// Size of every stored file, in bytes.
    pub bytes: u64,
}

/// Counts the shows in the showfile library and the files in the fixture library folder of
/// `data_dir`, and adds up the size of every file in `data_dir`.
pub fn summarize(data_dir: &Path) -> Result<DemoStorageSummary, String> {
    let shows = nightfall_showfile_storage::api::available_showfiles()?
        .showfiles
        .len();
    let (_, bytes) = file_count_and_size(data_dir)?;
    let (fixture_files, _) = file_count_and_size(&data_dir.join(FIXTURES_DIR))?;
    Ok(DemoStorageSummary {
        shows,
        fixture_files,
        bytes,
    })
}

/// Returns how many files `dir` holds at any depth and their total size in bytes. A missing
/// folder holds none.
fn file_count_and_size(dir: &Path) -> Result<(usize, u64), String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(error) => return Err(format!("Unable to read {}: {error}", dir.display())),
    };
    let (mut count, mut bytes) = (0, 0);
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_dir() {
            let (nested_count, nested_bytes) = file_count_and_size(&entry.path())?;
            count += nested_count;
            bytes += nested_bytes;
        } else if kind.is_file() {
            count += 1;
            bytes += entry.metadata().map_err(|error| error.to_string())?.len();
        }
    }
    Ok((count, bytes))
}

/// Packs every file and folder in `data_dir` into a ZIP under [`ARCHIVE_ROOT`].
pub fn archive(data_dir: &Path) -> Result<Vec<u8>, String> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    nightfall_showfile_storage::export::archive_directory(&mut zip, data_dir, ARCHIVE_ROOT)?;
    Ok(zip
        .finish()
        .map_err(|error| format!("Unable to finish the archive: {error}"))?
        .into_inner())
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    /// Writes a data directory with one show, one draft and two fixture files.
    fn data_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("Tour.nightfall-show")).unwrap();
        std::fs::write(root.join("Tour.nightfall-show/showfile.json"), b"{}").unwrap();
        std::fs::create_dir_all(root.join("drafts/Tour.nightfall-show")).unwrap();
        std::fs::write(
            root.join("drafts/Tour.nightfall-show/showfile.json"),
            b"{ }",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("fixtures/nested")).unwrap();
        std::fs::write(root.join("fixtures/spot.gdtf"), b"12345").unwrap();
        std::fs::write(root.join("fixtures/nested/wash.json"), b"123").unwrap();
        dir
    }

    /// Verifies files are counted at any depth and their sizes added up, and a missing folder
    /// counts as empty.
    #[test]
    fn files_are_counted_and_sized() {
        let dir = data_dir();
        assert_eq!(file_count_and_size(dir.path()).unwrap(), (4, 2 + 3 + 5 + 3));
        assert_eq!(
            file_count_and_size(&dir.path().join("fixtures")).unwrap(),
            (2, 5 + 3)
        );
        assert_eq!(
            file_count_and_size(&dir.path().join("missing")).unwrap(),
            (0, 0)
        );
    }

    /// Verifies the archive holds every stored file under its root folder, at the path it has
    /// in the data directory.
    #[test]
    fn archive_keeps_the_data_folder_layout() {
        let dir = data_dir();
        let bytes = archive(dir.path()).unwrap();
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut gdtf = String::new();
        zip.by_name("nightfall-demo-files/fixtures/spot.gdtf")
            .unwrap()
            .read_to_string(&mut gdtf)
            .unwrap();
        assert_eq!(gdtf, "12345");
        for name in [
            "nightfall-demo-files/Tour.nightfall-show/showfile.json",
            "nightfall-demo-files/drafts/Tour.nightfall-show/showfile.json",
            "nightfall-demo-files/fixtures/nested/wash.json",
        ] {
            assert!(zip.by_name(name).is_ok(), "{name} should be archived");
        }
    }
}
