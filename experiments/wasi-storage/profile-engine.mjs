// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { existsSync, readFileSync, writeFileSync } from "node:fs";

if (existsSync(".git")) throw Error("Refusing to edit a working tree");
const storage = "crates/showfile-storage/src";

/** Insert checkpoints in the disposable prototype, failing on ambiguous anchors. */
function instrument(module, checkpoints, directory = storage, owner = "crate") {
  const path = `${directory}/${module}.rs`;
  let source = readFileSync(path, "utf8");
  for (const [anchor, stage] of checkpoints) {
    if (source.split(anchor).length !== 2)
      throw Error(`Unexpected ${module} anchor: ${anchor}`);
    source = source.replace(
      anchor,
      `${owner}::probe_mark("${stage}");\n    ${anchor}`,
    );
  }
  writeFileSync(path, source);
}

// Avoid logging through WASI streams inside timed sections.
const lib = `${storage}/lib.rs`;
writeFileSync(
  lib,
  `${readFileSync(lib, "utf8")}
static MARKS: std::sync::Mutex<Vec<(&'static str, std::time::Instant)>> =
    std::sync::Mutex::new(Vec::new());

/// Record the start of a stage in this single-command reactor.
pub fn probe_mark(stage: &'static str) {
    MARKS.lock().unwrap().push((stage, std::time::Instant::now()));
}

/// Return sequential wall times in milliseconds, including any host waits.
pub fn probe_finish() -> String {
    probe_mark("end");
    let marks = std::mem::take(&mut *MARKS.lock().unwrap());
    let samples: Vec<_> = marks.windows(2).map(|p| {
        (p[0].0, (p[1].1 - p[0].1).as_secs_f64() * 1000.0)
    }).collect();
    serde_json::to_string(&samples).unwrap()
}
`,
);

if (process.argv.includes("--p1") && process.argv.includes("--revised")) {
  instrument(
    "lib",
    [
      ["if sample_id.trim().is_empty()", "build app"],
      ["match source {", "load source"],
      [
        "nightfall_showfile::apply_showfile_snapshot_to_world(app.world_mut(), snapshot)?;",
        "apply JSON snapshot",
      ],
      ["set_construction_stage(3);", "settle runtime"],
      [
        "nightfall_showfile_storage::refresh_clean_snapshot_hash_after_showfile_bootstrap(\n        app.world_mut(),",
        "refresh clean hash",
      ],
    ],
    "crates/browser-runtime/src",
    "nightfall_showfile_storage",
  );
  instrument("draft", [
    ["let selected = super::history::selected(source_dir)?;", "read snapshot"],
    [
      "let source_hash = hash_showfile_snapshot_with_metadata(&snapshot, &snapshot.metadata)?;",
      "hash source",
    ],
    [
      "let saved_dir = super::paths::showfile_dir_path(showfile_name)?;",
      "resolve baseline",
    ],
    [
      "replace_working_draft_from_source(\n        showfile_name,",
      "prepare draft",
    ],
  ]);
  instrument("storage", [
    ["let json = read_showfile_json_from_path(&path)?;", "read and decompress"],
    ["parse_showfile_snapshot_json(&json, &filename)", "parse and validate"],
  ]);
  instrument("load", [["let load_result = world", "apply stored snapshot"]]);
}

if (process.argv.includes("--revised")) {
  instrument("save", [
    ["let mut showfile_snapshot = snapshot_from_save_state", "extract"],
    ["let draft_dir = prepare_working_draft_for_save", "prepare"],
    ["let saved_hash =\n        hash_showfile_snapshot_with_metadata", "hash"],
    [
      "let encoded = nightfall_showfile_history::EncodedSnapshot::new",
      "encode snapshot",
    ],
    ["replace_working_draft_with_saved_snapshot(&encoded", "draft"],
    ["let saved_dir = showfile_dir_path(showfile_name)?;", "open history"],
    ["if let Err(error) = history::bind_saved", "bind draft"],
    ["Ok(ShowfileCleanSnapshotHash {", "post-save"],
  ]);
  instrument("history", [
    ["history.stage_snapshot(encoded, assets)?;", "stage revision"],
    ["history.save(retention).map_err", "publish"],
    ["if let Err(error) = write_encoded_snapshot_to_dir", "discovery"],
    ["if let Err(error) = history.collect", "collect"],
  ]);
  instrument("storage", [
    [
      "let json = serialize_showfile_snapshot_json(showfile_snapshot)?;",
      "serialize",
    ],
    ["let write = || -> Result<(), std::io::Error>", "write payload"],
    [
      "write_showfile_manifest_to_dir(show_data_dir, state_hash, based_on_state_hash)\n}\n\n/// Best-effort",
      "sidecar",
    ],
  ]);
  instrument("commands", [
    ["*clean_snapshot_hash = baseline;", "reuse hash"],
    ["clear_draft_save_failure(&mut draft_save_status);", "finish tick"],
  ]);
}
