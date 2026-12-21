// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

/// Compare ordinary whole-file reads to a known-length read on the same host.
fn snapshot(path: &Path) -> std::io::Result<String> {
    if cfg!(fixed) {
        let mut result = [0; 1];
        fs::File::open(path)?.read_exact(&mut result)?;
        Ok(String::from_utf8(result.to_vec()).unwrap())
    } else {
        fs::read_to_string(path)
    }
}

/// Run once to create a show and again in fresh instances to verify and replace it.
fn main() -> std::io::Result<()> {
    let root = Path::new("/data");
    let show = root.join("show");
    let next = root.join("next");
    let media = root.join("track");
    let current = show.join("snapshot");
    if !media.try_exists()? {
        let mut file = fs::File::create(&media)?;
        for i in 0..256 {
            file.write_all(&vec![i as u8; 65536])?;
        }
    }
    let mut file = fs::File::open(media)?;
    assert_eq!(file.metadata()?.len(), 16 << 20);
    file.seek(SeekFrom::End(-4096))?;
    let mut bytes = [0; 4096];
    file.read_exact(&mut bytes)?;
    assert_eq!(bytes, [255; 4096]);
    let old = match snapshot(&current) {
        Ok(value) => value.parse::<u32>().unwrap(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => return Err(e),
    };
    fs::create_dir(&next)?;
    fs::write(next.join("snapshot"), (old + 1).to_string())?;
    assert_eq!(snapshot(&next.join("snapshot"))?, (old + 1).to_string());
    if old > 0 {
        fs::remove_dir_all(&show)?;
    }
    fs::rename(next, show)?;
    assert_eq!(snapshot(&current)?, (old + 1).to_string());
    assert_eq!(fs::read_dir(root)?.count(), 2);
    println!("revision {}", old + 1);
    Ok(())
}
