// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Preview 1 reactor for one dedicated worker. Calls are serialized by the host.
//! The worker fills a guest-owned input buffer before a call and copies the
//! result before the next call. No guest export accepts an address from JS.

use std::cell::RefCell;
use std::sync::atomic::Ordering;

use super::{BrowserEngine, CONSTRUCTION_STAGE, construction_stage_name};

thread_local! {
    static ENGINE: RefCell<Option<BrowserEngine>> = const { RefCell::new(None) };
    static INPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Reserve exactly the input slice that the next operation will consume.
#[unsafe(no_mangle)]
pub extern "C" fn nf_input(len: usize) -> *mut u8 {
    INPUT.with_borrow_mut(|bytes| {
        bytes.resize(len, 0);
        bytes.as_mut_ptr()
    })
}

/// Locate the last response, valid until another operation changes it.
#[unsafe(no_mangle)]
pub extern "C" fn nf_result_ptr() -> *const u8 {
    OUTPUT.with_borrow(|bytes| bytes.as_ptr())
}

/// Return the response length in bytes, including any frame prefixes.
#[unsafe(no_mangle)]
pub extern "C" fn nf_result_len() -> usize {
    OUTPUT.with_borrow(Vec::len)
}

/// Return zero on success or expose the UTF-8 error in the response buffer.
fn status(result: Result<(), String>) -> u32 {
    match result {
        Ok(()) => 0,
        Err(error) => {
            OUTPUT.set(error.into_bytes());
            1
        }
    }
}

/// Construct the engine from consecutive UTF-8 sample ID and show JSON bytes.
#[unsafe(no_mangle)]
pub extern "C" fn nf_create(sample_len: usize) -> u32 {
    std::panic::set_hook(Box::new(|info| {
        let stage = construction_stage_name(CONSTRUCTION_STAGE.load(Ordering::Relaxed));
        eprintln!("Embedded engine panic while {stage}: {info}");
    }));
    let created = INPUT.with_borrow(|bytes| {
        let (sample, show) = bytes
            .split_at_checked(sample_len)
            .ok_or("Invalid sample length")?;
        let sample = std::str::from_utf8(sample).map_err(|e| e.to_string())?;
        let show = std::str::from_utf8(show).map_err(|e| e.to_string())?;
        BrowserEngine::create_core(sample.to_owned(), show)
    });
    // The template is much larger than subsequent command envelopes.
    INPUT.set(Vec::new());
    status(created.map(|engine| ENGINE.set(Some(engine))))
}

/// Release all page state when its generation stops.
#[unsafe(no_mangle)]
pub extern "C" fn nf_destroy() {
    ENGINE.set(None);
    INPUT.set(Vec::new());
    OUTPUT.set(Vec::new());
}

/// Apply one operation only after successful initialization.
fn with_engine(f: impl FnOnce(&BrowserEngine) -> Result<(), String>) -> u32 {
    status(ENGINE.with_borrow(|engine| f(engine.as_ref().ok_or("Engine unavailable")?)))
}

/// Decode the same JSON envelopes accepted by the native client bridge.
fn enqueue<T: serde::de::DeserializeOwned>(
    send: impl FnOnce(&BrowserEngine, T) -> Result<(), String>,
) -> u32 {
    with_engine(|engine| {
        let envelope = INPUT
            .with_borrow(|bytes| serde_json::from_slice(bytes))
            .map_err(|e| format!("Invalid envelope: {e}"))?;
        send(engine, envelope)
    })
}

/// Submit a tracked command with its original command ID.
#[unsafe(no_mangle)]
pub extern "C" fn nf_enqueue_command() -> u32 {
    enqueue(BrowserEngine::enqueue_command_core)
}

/// Submit an untracked state update for the next frame.
#[unsafe(no_mangle)]
pub extern "C" fn nf_enqueue_update() -> u32 {
    enqueue(BrowserEngine::enqueue_update_core)
}

/// Advance one frame and report the applied delta or a negative lifecycle error.
#[unsafe(no_mangle)]
pub extern "C" fn nf_tick(delta_ms: f64) -> f64 {
    ENGINE.with_borrow_mut(|engine| {
        engine
            .as_mut()
            .map_or(-1.0, |engine| engine.tick_core(delta_ms))
    })
}

/// Read the current frame limit without advancing the engine.
#[unsafe(no_mangle)]
pub extern "C" fn nf_tick_rate_hz() -> f64 {
    ENGINE.with_borrow(|engine| {
        engine
            .as_ref()
            .map_or(0.0, BrowserEngine::tick_rate_hz_core)
    })
}

/// Retain publication order and boundaries with little-endian length prefixes.
#[unsafe(no_mangle)]
pub extern "C" fn nf_drain_output() -> u32 {
    with_engine(|engine| {
        OUTPUT.with_borrow_mut(|bytes| {
            bytes.clear();
            for frame in engine.drain_output_core() {
                bytes.extend_from_slice(&(frame.len() as u32).to_le_bytes());
                bytes.extend_from_slice(&frame);
            }
        });
        Ok(())
    })
}

/// Encode the existing worker telemetry using its normal field names.
#[unsafe(no_mangle)]
pub extern "C" fn nf_runtime_info() -> u32 {
    with_engine(|engine| {
        OUTPUT.set(serde_json::to_vec(&engine.runtime_info).map_err(|e| e.to_string())?);
        Ok(())
    })
}
