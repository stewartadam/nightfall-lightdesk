// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Compiles fx module components and owns the memory their machine code runs from.
//!
//! On Apple silicon the code lives in `MAP_JIT` memory, which is what the signed app's `allow-jit`
//! entitlement covers; see [`map_jit`]. Every other platform uses Wasmtime's own code memory.

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod map_jit;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use std::sync::Arc;

use wasmtime::component::Component;
use wasmtime::{Config, Engine};

use crate::FxModuleRuntimeError;

/// Keeps a component's machine code mapped.
///
/// Anything that can run or unwind through the code, such as a store with an instance of the
/// component, must hold a clone and drop it last.
#[derive(Clone)]
pub(crate) struct CodeMapping {
    /// The mapping Wasmtime borrows the code from. Elsewhere Wasmtime owns the code itself.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    _region: Arc<map_jit::JitRegion>,
}

/// A compiled component together with the memory its code runs from.
pub(crate) struct LoadedComponent {
    // Fields drop in order, so Wasmtime lets go of the code before it can be unmapped.
    pub(crate) component: Component,
    pub(crate) mapping: CodeMapping,
}

/// Prepares an engine configuration for components loaded with [`LoadedComponent::compile`].
pub(crate) fn configure(config: &mut Config) {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    config.with_custom_code_memory(Some(Arc::new(map_jit::JitCodeMemory)));
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    let _ = config;
}

impl LoadedComponent {
    /// Compiles component bytes for `engine`, which must have been set up with [`configure`].
    ///
    /// `describe_invalid` words the validation error for bytes Wasmtime rejects. Failing to get
    /// executable memory is reported separately, because the module itself is fine.
    pub(crate) fn compile(
        engine: &Engine,
        bytes: &[u8],
        describe_invalid: impl FnOnce(&wasmtime::Error) -> String,
    ) -> Result<Self, FxModuleRuntimeError> {
        let invalid =
            |error: wasmtime::Error| FxModuleRuntimeError::Validation(describe_invalid(&error));

        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            let artifact = engine.precompile_component(bytes).map_err(invalid)?;
            // SAFETY: this engine produced the artifact just now.
            let (component, region) = unsafe { map_jit::load_component(engine, &artifact)? };
            Ok(Self {
                component,
                mapping: CodeMapping { _region: region },
            })
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            Ok(Self {
                component: Component::new(engine, bytes).map_err(invalid)?,
                mapping: CodeMapping {},
            })
        }
    }
}
