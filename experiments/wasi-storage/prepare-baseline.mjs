// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { existsSync, readFileSync, writeFileSync } from "node:fs";

if (existsSync(".git")) throw new Error("Refusing to edit a working tree");
/// Apply one verified substitution to the disposable archive.
function substitute(path, before, after) {
  const source = readFileSync(path, "utf8");
  if (source.split(before).length !== 2)
    throw new Error(`Unexpected source in ${path}`);
  writeFileSync(path, source.replace(before, after));
}
substitute("crates/browser-runtime/src/lib.rs", "mod abi;", "mod engine;");
substitute(
  "crates/browser-runtime/Cargo.toml",
  "[dependencies]",
  '[dependencies]\nwit-bindgen = "=0.63.0"\nminicbor-serde.workspace = true',
);
substitute(
  "crates/showfile-storage/src/storage.rs",
  "temporary.persist(&path).map_err(|error| error.error)?;",
  "temporary.into_temp_path().persist(&path).map_err(|error| error.error)?;",
);
