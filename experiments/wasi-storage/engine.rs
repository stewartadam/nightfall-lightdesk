// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Small typed reactor around the original engine entry points for the P3 experiment.
use std::cell::RefCell;

use super::{BrowserEngine, DemoShowSource};

wit_bindgen::generate!({
    inline: "package nightfall:probe;
    interface runtime {
        resource session;
        boot: func() -> result<session, string>;
        tick: func(handle: borrow<session>, delta: f64) -> f64;
        drain: func(handle: borrow<session>) -> list<u8>;
        pages: func() -> u32;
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

    /// Advance a single frame with the same host delta as the prototype.
    fn tick(handle: SessionBorrow<'_>, delta: f64) -> f64 {
        handle.get::<State>().0.borrow_mut().tick_core(delta)
    }

    /// Return the same length-prefixed publications as the P1 worker.
    fn drain(handle: SessionBorrow<'_>) -> Vec<u8> {
        let frames = handle.get::<State>().0.borrow().drain_output_core();
        let mut bytes = Vec::with_capacity(frames.iter().map(|frame| frame.len() + 4).sum());
        for frame in frames {
            bytes.extend_from_slice(&(frame.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&frame);
        }
        bytes
    }

    /// Report linear memory capacity in 64 KiB pages outside the timed loop.
    fn pages() -> u32 {
        core::arch::wasm32::memory_size(0) as u32
    }

    /// Return stage timings only after the matching command has succeeded.
    fn command(handle: SessionBorrow<'_>, envelope: String) -> Result<String, String> {
        super::probe_command::run(&mut handle.get::<State>().0.borrow_mut(), &envelope)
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
