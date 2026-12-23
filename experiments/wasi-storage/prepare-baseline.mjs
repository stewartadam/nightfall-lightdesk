// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { execFileSync } from "node:child_process";
import {
  copyFileSync,
  cpSync,
  existsSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { dirname } from "node:path";
import { fileURLToPath } from "node:url";

if (existsSync(".git")) throw new Error("Refusing to edit a working tree");
/// Apply one verified substitution to the disposable archive.
function substitute(path, before, after) {
  const source = readFileSync(path, "utf8");
  if (source.split(before).length !== 2)
    throw new Error(`Unexpected source in ${path}`);
  writeFileSync(path, source.replace(before, after));
}
const p1 = process.argv.includes("--p1");
if (process.env.WASI_MATCHED === "1") {
  for (const crate of ["app-runtime", "browser-runtime", "showfile-storage"]) {
    substitute(
      `crates/${crate}/Cargo.toml`,
      'nightfall-fixture-library = { path = "../fixture-library", features = ["test-support"] }',
      'nightfall-fixture-library = { path = "../fixture-library" }\nnightfall-gdtf-import = { path = "../gdtf-import", features = ["test-support"] }',
    );
  }
  substitute(
    "crates/browser-runtime/Cargo.toml",
    "mime_guess.workspace = true",
    'mime_guess.workspace = true\nnightfall-builtin-fixtures = { path = "../builtin-fixtures" }',
  );
  substitute(
    "crates/fixture-library/Cargo.toml",
    "[dependencies]",
    '[dependencies]\nnightfall-gdtf-import = { path = "../gdtf-import" }',
  );
}
substitute(
  "crates/browser-runtime/src/lib.rs",
  "mod abi;",
  p1 ? "mod abi;\nmod probe_command;" : "mod engine;\nmod probe_command;",
);
if (p1) {
  // Release the OPFS writer before reading the ZIP through a second descriptor.
  substitute(
    "crates/browser-runtime/src/api.rs",
    "std::fs::read(file.path())",
    "std::fs::read(file.into_temp_path())",
  );
  const abi = "crates/browser-runtime/src/abi.rs";
  // The real app needs startup publications and its own command IDs.
  const app = process.env.WASI_APP === "1";
  substitute(abi, '"/nightfall"', '"/data"');
  substitute(
    abi,
    "ENGINE.with(|engine| *engine.borrow_mut() = Some(created));",
    `${app ? "" : "created.drain_output_core();"}
            set_result(nightfall_showfile_storage::probe_finish().into_bytes());
            ENGINE.with(|engine| *engine.borrow_mut() = Some(created));`,
  );
  if (!app)
    substitute(
      abi,
      `let envelope = serde_json::from_slice(bytes)
            .map_err(|error| format!("Invalid command envelope: {error}"))?;
        engine.enqueue_command_core(envelope)`,
      `let envelope = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
        set_result(super::probe_command::run(engine, envelope)?.into_bytes());
        Ok(())`,
    );
}
substitute(
  "crates/browser-runtime/Cargo.toml",
  "[dependencies]",
  p1
    ? "[dependencies]\nminicbor-serde.workspace = true"
    : '[dependencies]\nwit-bindgen = "=0.63.0"\nminicbor-serde.workspace = true',
);
const storage = "crates/showfile-storage/src";
if (process.argv.includes("--revised")) {
  const root = fileURLToPath(new URL("../../", import.meta.url));
  /** Transplant only lifecycle changes while preserving the prototype's WASI features. */
  function transplant(paths, options = []) {
    const input = execFileSync("git", ["diff", "44607d47^", "--", ...paths], {
      cwd: root,
    });
    // A parent checkout would silently skip paths outside its current prefix.
    execFileSync("git", ["apply", ...options], {
      input,
      env: { ...process.env, GIT_CEILING_DIRECTORIES: dirname(process.cwd()) },
    });
  }
  transplant(["crates/common", "crates/timeline/src/storage.rs"]);
  const events = "crates/app-runtime/src/systems/showfile_events";
  transplant(
    [
      "assets",
      "commands",
      "draft",
      "export",
      "listing",
      "revision",
      "save",
    ].map(
      /** Select a lifecycle module from the app runtime. */
      (name) => `${events}/${name}.rs`,
    ),
    ["-p6", `--directory=${storage}`],
  );
  if (!readFileSync(`${storage}/save.rs`, "utf8").includes("history::save("))
    throw new Error("Missing revision save path");
  cpSync(`${root}crates/showfile-history`, "crates/showfile-history", {
    recursive: true,
  });
  const prototype = readFileSync(`${storage}/storage.rs`, "utf8");
  for (const file of ["history.rs", "storage.rs"]) {
    copyFileSync(`${root}${events}/${file}`, `${storage}/${file}`);
  }
  substitute(
    "crates/showfile-storage/Cargo.toml",
    "[dependencies]",
    '[dependencies]\nnightfall-showfile-history = { path = "../showfile-history", features = ["engine"] }',
  );
  substitute(
    `${storage}/lib.rs`,
    "mod feedback;",
    "mod feedback;\nmod history;",
  );
  substitute(
    `${storage}/lib.rs`,
    "    remove_orphaned_showfile_object_snapshots, remove_orphaned_timeline_audio_assets_after_save,\n",
    "",
  );
  /** Preserve unique staging names under the browser's coarse WASI clock. */
  function stagingHelpers(source, start) {
    const from = source.indexOf(start);
    const to = source.indexOf("/// Write a gzip snapshot", from);
    if (from < 0 || to < 0) throw Error("Missing staging helpers");
    return source.slice(from, to);
  }
  substitute(
    `${storage}/storage.rs`,
    stagingHelpers(
      readFileSync(`${storage}/storage.rs`, "utf8"),
      "/// Build a unique temporary",
    ),
    stagingHelpers(prototype, "/// The OS process ID"),
  );
  for (const name of [
    "read_showfile_snapshot_from_path",
    "live_showfile_revision",
    "read_showfile_json_from_path",
  ]) {
    const visibility =
      name === "read_showfile_json_from_path" ? "super" : "crate";
    substitute(
      `${storage}/storage.rs`,
      `pub(${visibility}) fn ${name}(`,
      `pub fn ${name}(`,
    );
  }
} else {
  substitute(
    `${storage}/storage.rs`,
    "temporary.persist(&path).map_err(|error| error.error)?;",
    "temporary.into_temp_path().persist(&path).map_err(|error| error.error)?;",
  );
}
