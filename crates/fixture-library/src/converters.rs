// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Converters from OFL to nightfall-fixtures types, and tests of GDTF library files.
//!
//! GDTF conversion lives in `nightfall_gdtf_import`; the tests here exercise it on real
//! archives read through the library.

#[cfg(test)]
mod gdtf_bench_tests;
#[cfg(test)]
mod gdtf_corpus_tests;
pub mod ofl;
#[cfg(test)]
mod ofl_function_tests;
mod ofl_functions;

#[cfg(test)]
mod tests;
