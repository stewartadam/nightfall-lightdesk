// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! File and folder helpers shared by the modules of this crate.

use std::{
    fs::File,
    io::{self, Write},
    path::Path,
};

use tempfile::NamedTempFile;

/// Build the error for contents that do not match the container format.
pub(crate) fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Require a directory that is not a symbolic link.
pub(crate) fn directory(path: &Path) -> io::Result<()> {
    if !path.symlink_metadata()?.is_dir() {
        return Err(invalid("expected a real directory"));
    }
    Ok(())
}

/// Require a file that is not a symbolic link.
pub(crate) fn regular(path: &Path) -> io::Result<()> {
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid("expected a regular file"));
    }
    Ok(())
}

/// Make the entries of a directory durable. Platforms that cannot open a directory skip this.
pub(crate) fn sync_directory(path: &Path) {
    if let Ok(directory) = File::open(path) {
        let _ = directory.sync_all();
    }
}

/// Make a finished temporary file durable, then move it to its final name.
pub(crate) fn publish_file(mut file: NamedTempFile, path: &Path) -> io::Result<()> {
    file.flush()?;
    file.as_file().sync_all()?;
    file.into_temp_path().persist(path).map_err(|e| e.error)
}

/// Write a file so that readers see either nothing or the complete contents.
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temp = NamedTempFile::new_in(path.parent().unwrap())?;
    temp.write_all(bytes)?;
    publish_file(temp, path)
}
