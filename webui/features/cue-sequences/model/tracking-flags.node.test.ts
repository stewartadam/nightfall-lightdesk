// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";

import { TrackingFlags } from "../../../types";
import {
  isTrackingFlagEnabled,
  setTrackingFlagEnabled,
  trackingFlagsFromMask,
  trackingFlagsMask,
  trackingFlagsSummary,
} from "./tracking-flags";

/**
 * Verifies single enum values map to their Rust enum flag bits.
 */
test("trackingFlagsMask decodes single tracking flag enum values", () => {
  assert.equal(trackingFlagsMask(TrackingFlags.HTP), 1);
  assert.equal(trackingFlagsMask(TrackingFlags.LTP), 2);
});

/**
 * Verifies composed Rust enum flag payloads preserve multiple enabled flags.
 */
test("trackingFlagsMask decodes composed tracking flag payloads", () => {
  assert.equal(trackingFlagsMask({ __Composed__: 3 }), 3);
});

/**
 * Verifies bits the engine no longer defines are dropped when decoding, so a
 * stale composed value never reads as an unknown tracking category.
 */
test("trackingFlagsMask ignores unknown tracking flag bits", () => {
  assert.equal(trackingFlagsMask({ __Composed__: 7 }), 3);
});

/**
 * Verifies toggling a flag returns the composed payload sent back to Rust.
 */
test("setTrackingFlagEnabled updates one tracking flag bit", () => {
  assert.deepEqual(setTrackingFlagEnabled({ __Composed__: 1 }, "LTP", true), {
    __Composed__: 3,
  });
  assert.deepEqual(setTrackingFlagEnabled({ __Composed__: 3 }, "LTP", false), {
    __Composed__: 1,
  });
});

/**
 * Verifies helper predicates and summaries use operator-facing labels.
 */
test("tracking flag helpers expose operator-facing state", () => {
  const flags = trackingFlagsFromMask(1);
  assert.equal(isTrackingFlagEnabled(flags, "HTP"), true);
  assert.equal(isTrackingFlagEnabled(flags, "LTP"), false);
  assert.equal(trackingFlagsSummary(flags), "Intensity");
  assert.equal(trackingFlagsSummary(trackingFlagsFromMask(0)), "None");
  assert.equal(trackingFlagsSummary(trackingFlagsFromMask(3)), "All");
});
