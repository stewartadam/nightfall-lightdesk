// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Plain WebAssembly exports the demo worker calls on the `wasm32-wasip1` build.
//!
//! The worker owns one engine per page. Byte arguments travel through buffers the worker
//! allocates with [`nf_alloc`] and releases with [`nf_free`]. Results that carry bytes (output
//! frames, runtime info, error text) land in one result buffer that the worker reads through
//! [`nf_result_ptr`] and [`nf_result_len`] before its next call. Calls that can fail return
//! `0` on success and `1` on failure, with the error text in the result buffer.

use std::cell::RefCell;
use std::sync::atomic::Ordering;

use crate::{BrowserEngine, CONSTRUCTION_STAGE, DemoShowSource, construction_stage_name};

thread_local! {
    /// The page's engine, present between a successful [`nf_create`] and [`nf_destroy`].
    static ENGINE: RefCell<Option<BrowserEngine>> = const { RefCell::new(None) };
    /// Bytes the last call returned, kept alive until the worker's next call.
    static RESULT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Status returned by fallible exports when the call succeeded.
const OK: u32 = 0;
/// Status returned by fallible exports when the result buffer holds an error message.
const FAILED: u32 = 1;

/// Replace the result buffer with `bytes` for the worker to read.
fn set_result(bytes: Vec<u8>) {
    RESULT.with(|result| *result.borrow_mut() = bytes);
}

/// Store `error` as the result and report a failed call.
fn fail(error: impl Into<String>) -> u32 {
    set_result(error.into().into_bytes());
    FAILED
}

/// Borrow `len` bytes the worker wrote at `ptr`.
///
/// # Safety
///
/// `ptr` must come from [`nf_alloc`] with at least `len` initialized bytes.
unsafe fn input<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 {
        return &[];
    }
    // SAFETY: the caller guarantees `ptr` addresses `len` initialized bytes it allocated.
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

/// Run `f` against the live engine, failing when the worker has not created one.
fn with_engine(f: impl FnOnce(&mut BrowserEngine) -> Result<(), String>) -> u32 {
    ENGINE.with(|engine| match engine.borrow_mut().as_mut() {
        Some(engine) => match f(engine) {
            Ok(()) => OK,
            Err(error) => fail(error),
        },
        None => fail("The embedded engine has not been created"),
    })
}

/// Print Rust panics to stderr with the construction stage, where the worker's WASI host
/// collects them for the error it reports when the call traps.
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|panic_info| {
        let stage = construction_stage_name(CONSTRUCTION_STAGE.load(Ordering::Relaxed));
        eprintln!("Embedded engine panic while {stage}: {panic_info}");
    }));
}

/// Allocate `len` bytes the worker can fill before passing them to another export.
#[unsafe(no_mangle)]
pub extern "C" fn nf_alloc(len: usize) -> *mut u8 {
    let mut buffer = Vec::<u8>::with_capacity(len.max(1));
    let ptr = buffer.as_mut_ptr();
    std::mem::forget(buffer);
    ptr
}

/// Release a buffer from [`nf_alloc`] once the call that read it has returned.
///
/// # Safety
///
/// `ptr` and `len` must match an earlier [`nf_alloc`] call that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nf_free(ptr: *mut u8, len: usize) {
    // SAFETY: the caller passes back an allocation of capacity `len.max(1)` from `nf_alloc`.
    drop(unsafe { Vec::from_raw_parts(ptr, 0, len.max(1)) });
}

/// Address of the bytes the last call left in the result buffer.
#[unsafe(no_mangle)]
pub extern "C" fn nf_result_ptr() -> *const u8 {
    RESULT.with(|result| result.borrow().as_ptr())
}

/// Length of the bytes the last call left in the result buffer.
#[unsafe(no_mangle)]
pub extern "C" fn nf_result_len() -> usize {
    RESULT.with(|result| result.borrow().len())
}

/// Directory the worker preopens over browser storage, holding show folders and drafts.
const DEMO_DATA_DIR: &str = "/nightfall";
/// Scratch directory the worker preopens in memory, for export staging and temporary files.
///
/// WASI has no temporary directory of its own, so `tempfile` is pointed here before the
/// engine starts.
const DEMO_TEMP_DIR: &str = "/tmp";

/// Build the page's engine from a sample ID and either showfile JSON or a stored show name,
/// replacing any engine already running.
///
/// With `stored` set, the show bytes name a show folder in [`DEMO_DATA_DIR`] and the engine
/// saves and opens shows there. Otherwise they hold canonical showfile JSON and the engine runs
/// without storage.
///
/// # Safety
///
/// Both pointer and length pairs must address UTF-8 bytes allocated with [`nf_alloc`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nf_create(
    sample_ptr: *const u8,
    sample_len: usize,
    show_ptr: *const u8,
    show_len: usize,
    stored: u32,
) -> u32 {
    install_panic_hook();
    // SAFETY: forwarded from the caller's contract.
    let (sample, show) = unsafe { (input(sample_ptr, sample_len), input(show_ptr, show_len)) };
    let (Ok(sample), Ok(show)) = (std::str::from_utf8(sample), std::str::from_utf8(show)) else {
        return fail("Sample ID and show must be UTF-8");
    };
    let source = if stored == 0 {
        DemoShowSource::Json(show)
    } else {
        // An Err means an earlier engine in this module already set the same directory.
        let _ = tempfile::env::override_temp_dir(std::path::Path::new(DEMO_TEMP_DIR));
        DemoShowSource::Stored {
            data_dir: DEMO_DATA_DIR.into(),
            show_name: show,
        }
    };
    match BrowserEngine::create_core(sample.to_owned(), source) {
        Ok(created) => {
            ENGINE.with(|engine| *engine.borrow_mut() = Some(created));
            OK
        }
        Err(error) => fail(error),
    }
}

