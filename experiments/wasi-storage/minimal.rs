// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/// Check the smallest read-after-write sequence independently of media and renames.
fn main() -> std::io::Result<()> {
    let path = "/data/snapshot";
    std::fs::write(path, "1")?;
    assert_eq!(std::fs::read_to_string(path)?, "1");
    Ok(())
}
