// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { AttributeCategory } from "../types";
import {
  getAttributeMetadata,
  setAttributeMetadata,
} from "./attribute-metadata";

/**
 * Verifies metadata resolves both by its key and by the typed attribute it describes.
 */
test("attribute metadata resolves by key and by typed attribute", () => {
  setAttributeMetadata([
    {
      key: "Intensity",
      attribute: { type: "Intensity" },
      label: "Intensity",
      category: AttributeCategory.Dimmer,
      sort_order: 0,
    },
  ]);

  assert.equal(getAttributeMetadata("Intensity")?.attribute.type, "Intensity");
  assert.equal(getAttributeMetadata({ type: "Intensity" })?.label, "Intensity");
});
