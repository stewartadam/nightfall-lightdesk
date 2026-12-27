// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseToolPins } from "./cargo-tools.mjs";

/**
 * The manifest that pins tools only some contributors use. Setup installs one only when it is
 * named, and CI installs none of them.
 */
export const optionalToolsManifest = resolve(
  fileURLToPath(new URL("..", import.meta.url)),
  "config/optional-tools.json",
);

/** The npm package that provides each optional tool's command. */
export const optionalToolPackages = {
  bd: "@beads/bd",
};

/**
 * Read the pinned optional tools as a map from command name to exact version. Throws for a tool
 * setup has no package for, so a new pin cannot be added without a way to install it.
 */
export function readOptionalTools(
  contents = readFileSync(optionalToolsManifest, "utf8"),
) {
  const tools = parseToolPins(contents, optionalToolsManifest);
  const unknown = Object.keys(tools).filter(
    (name) => !(name in optionalToolPackages),
  );
  if (unknown.length > 0) {
    throw new Error(
      `No npm package is known for ${unknown.join(", ")} in ${optionalToolsManifest}`,
    );
  }
  return tools;
}
