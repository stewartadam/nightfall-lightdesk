// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { readFileSync } from "node:fs";
import { WASIShim } from "@bytecodealliance/preview1-shim";

/** Run one Cargo test binary against a private, empty filesystem using the demo's shim. */
async function run(binary, args) {
  const wasi = new WASIShim({
    sandbox: {
      args: [binary, "--test-threads=1", "--nocapture", ...args],
      preopens: { "/tmp": {} },
    },
    stdout: (bytes) => process.stdout.write(bytes.slice()),
    stderr: (bytes) => process.stderr.write(bytes.slice()),
  });
  const { instance } = await WebAssembly.instantiate(
    readFileSync(binary),
    wasi.getImportObject(),
  );
  process.exitCode = wasi.start(instance);
}

await run(process.argv[2], process.argv.slice(3));