/// Drop the page's engine so a restarted worker generation starts clean.
#[unsafe(no_mangle)]
pub extern "C" fn nf_destroy() {
    ENGINE.with(|engine| engine.borrow_mut().take());
}

/// Queue one lifecycle-tracked JSON command envelope for the next tick.
///
/// # Safety
///
/// `ptr` and `len` must address JSON bytes allocated with [`nf_alloc`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nf_enqueue_command(ptr: *const u8, len: usize) -> u32 {
    // SAFETY: forwarded from the caller's contract.
    let bytes = unsafe { input(ptr, len) };
    with_engine(|engine| {
        let envelope = serde_json::from_slice(bytes)
            .map_err(|error| format!("Invalid command envelope: {error}"))?;
        engine.enqueue_command_core(envelope)
    })
}

/// Queue one untracked JSON update envelope for the next tick.
///
/// # Safety
///
/// `ptr` and `len` must address JSON bytes allocated with [`nf_alloc`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nf_enqueue_update(ptr: *const u8, len: usize) -> u32 {
    // SAFETY: forwarded from the caller's contract.
    let bytes = unsafe { input(ptr, len) };
    with_engine(|engine| {
        let envelope = serde_json::from_slice(bytes)
            .map_err(|error| format!("Invalid update envelope: {error}"))?;
        engine.enqueue_update_core(envelope)
    })
}

/// Advance the engine one frame and return the clamped delta it applied, or `-1` without an
/// engine.
#[unsafe(no_mangle)]
pub extern "C" fn nf_tick(delta_ms: f64) -> f64 {
    ENGINE.with(|engine| {
        engine
            .borrow_mut()
            .as_mut()
            .map_or(-1.0, |engine| engine.tick_core(delta_ms))
    })
}

/// Rate in hertz at which the worker should call [`nf_tick`], or `0` without an engine.
#[unsafe(no_mangle)]
pub extern "C" fn nf_tick_rate_hz() -> f64 {
    ENGINE.with(|engine| {
        engine
            .borrow()
            .as_ref()
            .map_or(0.0, BrowserEngine::tick_rate_hz_core)
    })
}

/// Move every pending publication into the result buffer, each one prefixed by its length as
/// a little-endian `u32`.
#[unsafe(no_mangle)]
pub extern "C" fn nf_drain_output() -> u32 {
    with_engine(|engine| {
        let frames = engine.drain_output_core();
        let total = frames.iter().map(|frame| frame.len() + 4).sum();
        let mut bytes = Vec::with_capacity(total);
        for frame in frames {
            let len =
                u32::try_from(frame.len()).map_err(|_| "Publication exceeds 4 GiB".to_owned())?;
            bytes.extend_from_slice(&len.to_le_bytes());
            bytes.extend_from_slice(&frame);
        }
        set_result(bytes);
        Ok(())
    })
}

/// Put the runtime identity and tick telemetry into the result buffer as JSON.
#[unsafe(no_mangle)]
pub extern "C" fn nf_runtime_info() -> u32 {
    with_engine(|engine| {
        let json = serde_json::to_vec(&engine.runtime_info)
            .map_err(|error| format!("Unable to encode runtime info: {error}"))?;
        set_result(json);
        Ok(())
    })
}

/// Answer one request to the showfile HTTP routes, putting the answer in the result buffer as
/// a little-endian `u32` head length, the JSON head with status and headers, then the body.
///
/// Returns `1` only when there is no engine or the request head is not valid JSON; route
/// errors are answers with an error status.
///
/// # Safety
///
/// Both pointer and length pairs must address bytes allocated with [`nf_alloc`]; the head
/// must hold JSON.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nf_api_request(
    head_ptr: *const u8,
    head_len: usize,
    body_ptr: *const u8,
    body_len: usize,
) -> u32 {
    // SAFETY: forwarded from the caller's contract.
    let (head, body) = unsafe { (input(head_ptr, head_len), input(body_ptr, body_len)) };
    with_engine(|engine| {
        let head: crate::api::ApiRequestHead = serde_json::from_slice(head)
            .map_err(|error| format!("Invalid API request head: {error}"))?;
        let response = engine.handle_api_request_core(&head, body);
        let response_head = serde_json::to_vec(&response.head)
            .map_err(|error| format!("Unable to encode the API response head: {error}"))?;
        let head_len = u32::try_from(response_head.len())
            .map_err(|_| "API response head exceeds 4 GiB".to_owned())?;
        let mut bytes = Vec::with_capacity(4 + response_head.len() + response.body.len());
        bytes.extend_from_slice(&head_len.to_le_bytes());
        bytes.extend_from_slice(&response_head);
        bytes.extend_from_slice(&response.body);
        set_result(bytes);
        Ok(())
    })
}
