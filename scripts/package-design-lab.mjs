// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { execFileSync } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

/**
 * Turns the output of `vite build --mode design-lab` into a folder any static host can serve at
 * any address: the lab becomes the folder's index page, the logo it shows sits beside it, and
 * `design-lab-build.json` names the application commit it was built from.
 */
export function packageDesignLab(directory, logo, applicationCommit) {
  if (!/^[a-f0-9]{40}$/.test(applicationCommit)) {
    throw new Error(`Not a full commit SHA: ${applicationCommit}`);
  }
  for (const page of ["design-lab.html", "design-lab-popout.html"]) {
    if (!existsSync(join(directory, page))) {
      throw new Error(`Build the design lab first: ${page} is missing`);
    }
  }
  renameSync(join(directory, "design-lab.html"), join(directory, "index.html"));
  copyFileSync(logo, join(directory, "logo.svg"));
  // The build's raw package inventory; the notices beside it are generated from it.
  rmSync(join(directory, "notices/frontend.json"), { force: true });
  writeFileSync(
    join(directory, "design-lab-build.json"),
    `${JSON.stringify({ applicationCommit }, null, 2)}\n`,
  );
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const directory = resolve("webui/design-lab/dist");
  packageDesignLab(
    directory,
    resolve("webui/public/logo.svg"),
    process.env.NIGHTFALL_BUILD_COMMIT ||
      execFileSync("git", ["rev-parse", "HEAD"], { encoding: "utf8" }).trim(),
  );
  process.stdout.write(`Packaged the design lab in ${directory}\n`);
}
