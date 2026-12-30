// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! List retained saves or extract an original snapshot plus its assets.
//! cargo run -p nightfall-showfile-storage --example recover -- SHOW [ID NEW_SHOW]
use std::{env, io, path::Path};

use nightfall_showfile_storage::ShowStorage;

/// List the revisions of a show, or extract one of them into a new standalone show folder.
fn main() -> io::Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.len() != 1 && args.len() != 3 {
        return Err(io::Error::other("expected SHOW [ID NEW_SHOW]"));
    }
    let storage = ShowStorage::open(Path::new(&args[0]))?;
    if args.len() == 3 {
        return storage.recover(&args[1], Path::new(&args[2]));
    }
    for id in storage.saved().rev() {
        let m = storage.manifest(id)?;
        println!(
            "{id}  #{}  schema {}  Nightfall {}  {} assets",
            m.sequence,
            m.showfile_version,
            m.nightfall_version,
            m.assets.len()
        );
    }
    Ok(())
}
