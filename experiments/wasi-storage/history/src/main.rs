// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::{
    io::{self, Read},
    path::Path,
};

use nightfall_showfile_history::History;

/// Seed a show, change one cue and validate the result on three separate runs.
fn main() -> io::Result<()> {
    let root = Path::new("/data/show");
    let mut h = if root.exists() {
        History::open(root)?
    } else {
        History::create(root)?
    };
    let assets = if let Some(id) = h.saved().last() {
        let m = h.manifest(id)?;
        if h.saved().len() == 2 {
            let (_, s) = h.load(id)?;
            assert_eq!(s, b"cue 2");
            return Ok(());
        }
        m.assets
    } else {
        let id = h.import(io::repeat(42).take(16 * 1024 * 1024))?;
        [("timeline-audio/test.wav".to_string(), id)].into()
    };
    let cue = if h.saved().is_empty() {
        b"cue 1"
    } else {
        b"cue 2"
    };
    h.stage(cue, 32, "test", assets)?;
    h.save(2)?;
    h.collect(Default::default())
}
