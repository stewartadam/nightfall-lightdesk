// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Runs Wasmtime's compiled code from `MAP_JIT` memory on Apple silicon.
//!
//! The hardened runtime kills a process that executes memory it generated itself. The `allow-jit`
//! entitlement exempts `MAP_JIT` mappings only, and Wasmtime does not create those
//! (<https://github.com/bytecodealliance/wasmtime/issues/11989>). An existing mapping cannot be
//! converted either, so the compiled artifact is copied into a `MAP_JIT` mapping made here and
//! Wasmtime borrows it through [`Component::deserialize_raw`].
//!
//! `MAP_JIT` pages are never writable and executable at once for the same thread: each thread sees
//! them as executable until it asks for write access. Only the thread copying an artifact does so,
//! and only for the length of the copy.
//!
//! Remove this module once Wasmtime allocates its code with `MAP_JIT` itself.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::io;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tracing::warn;
use wasmtime::component::Component;
use wasmtime::{CustomCodeMemory, Engine};

/// Page size on Apple silicon, which Wasmtime also aligns the code inside its artifacts to.
const PAGE_SIZE: usize = 16 * 1024;

unsafe extern "C" {
    /// Makes newly written code visible to instruction fetch (`libkern/OSCacheControl.h`).
    fn sys_icache_invalidate(start: *mut c_void, len: usize);
}

/// What the code memory hook knows about a mapping, keyed by its start address in [`REGIONS`].
struct RegionState {
    len: usize,
    /// Whether Wasmtime still uses the code, including its registered unwind tables.
    in_use: bool,
}

/// Every live [`JitRegion`]. The hook only receives addresses, so it looks regions up here.
static REGIONS: Mutex<BTreeMap<usize, RegionState>> = Mutex::new(BTreeMap::new());

/// Locks the region table. No holder can panic halfway through an update, so poisoning is ignored.
fn regions() -> MutexGuard<'static, BTreeMap<usize, RegionState>> {
    REGIONS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Records whether Wasmtime uses the region containing the given code. Returns `false` when no
/// region contains it.
fn set_in_use(code: *const u8, code_len: usize, in_use: bool) -> bool {
    let start = code.addr();
    let mut regions = regions();
    let Some((base, region)) = regions.range_mut(..=start).next_back() else {
        return false;
    };
    if start + code_len > base + region.len {
        return false;
    }
    region.in_use = in_use;
    true
}

/// A `MAP_JIT` mapping holding one compiled artifact, unmapped on drop.
pub(super) struct JitRegion {
    base: NonNull<u8>,
    len: usize,
}

// SAFETY: the mapping belongs to the process, not a thread, and is never written after creation.
unsafe impl Send for JitRegion {}
// SAFETY: as above; shared access only ever reads or executes the mapping.
unsafe impl Sync for JitRegion {}

impl JitRegion {
    /// Maps enough `MAP_JIT` pages for `artifact` and copies it in.
    fn new(artifact: &[u8]) -> io::Result<Self> {
        let len = artifact.len().next_multiple_of(PAGE_SIZE);
        // SAFETY: this creates a new anonymous mapping and touches no existing memory.
        let mapped = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_JIT,
                -1,
                0,
            )
        };
        if mapped == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let base = NonNull::new(mapped.cast::<u8>()).expect("mmap should not map address zero");

        // SAFETY: the mapping is new, at least `artifact.len()` bytes long and writable by this
        // thread between the two protection switches, during which it runs no code from it.
        unsafe {
            libc::pthread_jit_write_protect_np(0);
            std::ptr::copy_nonoverlapping(artifact.as_ptr(), base.as_ptr(), artifact.len());
            libc::pthread_jit_write_protect_np(1);
            sys_icache_invalidate(mapped, len);
        }

        regions().insert(base.addr().get(), RegionState { len, in_use: false });
        Ok(Self { base, len })
    }
}

impl Drop for JitRegion {
    /// Unmaps the region, unless Wasmtime still uses its code.
    ///
    /// Owners drop everything that runs the code first, but Wasmtime can hand out other references,
    /// such as the backtrace in an error. Leaking the mapping then avoids a use after free.
    fn drop(&mut self) {
        let mut regions = regions();
        let base = self.base.addr().get();
        if regions.get(&base).is_some_and(|region| region.in_use) {
            warn!(
                "fx module code is still referenced; leaving {} bytes mapped",
                self.len
            );
            return;
        }
        regions.remove(&base);
        // SAFETY: this value owns the mapping and nothing uses its contents any more. The table
        // stays locked so a new region cannot reuse the address before this entry is gone.
        unsafe { libc::munmap(self.base.as_ptr().cast(), self.len) };
    }
}

