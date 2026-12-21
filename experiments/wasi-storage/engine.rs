// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Small typed reactor around the original engine entry points for the P3 experiment.
use std::cell::RefCell;

use serde_json::{Value, json};

use super::{BrowserEngine, DemoShowSource};

wit_bindgen::generate!({
    inline: "package nightfall:probe;
    interface runtime {
        resource session;
        boot: func() -> result<session, string>;
        command: func(handle: borrow<session>, envelope: string) -> result<string, string>;
        request: func(handle: borrow<session>, head: string, body: list<u8>) -> result<list<u8>, string>;
    }
    world engine { export runtime; }",
});

struct Reactor;
use exports::nightfall::probe::runtime::{Guest, GuestSession, Session, SessionBorrow};
struct State(RefCell<BrowserEngine>);
impl GuestSession for State {}

impl Guest for Reactor {
    type Session = State;
    /// Open the stored fixture and discard initial notifications before editing.
    fn boot() -> Result<Session, String> {
        let _ = tempfile::env::override_temp_dir(std::path::Path::new("/tmp"));
        let engine = BrowserEngine::create_core(
            "nightfall-demo-v1".into(),
            DemoShowSource::Stored {
                data_dir: "/data".into(),
                show_name: "nightfall-demo",
            },
        )?;
        engine.drain_output_core();
        // Opening the show can also write a draft. Keep those marks out of the first command.
        let _ = nightfall_showfile_storage::probe_finish();
        Ok(Session::new(State(RefCell::new(engine))))
    }

    /// Return stage timings only after the matching command has succeeded.
    fn command(handle: SessionBorrow<'_>, envelope: String) -> Result<String, String> {
        nightfall_showfile_storage::probe_mark("dispatch");
        let mut engine = handle.get::<State>().0.borrow_mut();
        let id = uuid::Uuid::new_v4();
        let mut value: Value = serde_json::from_str(&envelope).map_err(|e| e.to_string())?;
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

    /// Exercise the same API handlers used by the demo worker.
    fn request(handle: SessionBorrow<'_>, head: String, body: Vec<u8>) -> Result<Vec<u8>, String> {
        let mut engine = handle.get::<State>().0.borrow_mut();
        let response = engine.handle_api_request_core(
            &serde_json::from_str(&head).map_err(|e| e.to_string())?,
            &body,
        );
        if response.head.status != 200 {
            return Err(String::from_utf8_lossy(&response.body).into_owned());
        }
        Ok(response.body)
    }
}
export!(Reactor);
