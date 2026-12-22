// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use serde_json::{Value, json};

use super::BrowserEngine;

/// Dispatch the same tracked command and wait for its terminal event on both WASI targets.
pub(super) fn run(engine: &mut BrowserEngine, envelope: &str) -> Result<String, String> {
    nightfall_showfile_storage::probe_mark("dispatch");
    let id = uuid::Uuid::new_v4();
    let mut value: Value = serde_json::from_str(envelope).map_err(|e| e.to_string())?;
    value["command_id"] = json!(id);
    engine.enqueue_command_core(serde_json::from_value(value).map_err(|e| e.to_string())?)?;
    for _ in 0..8 {
        engine.tick_core(16.0);
        nightfall_showfile_storage::probe_mark("drain output");
        for frame in engine.drain_output_core() {
            let Ok(event) = minicbor_serde::from_slice::<Value>(&frame[1..]) else {
                continue;
            };
            if event["type"] == "CommandResult"
                && event["data"]["command_id"] == id.simple().to_string()
            {
                if event["data"]["outcome"]["type"] == "Succeeded" {
                    return Ok(nightfall_showfile_storage::probe_finish());
                }
                return Err(event.to_string());
            }
        }
    }
    Err("command timed out".into())
}