/// Wasmtime hook that accepts code in [`JitRegion`]s, which are executable from the start.
pub(super) struct JitCodeMemory;

impl CustomCodeMemory for JitCodeMemory {
    /// Wasmtime page-aligns code within an artifact, and regions start on a page.
    fn required_alignment(&self) -> usize {
        PAGE_SIZE
    }

    /// Marks the region as in use. Code anywhere else is refused, because the hardened runtime
    /// would kill the app for running it.
    fn publish_executable(&self, code: *const u8, len: usize) -> wasmtime::Result<()> {
        if !set_in_use(code, len, true) {
            wasmtime::bail!("compiled code is outside the memory set aside for it");
        }
        Ok(())
    }

    /// Marks the region as free to unmap. The memory stays executable, and is not unmapped here,
    /// because Wasmtime deregisters the unwind tables in it after this call.
    fn unpublish_executable(&self, code: *const u8, len: usize) -> wasmtime::Result<()> {
        set_in_use(code, len, false);
        Ok(())
    }
}

/// Copies a compiled artifact into a new region and loads the component from it.
///
/// The region must be dropped after the component and every store that instantiates it.
///
/// # Safety
///
/// `artifact` must come from [`Engine::precompile_component`] on a compatible engine.
pub(super) unsafe fn load_component(
    engine: &Engine,
    artifact: &[u8],
) -> wasmtime::Result<(Component, Arc<JitRegion>)> {
    let region = JitRegion::new(artifact).map_err(|error| {
        wasmtime::format_err!("macOS refused memory for the compiled fx module: {error}")
    })?;
    let memory = NonNull::slice_from_raw_parts(region.base, artifact.len());
    // SAFETY: the caller vouches for the artifact. The region is never written again, and outlives
    // the component as described above.
    let component = unsafe { Component::deserialize_raw(engine, memory)? };
    Ok((component, Arc::new(region)))
}

#[cfg(test)]
mod tests {
    mod fixture {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../fx-module/tests/support/mod.rs"
        ));
    }

    use fixture::test_component_bytes;
    use wasmtime::Config;

    use super::*;

    /// Loads the test guest on an engine of its own.
    fn load_test_component() -> (Component, Arc<JitRegion>) {
        let mut config = Config::new();
        crate::code_memory::configure(&mut config);
        let engine = Engine::new(&config).unwrap();
        let artifact = engine.precompile_component(test_component_bytes()).unwrap();
        // SAFETY: the same engine produced the artifact.
        unsafe { load_component(&engine, &artifact) }.unwrap()
    }

    /// Reads a region's `in_use` flag, or `None` once it is unmapped.
    fn in_use(base: usize) -> Option<bool> {
        regions().get(&base).map(|region| region.in_use)
    }

    /// Dropping the component and then its region releases the memory, so reloading modules during
    /// a show does not accumulate mappings.
    #[test]
    fn unmaps_code_after_its_component_is_dropped() {
        let (component, region) = load_test_component();
        let base = region.base.addr().get();
        assert_eq!(in_use(base), Some(true));

        drop(component);
        assert_eq!(in_use(base), Some(false));

        drop(region);
        assert_eq!(in_use(base), None);
    }

    /// A component that outlives its region keeps valid code, because the region is leaked.
    #[test]
    fn keeps_code_mapped_while_wasmtime_uses_it() {
        let (component, region) = load_test_component();
        let base = region.base.addr().get();

        drop(region);
        assert_eq!(in_use(base), Some(true));

        drop(component);
        assert_eq!(in_use(base), Some(false));
    }

    /// Code that was not loaded through a region is an error instead of a crash when it runs.
    #[test]
    fn refuses_code_outside_a_region() {
        let mut config = Config::new();
        crate::code_memory::configure(&mut config);
        let engine = Engine::new(&config).unwrap();

        let error = match Component::new(&engine, test_component_bytes()) {
            Ok(_) => panic!("code in ordinary memory should be refused"),
            Err(error) => error,
        };
        assert!(format!("{error:#}").contains("outside the memory set aside"));
    }
}
